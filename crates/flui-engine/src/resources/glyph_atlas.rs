//! The glyph atlas: rasterised glyph bitmaps packed into two GPU pages.
//!
//! The engine does not shape text and does not rasterise it either: a
//! paragraph arrives as a [`flui_painting::ShapedParagraph`] the recorder
//! shaped and measured (ADR-0065, ADR-0416 §4), and every glyph bitmap comes
//! from the atlas's [`GlyphRasterizer`], keyed by the key each run places
//! (ADR-0067). The engine's atlas is a [`TextAtlas`]: [`FontRasterizer`]
//! drawing the faces the paragraphs' runs carry, which the atlas's own
//! registry keeps alive, so rasterization takes no lock and shares no state
//! with any ui_runtime. What the engine owns is the cache: where each bitmap
//! sits, how long it stays, and the bind group the glyph pipeline samples it
//! through.
//!
//! A rasterizer is trusted to be deterministic, but not to the point of a
//! GPU validation panic: [`GlyphImage`] guarantees valid CPU bitmap storage,
//! and device-sized admission belongs here. A grow asks the rasterizer for
//! nothing: it copies the texels the page already holds.
//!
//! Two pages, because a 1-channel coverage mask and 4-channel colour / MSDF
//! glyphs need different texel formats: `R8Unorm` for the mask page the
//! fragment shader tints, and `Rgba8Unorm` for colour emoji / `COLRv1` bitmaps
//! and 3-channel MSDF distance fields. Every non-oversized allocation reserves
//! a 1-texel transparent gutter around the glyph so bilinear and MSDF sampling
//! never bleed across neighbours. Beside the two pages the bind group carries
//! the coverage table (`glyph_coverage`), the 256 × 8 `R8Unorm` texture the
//! glyph shaders correct a mask's and a distance field's coverage through
//! for the blend of text (ADR-0471 §1).
//!
//! # Lifetime of a slot
//!
//! A slot is claimed the first frame its glyph is drawn and stamped with the
//! frame counter on every later use. One atlas serves every slot of a
//! `GpuContext` (ADR-0305 §1), and [`GlyphAtlas::end_frame`] advances the
//! counter once per frame of any of them, submitted or not. A new glyph is
//! placed in the order of Skia's `DrawAtlas::addRect` (ADR-0480):
//!
//! 1. in the free space its page already has;
//! 2. else in a grown page: the page doubles, up to the device's texture
//!    limit, copying its texels from the page's CPU shadow to the positions
//!    they already hold, so no glyph is rasterized again and an instance
//!    recorded before the grow still points at the right texels;
//! 3. else, at the limit, in the room the least recently used slots leave,
//!    evicted oldest first among those the current frame has not used;
//! 4. else nowhere: the glyph is dropped for this frame.
//!
//! Eviction happens only at the limit, so windows that share a page below it
//! never evict each other's glyphs. Each placement carries a [`Generation`]
//! (ADR-0461 §3), and a kept recording holds the generation of every glyph it
//! placed: its splice finds a glyph evicted or placed again since by
//! [`GlyphAtlas::retain`], and records again, while the recordings that name
//! none of the evicted glyphs splice on. Below the limit only a reset can
//! have taken a glyph, so a splice looks at none of them. It leaves the
//! recording's list with the atlas, which stamps the glyphs of every list if
//! the frame brings a page to its limit, before the page evicts.
//! Step 3 can evict every slot it may and still find no rectangle for the
//! glyph, when the freed rectangles are scattered: the glyph is dropped and
//! the evictions stand. A page that grows keeps every slot's texels and
//! generation. The current frame's slots are never evicted: one painter
//! records one frame at a time, and an instance it recorded names its slot's
//! texels until the frame submits. An earlier frame's slot may be: the upload
//! into its texels is written at the next submit, after every submission that
//! read them, in queue order.
//!
//! # Charge to the memory ledger
//!
//! The pages at their first size are a pinned charge of the ledger
//! (ADR-0461), since every text frame binds them; what they grew past it is
//! a cache-class charge, aged by the ledger's draw tick of the last glyph
//! used. A page keeps the size it reached until the ledger's one order frees
//! the growth, whole, by [`GlyphAtlas::reset`]: over the budget, under memory
//! pressure, and only once no glyph on the pages was used in the current
//! draw. At 4096 a mask page holds 16 MiB and a colour page 64 MiB on the
//! GPU, each with a CPU shadow of the same size.

use std::sync::Arc;

use super::generation::{Generation, GenerationMint, PageGeneration};
use super::glyph_coverage::CoverageTable;
use etagere::{AllocId, BucketedAtlasAllocator, size2};
use flui_foundation::MemoryHolderKind;
use flui_painting::glyphs::FontRasterizer;
use flui_painting::{glyphs::GlyphContent, glyphs::GlyphImage, glyphs::GlyphRasterizer};
use rustc_hash::FxHashMap;

use crate::resources::memory::{
    DrawTick, DroppedBytes, Evicted, HolderReport, MemoryClass, MemoryHolder,
};
use crate::resources::recency::{EntryId, RecencyList};

/// Transparent texel moat reserved on each side of a packed glyph slot when
/// `size + 2 * GUTTER_TEXELS` fits inside `max_page_dimension`.
const GUTTER_TEXELS: u32 = 1;

/// Upper bound on a glyph atlas page edge (`4096`), capping the row-band staging
/// buffer (`shadow`) to `16 MiB` (mask) and `64 MiB` (colour) even on adapters
/// reporting `max_texture_dimension_2d = 16384`.
const MAX_GLYPH_PAGE_DIMENSION: u32 = 4096;

fn max_page_dimension(device: &wgpu::Device) -> u32 {
    device
        .limits()
        .max_texture_dimension_2d
        .min(MAX_GLYPH_PAGE_DIMENSION)
}

/// How the fragment shader interprets a [`GlyphSlot`]'s texels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GlyphSlotKind {
    /// 1-byte coverage mask on `mask_page` (`R8Unorm`).
    Mask,
    /// 4-byte straight-alpha RGBA bitmap on `color_page` (`Rgba8Unorm`).
    Color,
    /// 4-byte 3-channel MSDF distance field on `color_page` (`Rgba8Unorm`).
    Msdf,
}

impl GlyphSlotKind {
    #[inline]
    pub(crate) const fn from_content(content: GlyphContent) -> Self {
        match content {
            GlyphContent::Mask => Self::Mask,
            GlyphContent::Color => Self::Color,
            GlyphContent::Msdf => Self::Msdf,
        }
    }

    #[inline]
    pub(crate) const fn uses_color_page(self) -> bool {
        matches!(self, Self::Color | Self::Msdf)
    }
}

/// Where a glyph's bitmap sits in the atlas, and how it hangs off its origin.
#[derive(Debug, Clone, Copy)]
pub(crate) struct GlyphSlot {
    /// Texel origin of the glyph interior (inside any transparent gutter).
    pub texel: [u32; 2],
    /// Bitmap size in texels; `[0, 0]` for a glyph that draws nothing.
    pub size: [u32; 2],
    /// Horizontal bearing: bitmap left edge relative to the origin column.
    pub left: i32,
    /// Vertical bearing: bitmap top edge above the baseline row.
    pub top: i32,
    /// Gutter width in texels (`0` or `GUTTER_TEXELS`) surrounding `texel..texel+size`.
    pub pad: u32,
    /// Format and shader sampling mode of this slot.
    pub kind: GlyphSlotKind,
}

impl GlyphSlot {
    /// Whether the glyph has any texels to draw.
    pub(crate) fn is_empty(&self) -> bool {
        self.size[0] == 0 || self.size[1] == 0
    }
}

/// One placed glyph, held in its page's recency list.
struct PlacedGlyph<K> {
    key: K,
    slot: GlyphSlot,
    /// This placement of the glyph: a key evicted and placed again, or
    /// placed again after a reset, answers a new one (ADR-0461 §3).
    generation: Generation,
    /// `None` for an empty glyph, which occupies no atlas space.
    alloc: Option<AllocId>,
    last_used: u64,
    /// The last [`SlotLog`] the glyph is in, by its `id`; 0 for none.
    logged_in: u64,
}

/// Where a glyph's [`PlacedGlyph`] is: the page, and the place in its list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GlyphPlace {
    color_page: bool,
    at: EntryId,
}

/// Bounded list of dirty sub-rectangles `[x0, y0, x1, y1]` staged in a page's
/// CPU shadow buffer awaiting `queue.write_texture`.
///
/// Nearby glyphs on the same shelf coalesce into one rectangle when merging
/// adds at most `MERGE_WASTE_TEXELS` of untouched texels; distant glyphs stay
/// separate (up to `MAX_RECTS`) so two glyphs at opposite ends of a 4096x4096
/// atlas do not force a full-page upload.
#[derive(Default)]
struct DirtyRects {
    rects: smallvec::SmallVec<[[u32; 4]; Self::MAX_RECTS]>,
}

impl DirtyRects {
    const MAX_RECTS: usize = 8;
    const MERGE_WASTE_TEXELS: u64 = 4_096;

    fn rect_area(r: [u32; 4]) -> u64 {
        u64::from(r[2].saturating_sub(r[0])) * u64::from(r[3].saturating_sub(r[1]))
    }

    fn union(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
        [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]
    }

    fn merge_waste(a: [u32; 4], b: [u32; 4]) -> u64 {
        let u = Self::union(a, b);
        Self::rect_area(u).saturating_sub(Self::rect_area(a) + Self::rect_area(b))
    }

    fn insert(&mut self, rect: [u32; 4]) {
        if rect[2] <= rect[0] || rect[3] <= rect[1] {
            return;
        }
        let mut best_idx = None;
        let mut best_waste = Self::MERGE_WASTE_TEXELS;
        for (idx, &existing) in self.rects.iter().enumerate() {
            let waste = Self::merge_waste(existing, rect);
            if waste <= best_waste {
                best_waste = waste;
                best_idx = Some(idx);
            }
        }
        if let Some(idx) = best_idx {
            self.rects[idx] = Self::union(self.rects[idx], rect);
            return;
        }
        if self.rects.len() < Self::MAX_RECTS {
            self.rects.push(rect);
            return;
        }
        let mut min_waste = u64::MAX;
        let mut merge_into_new = None;
        for (idx, &existing) in self.rects.iter().enumerate() {
            let waste = Self::merge_waste(existing, rect);
            if waste < min_waste {
                min_waste = waste;
                merge_into_new = Some(idx);
            }
        }
        let mut merge_pair = None;
        for i in 0..self.rects.len() {
            for j in (i + 1)..self.rects.len() {
                let waste = Self::merge_waste(self.rects[i], self.rects[j]);
                if waste < min_waste {
                    min_waste = waste;
                    merge_pair = Some((i, j));
                }
            }
        }
        if let Some((i, j)) = merge_pair {
            self.rects[i] = Self::union(self.rects[i], self.rects[j]);
            self.rects[j] = rect;
        } else if let Some(idx) = merge_into_new {
            self.rects[idx] = Self::union(self.rects[idx], rect);
        }
    }

    fn drain(&mut self) -> smallvec::Drain<'_, [[u32; 4]; Self::MAX_RECTS]> {
        self.rects.drain(..)
    }
}

/// One texture page, its packer and the glyphs on it.
struct Page<K> {
    format: wgpu::TextureFormat,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    packer: BucketedAtlasAllocator,
    size: u32,
    /// Whether this is the colour page (the key's `color_page` selects it).
    is_color: bool,
    /// The glyphs placed on the page, empty ones included, the least recently
    /// used first.
    glyphs: RecencyList<PlacedGlyph<K>>,
    /// CPU copy of the page's texels: the source of batched dirty-rect
    /// uploads, and of the texels a grow carries to the larger page.
    shadow: Vec<u8>,
    /// Bounded list of dirty sub-rectangles `[x0, y0, x1, y1]` awaiting upload.
    dirty: DirtyRects,
    /// The page is at the device's size limit, where it evicts instead of
    /// growing.
    at_limit: bool,
    /// How many times the page has grown.
    #[cfg(test)]
    grows: u64,
}

impl<K> Page<K> {
    const INITIAL_MASK_SIZE: u32 = 512;
    const INITIAL_COLOR_SIZE: u32 = 256;

    fn new(device: &wgpu::Device, is_color: bool) -> Self {
        let (format, label, initial) = if is_color {
            (
                wgpu::TextureFormat::Rgba8Unorm,
                "Glyph Atlas (color)",
                Self::INITIAL_COLOR_SIZE,
            )
        } else {
            (
                wgpu::TextureFormat::R8Unorm,
                "Glyph Atlas (mask)",
                Self::INITIAL_MASK_SIZE,
            )
        };
        let size = initial.min(max_page_dimension(device));
        let bpp = if is_color { 4usize } else { 1usize };
        let texture = create_page_texture(device, format, size, label);
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            format,
            texture,
            view,
            packer: BucketedAtlasAllocator::new(size2(size as i32, size as i32)),
            size,
            is_color,
            glyphs: RecencyList::new(),
            shadow: vec![0u8; (size as usize) * (size as usize) * bpp],
            dirty: DirtyRects::default(),
            at_limit: size >= max_page_dimension(device),
            #[cfg(test)]
            grows: 0,
        }
    }

    fn label(&self) -> &'static str {
        if self.is_color {
            "Glyph Atlas (color)"
        } else {
            "Glyph Atlas (mask)"
        }
    }

    fn bytes_per_texel(&self) -> u32 {
        match self.format {
            wgpu::TextureFormat::R8Unorm => 1,
            _ => 4,
        }
    }

    /// The bytes of the page's texture.
    fn bytes(&self) -> u64 {
        u64::from(self.size) * u64::from(self.size) * u64::from(self.bytes_per_texel())
    }

    /// Writes `data` into the shadow at `texel`, zeroing its `pad` gutter,
    /// and marks the rectangle for the next [`Self::flush`].
    fn stage(&mut self, texel: [u32; 2], size: [u32; 2], pad: u32, data: &[u8]) {
        let bpp = self.bytes_per_texel() as usize;
        let page_size = self.size;
        let page_stride = (page_size as usize) * bpp;
        let outer_x0 = texel[0].saturating_sub(pad);
        let outer_y0 = texel[1].saturating_sub(pad);
        let outer_x1 = (texel[0] + size[0] + pad).min(page_size);
        let outer_y1 = (texel[1] + size[1] + pad).min(page_size);

        if pad > 0 {
            let zero_x_bytes = (outer_x0 as usize) * bpp;
            let zero_w_bytes = ((outer_x1 - outer_x0) as usize) * bpp;
            for y in (outer_y0 as usize)..(outer_y1 as usize) {
                let off = y * page_stride + zero_x_bytes;
                self.shadow[off..off + zero_w_bytes].fill(0);
            }
        }

        let row_bytes = (size[0] as usize) * bpp;
        let x_bytes = (texel[0] as usize) * bpp;
        for row in 0..(size[1] as usize) {
            let dst_off = ((texel[1] as usize) + row) * page_stride + x_bytes;
            let src_off = row * row_bytes;
            self.shadow[dst_off..dst_off + row_bytes]
                .copy_from_slice(&data[src_off..src_off + row_bytes]);
        }
        self.dirty.insert([outer_x0, outer_y0, outer_x1, outer_y1]);
    }

    fn flush(&mut self, queue: &wgpu::Queue) {
        let bpp = self.bytes_per_texel() as usize;
        let page_stride = (self.size as usize) * bpp;
        for [min_x, min_y, max_x, max_y] in self.dirty.drain() {
            let width = max_x.saturating_sub(min_x);
            let height = max_y.saturating_sub(min_y);
            if width == 0 || height == 0 {
                continue;
            }
            // Upload exact sub-rectangle `[min_x..max_x, min_y..max_y]` directly
            // from `self.shadow` using `page_stride` with zero scratch copy.
            let start = (min_y as usize) * page_stride + (min_x as usize) * bpp;
            let end = ((max_y as usize) - 1) * page_stride + (max_x as usize) * bpp;
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: min_x,
                        y: min_y,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &self.shadow[start..end],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(page_stride as u32),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
        }
    }

    /// Evicts the page's glyphs, the least recently used first, stopping as
    /// soon as `wanted` allocates or every glyph left was used in `frame`, and
    /// answers the room it made with how many it evicted.
    fn evict_until_allocated(
        &mut self,
        places: &mut FxHashMap<K, GlyphPlace>,
        frame: u64,
        wanted: etagere::Size,
    ) -> (Option<etagere::Allocation>, u64)
    where
        K: Eq + std::hash::Hash,
    {
        let mut evicted = 0;
        while let Some(oldest) = self.glyphs.oldest()
            && self
                .glyphs
                .peek_oldest()
                .is_some_and(|glyph| glyph.last_used < frame)
        {
            let removed = self.glyphs.remove(oldest);
            places.remove(&removed.key);
            evicted += 1;
            if let Some(alloc) = removed.alloc {
                self.packer.deallocate(alloc);
                if let Some(allocation) = self.packer.allocate(wanted) {
                    return (Some(allocation), evicted);
                }
            }
        }
        (None, evicted)
    }

    /// Doubles the page, keeping every slot at the texels it holds: the
    /// packer grows in place, the shadow's rows move to the wider stride, and
    /// the old page's square is staged for the new texture, which
    /// [`GlyphAtlas::flush_uploads`] writes from the shadow before the frame
    /// draws. No glyph is rasterized again and none is dropped, so an
    /// instance recorded before the grow still samples its glyph. `false`
    /// when the page is already at the device limit.
    fn grow(&mut self, device: &wgpu::Device) -> bool {
        let max = max_page_dimension(device);
        if self.size >= max {
            return false;
        }
        let old_size = self.size;
        let new_size = (old_size * 2).min(max);
        let bpp = self.bytes_per_texel() as usize;
        let old_stride = (old_size as usize) * bpp;
        let new_stride = (new_size as usize) * bpp;
        let mut shadow = vec![0u8; (new_size as usize) * new_stride];
        for (new_row, old_row) in shadow
            .chunks_exact_mut(new_stride)
            .zip(self.shadow.chunks_exact(old_stride))
        {
            new_row[..old_stride].copy_from_slice(old_row);
        }

        self.packer.grow(size2(new_size as i32, new_size as i32));
        self.texture = create_page_texture(device, self.format, new_size, self.label());
        self.view = self
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        self.size = new_size;
        self.at_limit = new_size >= max;
        self.shadow = shadow;
        // The new texture holds nothing yet. The old square holds every slot
        // and every texel staged but not yet uploaded; it replaces the dirty
        // rectangles that named them.
        self.dirty = DirtyRects::default();
        self.dirty.insert([0, 0, old_size, old_size]);
        #[cfg(test)]
        {
            self.grows += 1;
        }
        true
    }
}

fn create_page_texture(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    size: u32,
    label: &'static str,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

/// The atlas paragraphs are recorded against: `FontRasterizer` over the faces
/// their runs carry.
pub(crate) type TextAtlas = GlyphAtlas<FontRasterizer>;

/// The rasterised-glyph cache the glyph pipeline samples.
///
/// Generic over where bitmaps come from: the engine's is a [`TextAtlas`],
/// the tests' a scripted rasterizer.
pub(crate) struct GlyphAtlas<R: GlyphRasterizer> {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    /// Where bitmaps come from. Owned by the atlas and taken by `&mut`.
    rasterizer: R,
    mask: Page<R::Key>,
    color: Page<R::Key>,
    /// Where each placed glyph is, on either page.
    places: FxHashMap<R::Key, GlyphPlace>,
    layout: wgpu::BindGroupLayout,
    /// What the glyph pipelines read the pages through, made again when a page is.
    bindings: GlyphBindings,
    /// Skia's correcting table the glyph shaders read coverage through
    /// (ADR-0471 §1), built once with the atlas and kept across a reset and a
    /// grow: it depends on nothing the atlas holds.
    #[cfg_attr(
        not(all(test, feature = "testing")),
        expect(
            dead_code,
            reason = "held for its view, which the bind group borrows; a test rewrites it"
        )
    )]
    coverage_table: wgpu::Texture,
    /// Colour glyphs drawn at rest whose device-size image the atlas could
    /// not place, which drew their field image instead (ADR-0471 §2), since
    /// [`Self::take_color_glyphs_unplaced`] last read them.
    color_glyphs_unplaced: u64,
    texture_creations: u64,
    bind_group_creations: u64,
    /// The frame counter [`Self::end_frame`] advances: a slot the current
    /// frame used is immune to eviction (ADR-0480).
    frame: u64,
    /// The memory ledger's current draw tick, which
    /// `MemoryHolder::begin_draw` hands the atlas.
    draw_tick: DrawTick,
    /// The draw tick a glyph on the pages was last used in: the pages' age to
    /// the ledger, which frees their growth only whole.
    drawn_at: DrawTick,
    /// The bytes of both pages at their first size.
    initial_bytes: u64,
    /// The page textures dropped since the last report, outgrown or reset,
    /// which work already submitted may still sample.
    dropped: DroppedBytes,
    /// Whether a glyph was dropped this frame because a page could not grow.
    reported_full: bool,
    /// The generations of the glyphs the atlas places. Not reset with the
    /// atlas, so a key placed after a reset never answers the generation it
    /// had before.
    generations: GenerationMint,
    /// The pages from the last reset to the next, however they grow: a glyph
    /// placed on earlier ones is gone. `None` once the generations are spent,
    /// when nothing more is placed.
    pages: Option<PageGeneration>,
    /// The glyphs [`Self::slot`] placed since [`Self::log_slots`] began a
    /// log, and whether one could not be placed.
    slot_log: SlotLog,
    /// The glyphs of every recording [`Self::retain`] answered for this frame
    /// while no page was at its limit, kept to the frame's end: they are
    /// marked used only if a page gets there within it.
    retained: Vec<Arc<[(GlyphPlace, Generation)]>>,
    /// Slots first pinned in the open [`crate::painter::ChunkScope`], paired
    /// with their previous `last_used` (`0` for newly placed glyphs), so a
    /// rewind can release them for eviction within the same frame (ADR-0463 §1).
    scope_pins: Vec<(GlyphPlace, u64)>,
    /// Whether [`Self::touch`] and [`Self::insert`] record new pins
    /// into `scope_pins`.
    scope_tracking: bool,
    /// Whether placements answer as a full page does ([`Self::hold_full`]).
    #[cfg(test)]
    held_full: bool,
    /// The misses and evictions since the atlas was made ([`Self::churn`]).
    #[cfg(test)]
    churn: GlyphChurn,
    /// One mutator, on the thread that rasterises (ADR-0091 §4): the atlas is
    /// `Send` and not `Sync` by declaration, so one thread uses it at a time.
    _one_mutator: std::marker::PhantomData<std::cell::Cell<()>>,
}

/// What an atlas has had to place and give up since it was made: every
/// [`GlyphAtlas::slot`] that missed and rasterized, and every glyph a full
/// page evicted or a reset dropped, how often each page grew, and the frames
/// it closed.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct GlyphChurn {
    pub(crate) misses: u64,
    pub(crate) evictions: u64,
    pub(crate) mask_grows: u64,
    pub(crate) color_grows: u64,
    pub(crate) frames: u64,
}

/// The glyphs a recording placed, which [`GlyphAtlas::retain`] checks and
/// keeps placed before the recording is drawn again (ADR-0461 §3).
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct GlyphPlacements {
    /// The pages the glyphs were placed on.
    pages: Option<PageGeneration>,
    /// Each distinct glyph once. Shared with [`GlyphAtlas::retain`]'s list of
    /// the frame.
    placed: Arc<[(GlyphPlace, Generation)]>,
}

impl GlyphPlacements {
    /// The bytes the placements hold on the heap.
    pub(crate) fn heap_bytes(&self) -> usize {
        std::mem::size_of_val(&*self.placed)
    }
}

/// What [`GlyphAtlas::slot`] places while a recording is made.
#[derive(Default)]
struct SlotLog {
    /// Whether [`GlyphAtlas::slot`] logs.
    active: bool,
    /// Which log this is, from 1: a glyph that names it is in `placed`.
    id: u64,
    placed: Vec<(GlyphPlace, Generation)>,
    /// Whether a glyph missed while the log was open because its page was
    /// full: one the rasterizer cannot draw, or larger than the device
    /// allows, misses the same way every frame and does not count.
    dropped: bool,
}

impl<R: GlyphRasterizer> GlyphAtlas<R> {
    pub(crate) fn new(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        layout: &wgpu::BindGroupLayout,
        rasterizer: R,
    ) -> Self {
        let mask = Page::new(&device, false);
        let color = Page::new(&device, true);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Glyph Atlas Sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let coverage_table = CoverageTable::skia_default().create_texture(&device, &queue);
        let bindings = GlyphBindings::new(
            &device,
            layout,
            [mask.view.clone(), color.view.clone()],
            sampler,
            coverage_table.create_view(&wgpu::TextureViewDescriptor::default()),
        );
        let initial_bytes = mask.bytes() + color.bytes();
        let generations = GenerationMint::default();
        Self {
            coverage_table,
            color_glyphs_unplaced: 0,
            texture_creations: 0,
            bind_group_creations: 0,
            device,
            queue,
            rasterizer,
            mask,
            color,
            places: FxHashMap::default(),
            layout: layout.clone(),
            bindings,
            frame: 1,
            draw_tick: DrawTick::default(),
            drawn_at: DrawTick::default(),
            initial_bytes,
            dropped: DroppedBytes::default(),
            reported_full: false,
            pages: generations.next_page().ok(),
            generations,
            slot_log: SlotLog::default(),
            retained: Vec::new(),
            scope_pins: Vec::new(),
            scope_tracking: false,
            #[cfg(test)]
            held_full: false,
            #[cfg(test)]
            churn: GlyphChurn::default(),
            _one_mutator: std::marker::PhantomData,
        }
    }

    /// Upload any newly staged glyph bitmaps to the GPU in at most one
    /// `queue.write_texture` per page.
    pub(crate) fn flush_uploads(&mut self) {
        self.mask.flush(&self.queue);
        self.color.flush(&self.queue);
    }

    /// The rasterizer, so a recorder can hand it the faces a run names
    /// before asking for the run's glyphs.
    pub(crate) fn rasterizer_mut(&mut self) -> &mut R {
        &mut self.rasterizer
    }

    /// What the glyph pipelines sample the two pages and the coverage table
    /// through.
    ///
    /// Valid for the frame it is read in: a grow rebuilds it, so a render
    /// pass must take it after the frame's recording is complete, which is
    /// the replay's order (record everything, then flush).
    pub(crate) fn bindings(&self) -> &GlyphBindings {
        &self.bindings
    }

    /// Where `key`'s bitmap sits, rasterising and uploading it on first use.
    ///
    /// `None` when the glyph cannot be placed: the rasterizer cannot draw the
    /// key, or the page is at the device limit and every slot is in use this
    /// frame (reported once per frame). The glyph is skipped and nothing is
    /// cached, so its next use asks again.
    #[inline]
    pub(crate) fn slot(&mut self, key: R::Key) -> Option<GlyphSlot> {
        if let Some(&place) = self.places.get(&key) {
            let slot = self.touch(place);
            self.log_placement(place);
            return Some(slot);
        }
        self.slot_miss(key)
    }

    /// Marks the glyph at `place` used this frame, which keeps it from
    /// eviction until the frame ends.
    #[inline]
    fn touch(&mut self, place: GlyphPlace) -> GlyphSlot {
        self.drawn_at = self.draw_tick;
        let glyphs = &mut page_mut(&mut self.mask, &mut self.color, place.color_page).glyphs;
        let glyph = glyphs.get(place.at);
        let slot = glyph.slot;
        let used_before = std::mem::replace(&mut glyph.last_used, self.frame);
        // The order among the glyphs of one frame decides nothing: none of
        // them goes before the frame ends.
        if used_before != self.frame {
            glyphs.touch(place.at);
            if self.scope_tracking {
                self.scope_pins.push((place, used_before));
            }
        }
        slot
    }

    fn insert(
        &mut self,
        key: R::Key,
        (slot, generation): (GlyphSlot, Generation),
        alloc: Option<AllocId>,
    ) {
        self.drawn_at = self.draw_tick;
        let color_page = slot.kind.uses_color_page();
        let at = page_mut(&mut self.mask, &mut self.color, color_page)
            .glyphs
            .push_newest(PlacedGlyph {
                key,
                slot,
                generation,
                alloc,
                last_used: self.frame,
                logged_in: 0,
            });
        let place = GlyphPlace { color_page, at };
        self.places.insert(key, place);
        if self.scope_tracking {
            self.scope_pins.push((place, 0));
        }
        self.log_placement(place);
    }

    /// Adds the glyph at `place` to the open log, once however often it is
    /// drawn.
    #[inline]
    fn log_placement(&mut self, place: GlyphPlace) {
        let log = &mut self.slot_log;
        if !log.active {
            return;
        }
        let glyph = page_mut(&mut self.mask, &mut self.color, place.color_page)
            .glyphs
            .get(place.at);
        if glyph.logged_in != log.id {
            glyph.logged_in = log.id;
            log.placed.push((place, glyph.generation));
        }
    }

    /// Cold miss path: rasterize, pack, and stage a glyph not yet in `self.places`,
    /// under a new generation. An atlas whose generations are spent places nothing.
    #[cold]
    #[inline(never)]
    fn slot_miss(&mut self, key: R::Key) -> Option<GlyphSlot> {
        #[cfg(test)]
        {
            self.churn.misses += 1;
        }

        let generation = self.generations.next().ok()?;
        let image = self.rasterizer.rasterize(key)?;
        let kind = GlyphSlotKind::from_content(image.content());
        let color_page = kind.uses_color_page();
        if image.width() == 0 || image.height() == 0 {
            let slot = GlyphSlot {
                texel: [0, 0],
                size: [0, 0],
                left: image.left(),
                top: image.top(),
                pad: 0,
                kind,
            };
            self.insert(key, (slot, generation), None);
            return Some(slot);
        }

        let (allocation, pad) = self.allocate(color_page, &image)?;
        let slot = GlyphSlot {
            texel: [
                allocation.rectangle.min.x as u32 + pad,
                allocation.rectangle.min.y as u32 + pad,
            ],
            size: [image.width(), image.height()],
            left: image.left(),
            top: image.top(),
            pad,
            kind,
        };
        page_mut(&mut self.mask, &mut self.color, color_page).stage(
            slot.texel,
            slot.size,
            slot.pad,
            image.data(),
        );
        self.insert(key, (slot, generation), Some(allocation.id));
        Some(slot)
    }

    /// Finds room for `image` on its page: as is, then after growing the page,
    /// and at the device limit after evicting any slot an earlier frame drew,
    /// oldest first.
    fn allocate(
        &mut self,
        color_page: bool,
        image: &GlyphImage,
    ) -> Option<(etagere::Allocation, u32)> {
        let max = max_page_dimension(&self.device);
        if image.width() > max || image.height() > max {
            if !self.reported_full {
                self.reported_full = true;
                tracing::warn!(
                    width = image.width(),
                    height = image.height(),
                    limit = max,
                    "glyph bitmap exceeds the device's texture limit; it is not placed"
                );
            }
            return None;
        }
        let pad = if image.width().saturating_add(2 * GUTTER_TEXELS) <= max
            && image.height().saturating_add(2 * GUTTER_TEXELS) <= max
        {
            GUTTER_TEXELS
        } else {
            0
        };
        let wanted = size2(
            i32::try_from(image.width() + 2 * pad).ok()?,
            i32::try_from(image.height() + 2 * pad).ok()?,
        );
        loop {
            #[cfg(test)]
            if self.held_full {
                break;
            }
            let page = page_mut(&mut self.mask, &mut self.color, color_page);
            if let Some(allocation) = page.packer.allocate(wanted) {
                return Some((allocation, pad));
            }
            let outgrown = page.bytes();
            if page.grow(&self.device) {
                // The smaller texture goes; work already submitted may read it.
                self.dropped.add(MemoryClass::Cache, outgrown);
                self.texture_creations = self.texture_creations.saturating_add(1);
                self.bind_group_creations = self.bind_group_creations.saturating_add(1);
                self.bindings = self.bindings.over(
                    &self.device,
                    &self.layout,
                    [self.mask.view.clone(), self.color.view.clone()],
                );
                if self.can_evict() {
                    self.mark_retained();
                }
                continue;
            }
            // At the device limit every slot an earlier frame drew may go:
            // only the current frame's are still named by unsubmitted work.
            // An evicted key placed again takes a new generation, which tells
            // the recordings that hold its old one.
            let (made, evicted) = page.evict_until_allocated(&mut self.places, self.frame, wanted);
            #[cfg(test)]
            {
                self.churn.evictions += evicted;
            }
            #[cfg(not(test))]
            let _ = evicted;
            if let Some(allocation) = made {
                return Some((allocation, pad));
            }
            break;
        }
        if !self.reported_full {
            self.reported_full = true;
            let page = page_mut(&mut self.mask, &mut self.color, color_page);
            tracing::warn!(
                page = page.label(),
                size = page.size,
                "glyph atlas page is full at the device's texture limit; glyphs are being dropped this frame"
            );
        }
        // Room could free up once slots go unused: what was drawn without
        // this glyph is not to be kept.
        self.slot_log.dropped |= self.slot_log.active;
        None
    }

    /// The misses, evictions, grows and closed frames since the atlas was
    /// made.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn churn(&self) -> GlyphChurn {
        GlyphChurn {
            mask_grows: self.mask.grows,
            color_grows: self.color.grows,
            frames: self.frame.saturating_sub(1),
            ..self.churn
        }
    }

    /// Answers every later placement that needs room as a full page at the
    /// device limit does, until `full` is `false` again.
    #[cfg(test)]
    pub(crate) fn hold_full(&mut self, full: bool) {
        self.held_full = full;
    }

    /// Once per frame of any slot, as the frame ends, after its submit when it
    /// has one: the frame's slots become evictable at the device limit.
    pub(crate) fn end_frame(&mut self) {
        // A u64 frame count at one frame per microsecond lasts 584 000 years.
        self.frame += 1;
        self.retained.clear();
        self.reported_full = false;
        self.scope_tracking = false;
        self.scope_pins.clear();
    }

    /// Give back every glyph and both pages' textures: the pages start again at
    /// their first size and each glyph is rasterized and placed anew, under a
    /// new generation, when a run next asks for it. The rasterizer, with the
    /// faces registered on it, stays.
    ///
    /// Call between frames, after the last submit: no recorded run still names a
    /// slot, and dropping a texture only schedules the GPU free once the
    /// submissions that read it finish.
    pub(crate) fn reset(&mut self) {
        #[cfg(test)]
        {
            self.churn.evictions += self.places.len() as u64;
        }
        self.places.clear();
        self.retained.clear();
        // What was drawn since the log opened names texels of the pages that
        // go.
        self.slot_log.dropped |= self.slot_log.active;
        self.dropped.add(MemoryClass::Cache, self.page_bytes());
        self.mask = Page::new(&self.device, false);
        self.color = Page::new(&self.device, true);
        self.pages = self.generations.next_page().ok();
        self.bindings = self.bindings.over(
            &self.device,
            &self.layout,
            [self.mask.view.clone(), self.color.view.clone()],
        );
        self.reported_full = false;
        self.scope_tracking = false;
        self.scope_pins.clear();
    }

    /// Starts recording slots first pinned by the open
    /// [`crate::painter::ChunkScope`] (ADR-0463 §1).
    pub(crate) fn begin_scope(&mut self) {
        debug_assert!(
            !self.scope_tracking,
            "BUG: a chunk scope opened inside another"
        );
        self.scope_pins.clear();
        self.scope_tracking = true;
    }

    /// Keeps slots pinned by the completed [`crate::painter::ChunkScope`] and
    /// stops scope tracking.
    pub(crate) fn commit_scope(&mut self) {
        self.scope_tracking = false;
        self.scope_pins.clear();
    }

    /// Releases every slot that only the rewound [`crate::painter::ChunkScope`]
    /// pinned this frame, restoring its previous `last_used` (or `0` for a
    /// newly placed glyph) and making it the first its page evicts,
    /// so an atlas at the device limit can evict it within the same frame
    /// (ADR-0463 §1).
    pub(crate) fn release_scope(&mut self) {
        self.scope_tracking = false;
        let frame = self.frame;
        for (place, used_before) in self.scope_pins.drain(..).rev() {
            let glyphs = &mut page_mut(&mut self.mask, &mut self.color, place.color_page).glyphs;
            if let Some(glyph) = glyphs.peek_mut(place.at)
                && glyph.last_used == frame
            {
                glyph.last_used = used_before;
                glyphs.demote(place.at);
            }
        }
        // A glyph the scope drew may be one a recording before it drew too,
        // from the time no page could evict.
        if self.can_evict() {
            self.mark_retained();
        }
    }

    /// Counts `glyphs` colour glyphs drawn at rest whose device-size image
    /// could not be placed, so they drew their field image (ADR-0471 §2).
    pub(crate) fn count_color_glyphs_unplaced(&mut self, glyphs: u64) {
        self.color_glyphs_unplaced = self.color_glyphs_unplaced.saturating_add(glyphs);
    }

    /// The colour glyphs [`Self::count_color_glyphs_unplaced`] counted since
    /// the last call, which starts the count again.
    pub(crate) fn take_color_glyphs_unplaced(&mut self) -> u64 {
        std::mem::take(&mut self.color_glyphs_unplaced)
    }

    /// Page textures created by mid-frame atlas growth since the last read.
    pub(crate) fn take_texture_creations(&mut self) -> u64 {
        std::mem::take(&mut self.texture_creations)
    }

    /// Atlas bind groups recreated by mid-frame atlas growth since the last read.
    pub(crate) fn take_bind_group_creations(&mut self) -> u64 {
        std::mem::take(&mut self.bind_group_creations)
    }

    /// Replaces the coverage table the glyph shaders read, so a test draws
    /// text as it was drawn before the correction ([`CoverageTable::linear`]).
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn set_coverage_table(&self, table: &CoverageTable) {
        table.write(&self.queue, &self.coverage_table);
    }

    /// Starts a log of the glyphs [`Self::slot`] places, dropping any
    /// earlier one.
    pub(crate) fn log_slots(&mut self) {
        // A u64 log count at one log per microsecond lasts 584 000 years.
        self.slot_log.id += 1;
        self.slot_log.placed.clear();
        self.slot_log.dropped = false;
        self.slot_log.active = true;
    }
    /// Maximum page occupancy across mask and colour pages, in permille (`0..=1000`).
    #[must_use]
    pub(crate) fn occupancy_permille(&self) -> u16 {
        fn page_permille<K>(page: &Page<K>) -> u16 {
            let total = u64::from(page.size) * u64::from(page.size);
            if total == 0 {
                return 0;
            }
            let used = u64::try_from(page.packer.allocated_space().max(0)).unwrap_or(0);
            u16::try_from((used.saturating_mul(1000) / total).min(1000)).unwrap_or(1000)
        }
        page_permille(&self.mask).max(page_permille(&self.color))
    }

    /// The distinct glyphs placed since [`Self::log_slots`], ending the log;
    /// `None` when a glyph asked for in that time missed because its page
    /// was full, so what was drawn without it is not to be kept. The current
    /// frame's slots are never evicted, so every logged glyph is still where
    /// it was placed.
    pub(crate) fn take_slot_log(&mut self) -> Option<GlyphPlacements> {
        let log = &mut self.slot_log;
        let active = std::mem::take(&mut log.active);
        if !active || log.dropped {
            return None;
        }
        Some(GlyphPlacements {
            pages: self.pages,
            placed: log.placed.drain(..).collect(),
        })
    }

    /// Marks every glyph of `placements` used this frame, as drawing them
    /// does, so no later allocation this frame evicts them. `false` when one
    /// of them is no longer placed at its generation: evicted, or placed
    /// again since at other texels, so nothing recorded against it can be
    /// drawn (ADR-0461 §3).
    ///
    /// Only a page at its size limit evicts, so below it the pages the
    /// glyphs were placed on answer for all of them at once, and a warm
    /// frame costs a comparison a recording instead of a lookup a glyph.
    /// The marks wait in `retained` until a page gets to its limit
    /// ([`Self::mark_retained`]).
    pub(crate) fn retain(&mut self, placements: &GlyphPlacements) -> bool {
        if placements.placed.is_empty() {
            return true;
        }
        if placements.pages != self.pages {
            return false;
        }
        self.drawn_at = self.draw_tick;
        if !self.can_evict() {
            self.retained.push(Arc::clone(&placements.placed));
            return true;
        }
        placements.placed.iter().all(|&(place, generation)| {
            let current = page_mut(&mut self.mask, &mut self.color, place.color_page)
                .glyphs
                .peek(place.at)
                .is_some_and(|glyph| glyph.generation == generation);
            if current {
                let _ = self.touch(place);
            }
            current
        })
    }

    /// Whether a page is at its size limit, where the next glyph may take the
    /// place of one.
    fn can_evict(&self) -> bool {
        self.mask.at_limit || self.color.at_limit
    }

    /// Marks the glyphs of the recordings `retained` holds used this frame.
    /// Not as pins of an open scope: its rewind releases what its own chunk
    /// placed, never what a recording before it drew.
    fn mark_retained(&mut self) {
        for &(place, generation) in self.retained.iter().flat_map(|placed| placed.iter()) {
            let glyphs = &mut page_mut(&mut self.mask, &mut self.color, place.color_page).glyphs;
            if let Some(glyph) = glyphs.peek_mut(place.at)
                && glyph.generation == generation
                && glyph.last_used != self.frame
            {
                glyph.last_used = self.frame;
                glyphs.touch(place.at);
            }
        }
    }

    /// The generation `key` is placed at, without marking it used.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn generation_of(&self, key: R::Key) -> Option<Generation> {
        Some(placed(&self.places, &self.mask, &self.color, &key)?.generation)
    }

    /// The keys of `placements`, which are all still placed.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn keys_of(&self, placements: &GlyphPlacements) -> Vec<R::Key> {
        placements
            .placed
            .iter()
            .map(|&(place, generation)| {
                let page = if place.color_page {
                    &self.color
                } else {
                    &self.mask
                };
                let glyph = page.glyphs.peek(place.at).expect("the glyph is placed");
                assert_eq!(glyph.generation, generation, "the same placement");
                glyph.key
            })
            .collect()
    }

    /// Whether `key` is currently pinned for the active frame (immune to
    /// same-frame eviction).
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn is_pinned_this_frame(&self, key: R::Key) -> bool {
        placed(&self.places, &self.mask, &self.color, &key)
            .is_some_and(|glyph| glyph.last_used >= self.frame)
    }

    /// How many glyphs the atlas holds, both pages, empty glyphs included.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn len(&self) -> usize {
        self.places.len()
    }
}

/// The page a glyph of the given kind lives on, as a borrow disjoint from
/// the atlas' device/queue/rasterizer handles.
fn page_mut<'a, K>(
    mask: &'a mut Page<K>,
    color: &'a mut Page<K>,
    color_page: bool,
) -> &'a mut Page<K> {
    if color_page { color } else { mask }
}

/// The glyph `key` names, read without marking it used.
#[cfg(all(test, feature = "testing"))]
fn placed<'a, K: Eq + std::hash::Hash>(
    places: &FxHashMap<K, GlyphPlace>,
    mask: &'a Page<K>,
    color: &'a Page<K>,
    key: &K,
) -> Option<&'a PlacedGlyph<K>> {
    let place = places.get(key)?;
    let page = if place.color_page { color } else { mask };
    page.glyphs.peek(place.at)
}

/// What the glyph pipelines read an atlas through: its two pages, their
/// sampler and the coverage table, in the bind group of a run of glyphs in
/// colours.
#[derive(Clone)]
pub(crate) struct GlyphBindings {
    /// The mask page, then the colour page.
    pages: [wgpu::TextureView; 2],
    sampler: wgpu::Sampler,
    coverage: wgpu::TextureView,
    group: wgpu::BindGroup,
}

impl GlyphBindings {
    fn new(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        pages: [wgpu::TextureView; 2],
        sampler: wgpu::Sampler,
        coverage: wgpu::TextureView,
    ) -> Self {
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Glyph Atlas Bind Group"),
            layout,
            entries: &Self::entries(&pages, &sampler, &coverage),
        });
        Self {
            pages,
            sampler,
            coverage,
            group,
        }
    }

    /// These over other `pages`.
    fn over(
        &self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        pages: [wgpu::TextureView; 2],
    ) -> Self {
        let (sampler, coverage) = (self.sampler.clone(), self.coverage.clone());
        Self::new(device, layout, pages, sampler, coverage)
    }

    fn entries<'a>(
        [mask, color]: &'a [wgpu::TextureView; 2],
        sampler: &'a wgpu::Sampler,
        coverage: &'a wgpu::TextureView,
    ) -> [wgpu::BindGroupEntry<'a>; 4] {
        let entry = |binding, resource| wgpu::BindGroupEntry { binding, resource };
        [
            entry(0, wgpu::BindingResource::TextureView(mask)),
            entry(1, wgpu::BindingResource::TextureView(color)),
            entry(2, wgpu::BindingResource::Sampler(sampler)),
            entry(3, wgpu::BindingResource::TextureView(coverage)),
        ]
    }

    /// The bind group of a run of glyphs in colours.
    pub(crate) fn group(&self) -> &wgpu::BindGroup {
        &self.group
    }

    /// The bind group, of `layout`, of a run of glyphs in gradients whose
    /// stops are read through `stops` (ADR-0509).
    pub(crate) fn with_stops(
        &self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        stops: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        let [mask, color, sampler, coverage] =
            Self::entries(&self.pages, &self.sampler, &self.coverage);
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Glyph Atlas And Gradient Stops Bind Group"),
            layout,
            entries: &[
                mask,
                color,
                sampler,
                coverage,
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(stops),
                },
            ],
        })
    }
}

impl<R: GlyphRasterizer> GlyphAtlas<R> {
    /// The bytes of both pages' textures.
    pub(crate) fn page_bytes(&self) -> u64 {
        self.mask.bytes() + self.color.bytes()
    }

    /// Closes the frame and moves to the next draw, as a painter frame that
    /// advances the ledger's tick does.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn next_draw(&mut self) {
        self.end_frame();
        let next = self.draw_tick.next();
        MemoryHolder::begin_draw(self, next);
    }
}

impl<R: GlyphRasterizer> MemoryHolder for GlyphAtlas<R> {
    /// The first pages, which every text frame binds, are pinned; what the
    /// pages grew past their first size is the cache class.
    fn report(&mut self, report: &mut HolderReport<'_>) {
        let bytes = self.page_bytes();
        let kind = MemoryHolderKind::Glyphs;
        report.held(kind, MemoryClass::Pinned, self.initial_bytes);
        report.held(
            kind,
            MemoryClass::Cache,
            bytes.saturating_sub(self.initial_bytes),
        );
        report.dropped(kind, &mut self.dropped);
    }

    fn begin_draw(&mut self, now: DrawTick) {
        self.draw_tick = now;
    }

    fn oldest(&self, class: MemoryClass, now: DrawTick) -> Option<DrawTick> {
        if class != MemoryClass::Cache || self.page_bytes() <= self.initial_bytes {
            return None;
        }
        // The pages go whole, so their age is their newest glyph's.
        (self.drawn_at < now).then_some(self.drawn_at)
    }

    fn evict_oldest(&mut self, class: MemoryClass, before: DrawTick, _need: u64) -> Evicted {
        if class != MemoryClass::Cache || self.page_bytes() <= self.initial_bytes {
            return Evicted::default();
        }
        if self.drawn_at >= before {
            return Evicted::default();
        }
        let held = self.page_bytes();
        self.reset();
        Evicted {
            bytes: held.saturating_sub(self.page_bytes()),
        }
    }
}

/// The atlas over rasterizers other than the default: a scripted fake that
/// shows what the atlas does with each answer, and the Parley path's
/// `FontRasterizer`.
#[cfg(all(test, feature = "testing"))]
mod rasterizer_tests {
    use std::sync::Arc;

    use flui_painting::glyphs::{FaceKey, FontRasterizer, GlyphKey, SubpixelBin};
    use flui_painting::{glyphs::GlyphContent, glyphs::GlyphImage, glyphs::GlyphRasterizer};

    use super::{GlyphAtlas, GlyphPlacements, GlyphSlotKind};

    fn atlas<R: GlyphRasterizer>(rasterizer: R) -> GlyphAtlas<R> {
        let (device, queue) = crate::tests::support::test_device_and_queue("Glyph Atlas Test");
        atlas_on(device, queue, rasterizer)
    }

    fn atlas_on<R: GlyphRasterizer>(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        rasterizer: R,
    ) -> GlyphAtlas<R> {
        let pipelines = crate::replay::pipeline_set::PipelineSet::new(
            crate::device::pipeline_device::PipelineSource::default().ahead(&device),
            wgpu::TextureFormat::Rgba8Unorm,
        );
        GlyphAtlas::new(
            device,
            queue,
            &pipelines.glyph_atlas_bind_group_layout,
            rasterizer,
        )
    }

    /// A device whose textures are at most `limit` texels a side, so a page
    /// reaches its limit at a few glyphs.
    fn device_of_limit(limit: u32) -> (Arc<wgpu::Device>, Arc<wgpu::Queue>) {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle().with_env());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            apply_limit_buckets: false,
            ..Default::default()
        }))
        .expect("GPU adapter for the glyph atlas");
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits: wgpu::Limits {
                max_texture_dimension_2d: limit,
                ..Default::default()
            },
            ..Default::default()
        }))
        .expect("a device of a bounded texture size");
        (Arc::new(device), Arc::new(queue))
    }

    /// Draws `key` in a recording of its own, and answers what it placed.
    fn place<R: GlyphRasterizer>(atlas: &mut GlyphAtlas<R>, key: R::Key) -> GlyphPlacements {
        atlas.log_slots();
        assert!(atlas.slot(key).is_some(), "the glyph is placed");
        atlas.take_slot_log().expect("a placed glyph keeps the log")
    }

    const FACE: FaceKey = FaceKey {
        blob_id: 1,
        index: 0,
    };

    fn font_rasterizer() -> FontRasterizer {
        let mut rasterizer = FontRasterizer::new();
        rasterizer
            .fonts_mut()
            .register_face(FACE, Arc::new(flui_painting::fonts::ROBOTO_REGULAR))
            .expect("Roboto is a face");
        rasterizer
    }

    fn key(glyph_id: u16, size: f32) -> GlyphKey {
        GlyphKey::new(FACE, glyph_id, size, SubpixelBin::Zero)
    }

    #[test]
    fn rasterized_glyphs_land_and_equal_keys_share_a_slot() {
        let mut atlas = atlas(font_rasterizer());
        let first: Vec<_> = (1..=200)
            .map(|gid| atlas.slot(key(gid, 18.0)).expect("placed"))
            .collect();
        let held = atlas.len();
        for (gid, before) in (1..=200).zip(&first) {
            let again = atlas.slot(key(gid, 18.0)).expect("placed");
            assert_eq!(again.texel, before.texel, "glyph {gid}");
            assert_eq!(again.size, before.size, "glyph {gid}");
        }
        assert_eq!(atlas.len(), held, "the second pass hits the cache");
        assert!(
            first.iter().all(|slot| slot.kind == GlyphSlotKind::Mask),
            "Roboto is masks"
        );
        assert!(
            first.iter().filter(|slot| !slot.is_empty()).count() > 100,
            "most glyphs have ink"
        );
    }

    #[test]
    fn resetting_drops_every_glyph_and_the_next_one_places_again() {
        let mut atlas = atlas(font_rasterizer());
        let before = atlas.slot(key(40, 18.0)).expect("placed");
        assert!(atlas.len() > 0);

        atlas.reset();

        assert_eq!(atlas.len(), 0, "no glyph survives the reset");
        let after = atlas.slot(key(40, 18.0)).expect("placed again");
        assert_eq!(after.size, before.size, "the rasterizer kept its face");
        assert_eq!(atlas.len(), 1);
    }

    /// A log names each placed glyph once. A glyph that misses because its
    /// page is full, which room freed later could place, leaves no log, so
    /// what was drawn without it is not kept to replay; one that misses the
    /// same way every frame (the rasterizer has no bitmap for it, or it is
    /// wider than the device allows) leaves the log as it is.
    #[test]
    fn a_glyph_the_atlas_cannot_place_leaves_no_slot_log() {
        /// Key 0 is wider than the device, key 1 has no bitmap, keys from
        /// 10 on are `big` texels square, the others one texel.
        struct Sized {
            wide: u32,
            big: u32,
        }
        impl GlyphRasterizer for Sized {
            type Key = u32;

            fn rasterize(&mut self, key: u32) -> Option<GlyphImage> {
                let [width, height] = match key {
                    0 => [self.wide, 1],
                    1 => return None,
                    10.. => [self.big, self.big],
                    _ => [1, 1],
                };
                Some(
                    GlyphImage::try_new(
                        0,
                        1,
                        width,
                        height,
                        GlyphContent::Mask,
                        vec![255; (width * height) as usize],
                    )
                    .expect("a mask bitmap has valid bytes"),
                )
            }
        }
        let (device, queue) = device_of_limit(512);
        let mut atlas = atlas_on(
            device,
            queue,
            Sized {
                wide: 513,
                big: 200,
            },
        );

        let logged_keys = |atlas: &mut GlyphAtlas<Sized>| {
            atlas.take_slot_log().map(|log| {
                let mut keys = atlas.keys_of(&log);
                keys.sort_unstable();
                keys
            })
        };
        atlas.log_slots();
        atlas.slot(2).expect("a one-texel glyph is placed");
        atlas.slot(2).expect("a one-texel glyph is placed");
        atlas.slot(3).expect("a one-texel glyph is placed");
        assert_eq!(
            logged_keys(&mut atlas),
            Some(vec![2, 3]),
            "each placed glyph once"
        );

        for (row, key) in [("wider than the device", 0), ("no bitmap", 1)] {
            atlas.log_slots();
            atlas.slot(2).expect("a one-texel glyph is placed");
            assert!(atlas.slot(key).is_none(), "{row}: precondition: not placed");
            assert_eq!(
                logged_keys(&mut atlas),
                Some(vec![2]),
                "{row}: a miss that repeats every frame keeps the log"
            );
        }

        atlas.log_slots();
        let full = (10..30).find(|&key| atlas.slot(key).is_none());
        assert!(full.is_some(), "precondition: big glyphs fill the page");
        assert_eq!(atlas.take_slot_log(), None, "a full page leaves no log");
        assert_eq!(atlas.take_slot_log(), None, "the log ended");
    }

    fn oversized_admission(extent: [u32; 2]) {
        struct OversizedRasterizer {
            extent: [u32; 2],
            calls: [usize; 2],
        }
        impl GlyphRasterizer for OversizedRasterizer {
            type Key = usize;

            fn rasterize(&mut self, key: usize) -> Option<GlyphImage> {
                self.calls[key] += 1;
                let [width, height] = if key == 0 && self.calls[key] == 1 {
                    self.extent
                } else {
                    [1, 1]
                };
                Some(
                    GlyphImage::try_new(
                        0,
                        1,
                        width,
                        height,
                        GlyphContent::Mask,
                        vec![255; (width * height) as usize],
                    )
                    .expect("device-oversized bitmap has valid CPU bytes"),
                )
            }
        }
        // Keep the device limit small so the source-negative control cannot
        // allocate large textures while demonstrating unnecessary growth.
        let (device, queue) = device_of_limit(512);
        let mut atlas = atlas_on(
            device,
            queue,
            OversizedRasterizer {
                extent,
                calls: [0; 2],
            },
        );
        let healthy = atlas.slot(1).expect("healthy glyph before rejection");
        assert!(
            atlas.slot(0).is_none(),
            "oversized bitmap must not be admitted"
        );
        assert_eq!(
            atlas.rasterizer.calls[1], 1,
            "device-oversized admission rasterizes no healthy glyph again"
        );
        assert_eq!(
            atlas
                .slot(1)
                .expect("healthy cache survives rejection")
                .texel,
            healthy.texel
        );
        assert_eq!(
            atlas.slot(0).expect("next valid bitmap retries").size,
            [1, 1]
        );
        atlas.next_draw();
        assert!(atlas.slot(0).is_some(), "retry survives frame retirement");
    }

    fn oversized_width_retries_without_growth() {
        oversized_admission([513, 1]);
    }

    fn oversized_height_retries_without_growth() {
        oversized_admission([1, 513]);
    }

    #[test]
    fn a_device_oversized_glyph_retries_without_growth() {
        let mut failed = Vec::new();
        for (name, case) in [
            (
                "device-oversized width",
                oversized_width_retries_without_growth as fn(),
            ),
            (
                "device-oversized height",
                oversized_height_retries_without_growth as fn(),
            ),
        ] {
            if std::panic::catch_unwind(case).is_err() {
                failed.push(name);
            }
        }
        assert!(
            failed.is_empty(),
            "device-oversized admission failed: {failed:?}"
        );
    }

    /// A page that grows from 2048 to 4096 texels keeps every slot at its
    /// texels and asks the rasterizer for nothing: each glyph is rasterized
    /// once, when it is first placed, and its texels are on the larger page
    /// where its slot says.
    #[test]
    fn a_grow_to_4096_copies_every_slot_and_rasterizes_no_glyph() {
        /// Every key is a 700-texel square filled with `key + 1`.
        struct Tiles {
            calls: Vec<usize>,
        }
        impl GlyphRasterizer for Tiles {
            type Key = usize;

            fn rasterize(&mut self, key: usize) -> Option<GlyphImage> {
                self.calls[key] += 1;
                let fill = u8::try_from(key + 1).expect("BUG: fewer than 255 tiles");
                GlyphImage::try_new(0, 0, 700, 700, GlyphContent::Mask, vec![fill; 700 * 700]).ok()
            }
        }
        const TILES: usize = 64;
        let mut atlas = atlas(Tiles {
            calls: vec![0; TILES],
        });
        let limit = super::max_page_dimension(&atlas.device);
        if limit < 4096 {
            eprintln!("skipped: the device caps a glyph page at {limit} texels, under 4096");
            return;
        }

        // One frame, so no slot is evicted: the page grows until it holds them.
        let mut slots = Vec::new();
        let mut placed_at_2048 = 0;
        for key in 0..TILES {
            if atlas.mask.size == 4096 {
                break;
            }
            if atlas.mask.size == 2048 {
                placed_at_2048 = slots.len();
            }
            slots.push(atlas.slot(key).expect("a tile is placed"));
        }
        assert_eq!(atlas.mask.size, 4096, "precondition: the page grew to 4096");
        assert!(
            placed_at_2048 > 1,
            "precondition: the page held {placed_at_2048} tiles when it grew from 2048"
        );

        for (key, slot) in slots.iter().enumerate() {
            assert_eq!(
                atlas.rasterizer.calls[key], 1,
                "tile {key} is rasterized once, when it is placed, and never by a grow"
            );
            let again = atlas.slot(key).expect("a placed tile stays placed");
            assert_eq!(again.texel, slot.texel, "tile {key} keeps its texels");
            assert_eq!(atlas.rasterizer.calls[key], 1, "tile {key} is a hit");
            let stride = atlas.mask.size as usize;
            let fill = u8::try_from(key + 1).expect("BUG: fewer than 255 tiles");
            for row in [0, 349, 699] {
                let start = (slot.texel[1] as usize + row) * stride + slot.texel[0] as usize;
                assert!(
                    atlas.mask.shadow[start..start + 700]
                        .iter()
                        .all(|&texel| texel == fill),
                    "tile {key}, row {row}: the grown page holds the tile's texels at its slot"
                );
            }
        }
        assert_eq!(atlas.churn().evictions, 0, "a grow drops no glyph");
    }

    /// The first pages are a pinned charge and what they grew past them a
    /// cache-class charge. The ledger frees the growth whole once the draw
    /// tick of the pages' last glyph is older than the current draw's, and
    /// keeps it while a glyph on them is used in the current draw, however
    /// many atlas frames have closed in it.
    ///
    /// Red-check: stamp no draw tick in `touch`, and the hit row's
    /// growth is freed under the glyph its draw uses; age the pages by the
    /// atlas frame counter, and the frames closed in one draw free the
    /// growth of the hit row too.
    #[test]
    fn a_grown_page_is_freed_whole_only_after_a_draw_that_uses_none_of_its_glyphs() {
        use crate::resources::memory::{MemoryClass, MemoryHolder, MemoryLedger};

        /// Every key is a 700-texel square.
        struct Tiles;
        impl GlyphRasterizer for Tiles {
            type Key = usize;

            fn rasterize(&mut self, _key: usize) -> Option<GlyphImage> {
                GlyphImage::try_new(0, 0, 700, 700, GlyphContent::Mask, vec![255; 700 * 700]).ok()
            }
        }

        for (row, used_in_the_next_draw) in [("idle draw", false), ("hit in the draw", true)] {
            let mut atlas = atlas(Tiles);
            let mut ledger = MemoryLedger::default();
            let first = atlas.page_bytes();
            atlas.next_draw();
            let mut key = 0;
            while atlas.page_bytes() == first {
                assert!(atlas.slot(key).is_some(), "{row}: tile {key} is placed");
                key += 1;
            }
            let grown = atlas.page_bytes();
            // The outgrown pages retire at the report and go at the sweep.
            let _ = ledger.measure(&mut [&mut atlas]);
            let done = crate::device::domain::SubmissionSerial::default();
            ledger.sweep(done, done);
            let memory = ledger.measure(&mut [&mut atlas]);
            assert_eq!(
                (memory.pinned, memory.cache),
                (first, grown - first),
                "{row}: the first pages are pinned, the growth is cache"
            );

            atlas.next_draw();
            if used_in_the_next_draw {
                assert!(atlas.slot(0).is_some(), "{row}: tile 0 is a hit");
            }
            for _ in 0..3 {
                atlas.end_frame();
            }
            let now = atlas.draw_tick;
            let evicted = atlas.evict_oldest(MemoryClass::Cache, now, u64::MAX);
            if used_in_the_next_draw {
                assert_eq!(
                    (atlas.oldest(MemoryClass::Cache, now), evicted.bytes),
                    (None, 0),
                    "{row}: a glyph of this draw keeps the growth"
                );
                assert_eq!(atlas.page_bytes(), grown, "{row}");
            } else {
                assert_eq!(evicted.bytes, grown - first, "{row}: the growth goes whole");
                let _ = ledger.measure(&mut [&mut atlas]);
                ledger.sweep(done, done);
                let memory = ledger.measure(&mut [&mut atlas]);
                assert_eq!(
                    (atlas.page_bytes(), memory.pinned, memory.cache),
                    (first, first, 0),
                    "{row}: the first pages stay pinned"
                );
            }
        }
    }

    /// A glyph keeps its generation while its page grows, and takes a new one
    /// when it is placed again after the atlas let it go: a recording that
    /// holds the old one no longer retains it.
    ///
    /// Red-check: let `retain` ignore the generation, and the glyph placed
    /// again is retained under the generation of its first placement.
    #[test]
    fn a_glyph_placed_again_takes_a_new_generation_and_a_grown_page_keeps_it() {
        /// Every key is a 700-texel square, so a few grow the first page.
        struct Tiles;
        impl GlyphRasterizer for Tiles {
            type Key = usize;

            fn rasterize(&mut self, _key: usize) -> Option<GlyphImage> {
                GlyphImage::try_new(0, 0, 700, 700, GlyphContent::Mask, vec![255; 700 * 700]).ok()
            }
        }

        let mut atlas = atlas(Tiles);
        let placed = place(&mut atlas, 0);
        let generation = atlas.generation_of(0);
        let first = atlas.page_bytes();
        let mut key = 1;
        while atlas.page_bytes() == first {
            assert!(atlas.slot(key).is_some(), "tile {key} is placed");
            key += 1;
        }
        assert_eq!(
            atlas.generation_of(0),
            generation,
            "a grown page keeps the glyph's placement"
        );
        assert!(atlas.retain(&placed), "and a recording retains it");

        atlas.reset();
        let again = place(&mut atlas, 0);
        assert_ne!(
            atlas.generation_of(0),
            generation,
            "a new placement, a new generation"
        );
        assert!(
            !atlas.retain(&placed),
            "the first placement's generation is not retained"
        );
        assert!(atlas.retain(&again));

        atlas.log_slots();
        assert!(atlas.slot(0).is_some());
        atlas.reset();
        assert!(
            atlas.take_slot_log().is_none(),
            "what was drawn on the pages that went is not kept"
        );
    }

    /// A recording's glyphs are kept without a look at any of them while no
    /// page can evict, so not even a glyph at another generation is noticed,
    /// and each is looked at and marked used once one can.
    ///
    /// Red-check: take the return for pages below their limit out of
    /// `retain`, and the first row visits every glyph; let that return follow
    /// a look at each generation, and the row notices the foreign one.
    #[test]
    fn a_recording_visits_its_glyphs_only_when_a_page_can_evict() {
        for (row, limit, visits_each) in [("below the limit", 1024, false), ("at it", 512, true)] {
            let (device, queue) = device_of_limit(limit);
            let mut atlas = atlas_on(device, queue, font_rasterizer());
            atlas.log_slots();
            for glyph in 1..=100 {
                let _ = atlas.slot(key(glyph, 12.0));
            }
            let placed = atlas.take_slot_log().expect("the glyphs fit");
            atlas.next_draw();
            let _ = atlas.mask.glyphs.take_visits();
            assert!(atlas.retain(&placed), "{row}");
            let visits = atlas.mask.glyphs.take_visits();
            assert!(
                if visits_each {
                    visits >= 100
                } else {
                    visits == 0
                },
                "{row}: {visits} visits"
            );

            let foreign = atlas.generations.next().expect("a generation is left");
            let foreign = GlyphPlacements {
                pages: placed.pages,
                placed: placed.placed.iter().map(|&(at, _)| (at, foreign)).collect(),
            };
            assert_eq!(
                atlas.retain(&foreign),
                !visits_each,
                "{row}: only a look finds a foreign generation"
            );
        }
    }

    /// The frame a page grows to its limit in may evict from there on, and
    /// nothing it drew: a recording spliced before the page grew keeps its
    /// glyph, also when a scope that drew the glyph again is rewound.
    ///
    /// Red-check: without the marks where a page gets to its limit, or in
    /// `release_scope` for the rewound rows, the recording's glyph is evicted
    /// by the frame that drew it; with `can_evict` asking the mask page alone,
    /// a colour page at its limit is not seen to be there; with the list of
    /// recordings kept past its frame, the frame before pins its glyph too.
    #[test]
    fn the_frame_that_brings_a_page_to_its_limit_keeps_what_it_drew() {
        /// Every key is a square of 200 texels: a page at the limit holds 25.
        struct Tiles(GlyphContent);
        impl GlyphRasterizer for Tiles {
            type Key = usize;

            fn rasterize(&mut self, _key: usize) -> Option<GlyphImage> {
                let bytes = match self.0 {
                    GlyphContent::Mask => 200 * 200,
                    _ => 200 * 200 * 4,
                };
                GlyphImage::try_new(0, 0, 200, 200, self.0, vec![255; bytes]).ok()
            }
        }

        for (content, rewound) in [
            (GlyphContent::Mask, false),
            (GlyphContent::Mask, true),
            (GlyphContent::Color, false),
            (GlyphContent::Color, true),
        ] {
            let row = format!("{content:?}, a scope rewound: {rewound}");
            let (device, queue) = device_of_limit(1024);
            let mut atlas = atlas_on(device, queue, Tiles(content));
            let recording = place(&mut atlas, 0);
            let earlier = place(&mut atlas, 1);
            assert!(atlas.retain(&earlier), "{row}: drawn the frame before");
            atlas.next_draw();

            assert!(!atlas.can_evict(), "{row}: precondition: room to grow");
            assert!(atlas.retain(&recording), "{row}: drawn this frame");
            let mut unplaced = 2..64;
            if rewound {
                atlas.begin_scope();
                assert!(atlas.slot(0).is_some(), "{row}: drawn in the scope too");
            }
            while !atlas.can_evict() {
                let key = unplaced.next().expect("the page grows to its limit");
                assert!(atlas.slot(key).is_some(), "{row}: a page grows for {key}");
            }
            if rewound {
                atlas.release_scope();
            }
            let filled = unplaced
                .by_ref()
                .take_while(|&key| atlas.slot(key).is_some())
                .count();
            assert!(filled > 0, "{row}: the page had room");
            assert!(
                !unplaced.is_empty(),
                "{row}: the frame's own glyphs fill it"
            );
            assert_eq!(
                atlas.generation_of(1),
                None,
                "{row}: a glyph the frame did not draw made room"
            );
            assert!(atlas.retain(&recording), "{row}: one it drew did not");
        }
    }

    #[test]
    fn generational_lru_evicts_oldest_frame_first_and_keeps_recent_frames_cached() {
        struct CountedTile {
            calls: [usize; 16],
        }
        impl GlyphRasterizer for CountedTile {
            type Key = usize;

            fn rasterize(&mut self, key: usize) -> Option<GlyphImage> {
                self.calls[key] += 1;
                GlyphImage::try_new(0, 160, 160, 160, GlyphContent::Mask, vec![200; 160 * 160]).ok()
            }
        }

        let (device, queue) = device_of_limit(512);
        let mut atlas = atlas_on(device, queue, CountedTile { calls: [0; 16] });
        // Place one glyph per frame until the 512x512 page overflows and triggers
        // its first generational LRU eviction.
        let mut overflow_key = None;
        for key in 0..16 {
            let evictions = atlas.churn().evictions;
            assert!(atlas.slot(key).is_some(), "slot {key} placed");
            if atlas.churn().evictions > evictions {
                overflow_key = Some(key);
                break;
            }
            atlas.next_draw();
        }
        let k = overflow_key.expect("512x512 page overflows within 16 tiles");
        assert!(
            k >= 4,
            "page holds multiple shelves before overflow (got {k})"
        );
        // Generational LRU evicts oldest frames first until a bucket shelf clears,
        // keeping the newer multi-frame shelf cached instead of wiping every prior frame.
        let survived = atlas.len() - 1;
        assert!(
            survived >= 2,
            "generational LRU must keep recent multi-frame glyphs cached, got {survived}"
        );

        // The most recent `survived` prior frames (`(k - survived)..k`) must remain cache hits (`calls == 1`),
        // whereas frame 0 (`key 0`) was evicted first and re-rasterizes (`calls == 2`).
        for recent in (k - survived)..k {
            assert!(atlas.slot(recent).is_some());
            assert_eq!(
                atlas.rasterizer.calls[recent], 1,
                "recent multi-frame glyph {recent} stayed cached across LRU eviction"
            );
        }
        atlas.next_draw();
        assert!(atlas.slot(0).is_some());
        assert_eq!(
            atlas.rasterizer.calls[0], 2,
            "evicted oldest frame-0 glyph re-rasterizes on next request"
        );
    }

    /// At the device limit a glyph is placed in the room the older glyphs
    /// leave, but the shelves they leave keep their heights while a later
    /// shelf still holds a glyph the current frame drew: evicting every older
    /// glyph can leave no shelf tall enough. The glyph is dropped for the
    /// frame and the evictions stand. Holding a glyph on the first shelf
    /// instead lets the emptied shelves below it go, and the glyph fits.
    ///
    /// Red-check: evict the current frame's glyphs too, and the held glyph
    /// goes with the rest, the shelves empty and the tall glyph is placed.
    #[test]
    fn at_the_limit_a_glyph_no_freed_shelf_fits_is_dropped_and_the_evictions_stand() {
        /// Key 0 is a tall square; every other key a small one.
        struct Shelves;
        impl GlyphRasterizer for Shelves {
            type Key = u32;

            fn rasterize(&mut self, key: u32) -> Option<GlyphImage> {
                let (top, side) = if key == 0 { (100, 100) } else { (10, 10) };
                GlyphImage::try_new(
                    0,
                    top,
                    side,
                    side,
                    GlyphContent::Mask,
                    vec![255; (side * side) as usize],
                )
                .ok()
            }
        }

        for (row, held_on_the_last_shelf) in
            [("last shelf held", true), ("first shelf held", false)]
        {
            // A 512-texel limit: the mask page starts at its limit.
            let (device, queue) = device_of_limit(512);
            let mut atlas = atlas_on(device, queue, Shelves);

            // One frame fills the page with small glyphs: none is evictable
            // while it draws, so the first that finds no room is dropped.
            let placed: Vec<(u32, u32)> = (1..10_000)
                .map_while(|key| atlas.slot(key).map(|slot| (key, slot.texel[1])))
                .collect();
            assert!(placed.len() > 1_000, "{row}: precondition: the page filled");
            atlas.end_frame();

            let held = if held_on_the_last_shelf {
                placed.iter().max_by_key(|(_, y)| *y)
            } else {
                placed.iter().min_by_key(|(_, y)| *y)
            }
            .map(|(key, _)| *key)
            .expect("the page holds glyphs");
            let before = atlas.slot(held).expect("the held glyph is placed");
            let evictions = atlas.churn().evictions;

            let tall = atlas.slot(0);
            assert!(
                atlas.churn().evictions > evictions,
                "{row}: the older glyphs were evicted"
            );
            assert_eq!(
                atlas.slot(held).map(|slot| slot.texel),
                Some(before.texel),
                "{row}: the current frame's glyph stayed"
            );
            if held_on_the_last_shelf {
                assert!(tall.is_none(), "{row}: no freed shelf holds the tall glyph");
                assert_eq!(atlas.len(), 1, "{row}: every older glyph stayed evicted");
            } else {
                assert!(tall.is_some(), "{row}: the emptied shelves made room");
            }
        }
    }

    #[test]
    fn packed_slots_carry_a_zeroed_one_texel_gutter() {
        let mut atlas = atlas(font_rasterizer());
        let slot = atlas.slot(key(36, 24.0)).expect("glyph placed");
        assert!(!slot.is_empty());
        assert_eq!(slot.pad, 1, "ordinary glyph reserves a 1-texel gutter");
        assert!(slot.texel[0] >= 1 && slot.texel[1] >= 1);

        let stride = atlas.mask.size as usize;
        let x0 = (slot.texel[0] - 1) as usize;
        let y0 = (slot.texel[1] - 1) as usize;
        let x1 = (slot.texel[0] + slot.size[0]) as usize;
        let y1 = (slot.texel[1] + slot.size[1]) as usize;
        for x in x0..=x1 {
            assert_eq!(atlas.mask.shadow[y0 * stride + x], 0, "top gutter zeroed");
            assert_eq!(
                atlas.mask.shadow[y1 * stride + x],
                0,
                "bottom gutter zeroed"
            );
        }
        for y in y0..=y1 {
            assert_eq!(atlas.mask.shadow[y * stride + x0], 0, "left gutter zeroed");
            assert_eq!(atlas.mask.shadow[y * stride + x1], 0, "right gutter zeroed");
        }
    }

    #[test]
    fn overflow_lru_eviction_updates_recency_on_retain_and_hits_in_constant_steps() {
        #[derive(Clone, Debug)]
        struct CountedTile {
            calls: [u32; 32],
        }

        impl GlyphRasterizer for CountedTile {
            type Key = usize;

            fn rasterize(&mut self, key: usize) -> Option<GlyphImage> {
                self.calls[key] += 1;
                GlyphImage::try_new(0, 110, 260, 110, GlyphContent::Mask, vec![255; 260 * 110]).ok()
            }
        }

        let (device, queue) = device_of_limit(512);
        let mut atlas = atlas_on(device, queue, CountedTile { calls: [0; 32] });
        // Place glyphs 0, 1, 2, 3 on frames 0, 1, 2, 3 (fits 4 single-tile shelves of 262x112 on 512x512).
        let mut second = GlyphPlacements::default();
        for key in 0..4 {
            let placed = place(&mut atlas, key);
            if key == 1 {
                second = placed;
            }
            atlas.next_draw();
        }
        // Frame 4: touch glyph 0 via `slot` and glyph 1 via `retain`, leaving glyph 2 as the oldest!
        assert!(atlas.slot(0).is_some());
        assert!(atlas.retain(&second));
        atlas.next_draw();

        // Frame 5: placing glyph 4 overflows 512x512 and must evict glyph 2 first, keeping 0, 1, 3.
        let evicted_before = atlas.churn().evictions;
        assert!(atlas.slot(4).is_some());
        assert_eq!(
            atlas.churn().evictions - evicted_before,
            1,
            "the one evicted glyph makes the room"
        );
        assert!(atlas.slot(0).is_some());
        assert!(atlas.slot(1).is_some());
        assert!(atlas.slot(3).is_some());
        assert_eq!(
            atlas.rasterizer.calls[0], 1,
            "touched glyph 0 stayed cached"
        );
        assert_eq!(
            atlas.rasterizer.calls[1], 1,
            "retained glyph 1 stayed cached"
        );
        assert_eq!(atlas.rasterizer.calls[3], 1, "newer glyph 3 stayed cached");
        atlas.next_draw();
        assert!(atlas.slot(2).is_some());
        assert_eq!(
            atlas.rasterizer.calls[2], 2,
            "oldest untouched glyph 2 was evicted first"
        );
    }

    #[test]
    fn dirty_rects_keep_distant_glyphs_separate_and_coalesce_neighbors() {
        let mut dirty = super::DirtyRects::default();
        dirty.insert([0, 0, 24, 24]);
        dirty.insert([24, 0, 48, 24]);
        assert_eq!(dirty.rects.as_slice(), &[[0, 0, 48, 24]]);

        dirty.insert([4000, 4000, 4024, 4024]);
        assert_eq!(dirty.rects.len(), 2);
        let uploaded_texels: u64 = dirty
            .rects
            .iter()
            .map(|&r| super::DirtyRects::rect_area(r))
            .sum();
        assert_eq!(uploaded_texels, 48 * 24 + 24 * 24);
    }

    #[test]
    fn dirty_rects_stay_bounded_at_max_rects() {
        let mut dirty = super::DirtyRects::default();
        for i in 0..16u32 {
            let o = i * 256;
            dirty.insert([o, o, o + 16, o + 16]);
        }
        assert_eq!(dirty.rects.len(), super::DirtyRects::MAX_RECTS);
        for i in 0..16u32 {
            let o = i * 256;
            assert!(
                dirty
                    .rects
                    .iter()
                    .any(|&r| r[0] <= o && r[1] <= o && r[2] >= o + 16 && r[3] >= o + 16),
                "rect {i} must remain covered after bounded merge"
            );
        }
    }
}

// The atlas moves to the raster thread and is used there alone (ADR-0091 §4).
static_assertions::assert_impl_all!(TextAtlas: Send);
static_assertions::assert_not_impl_any!(TextAtlas: Sync);
