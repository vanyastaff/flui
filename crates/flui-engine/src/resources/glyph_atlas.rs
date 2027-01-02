//! The glyph atlas: rasterised glyph bitmaps on two GPU pages.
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
//! GPU validation panic: [`GlyphImage`]
//! guarantees valid CPU bitmap storage, and device-sized admission belongs
//! here.
//!
//! Two pages, because a 1-channel coverage mask and 4-channel colour / MSDF
//! glyphs need different texel formats: `R8Unorm` for the mask page the
//! fragment shader tints, and `Rgba8Unorm` for colour emoji / `COLRv1` bitmaps
//! and 3-channel MSDF distance fields. Beside the two pages the bind group
//! carries the coverage table (`glyph_coverage`), the 256 × 8 `R8Unorm`
//! texture the glyph shaders correct a mask's and a distance field's coverage
//! through for the blend of text (ADR-0471 §1).
//!
//! # A page is made of tiles
//!
//! A page is a grid of cells, and a tile lies on one of them, or on a block
//! of them for a glyph too large for one (ADR-0511). A tile fills once, and
//! goes whole. [`tiles`] holds the records of a page: in what order it makes
//! room, what an open frame holds in place, how it gives memory back.
//! [`page_texture`] brings the page's texture to the records, once before a
//! frame's passes and once after a shrink ([`GlyphAtlas::send`]).
//!
//! One atlas serves every slot of a `GpuContext` (ADR-0305 §1), and
//! [`GlyphAtlas::end_frame`] closes an atlas frame once per frame of any of
//! them, submitted or not. A tile the open frame read neither goes nor moves:
//! an instance it recorded names texels of the page until the frame submits.
//! A tile only an earlier frame read may go: the write into its texels runs at
//! the next submit, after every submission that read them, in queue order.
//!
//! Every tile carries a [`Generation`](super::generation::Generation), new
//! when it opens and when it moves, and a kept recording holds the generation
//! of each tile it read ([`GlyphPlacements`]). Its splice finds a tile gone or
//! moved since by [`GlyphAtlas::retain`], and records again (ADR-0511 §4).
//! [`reads`] holds what a glyph's read marks, and when it has to.
//!
//! # Font sources
//!
//! Font blob ids are local to the image that shapes a scene. Each
//! [`FontSource`] has a rasterizer and a table of its glyphs, and the glyphs
//! of all of them share the tiles.

use std::sync::Arc;

use flui_foundation::MemoryHolderKind;
use flui_painting::glyphs::{
    FieldFineness, FontRasterizer, GlyphContent, GlyphImage, GlyphRasterizer,
};
use rustc_hash::{FxHashMap, FxHashSet};
use smallvec::SmallVec;

#[cfg(all(test, feature = "testing"))]
use super::generation::Generation;
use super::generation::GenerationMint;
use super::glyph_coverage::CoverageTable;
use crate::device::encoder::FrameEncoder;
use crate::resources::memory::{
    DrawTick, DroppedBytes, EvictionResult, HolderReport, MemoryClass, MemoryHolder,
};
use crate::resources::texture_pool::IDLE_EVICTION_DRAWS;

mod page_texture;
mod reads;
mod skyline;
mod texels;
mod tiles;

use page_texture::PageTexture;
pub(crate) use reads::GlyphPlacements;
use reads::Reads;
use tiles::{Gone, Page, Place};

/// The clear texels on each side of a glyph's bitmap, which nothing else is
/// written to: a glyph drawn off the pixel grid fades into them.
pub(crate) const GLYPH_BORDER: u32 = tiles::BORDER;

/// The largest side of a page in texels, whatever the device allows.
const MAX_PAGE_SIDE: u32 = 4096;

/// How many draws a tile goes unread before its page gives it up unasked,
/// where that makes the page smaller (ADR-0511 §5): a minute of an animation
/// at 60 Hz.
const UNREAD_DRAWS: u64 = 3600;

/// The glyphs without ink the tables keep; past it they are all asked for
/// again. They lie on no tile, so no tile takes them along.
const MAX_BLANKS: usize = 4096;

/// Font blob ids are local to the image that shapes a scene.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum FontSource {
    Ordinary,
    Plugin,
}

impl FontSource {
    pub(crate) const COUNT: usize = 2;

    pub(crate) fn rasterizer(self) -> FontRasterizer {
        match self {
            Self::Ordinary => FontRasterizer::new(),
            Self::Plugin => FontRasterizer::with_owned_fonts(),
        }
    }
}

/// How the fragment shader interprets a [`GlyphSlot`]'s texels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GlyphSlotKind {
    /// 1-byte coverage mask on the mask page (`R8Unorm`).
    Mask,
    /// 4-byte straight-alpha RGBA bitmap on the colour page (`Rgba8Unorm`).
    Color,
    /// 4-byte 3-channel MSDF distance field on the colour page (`Rgba8Unorm`), as fine as its
    /// glyph takes (ADR-0620).
    Msdf(FieldFineness),
    /// 4-byte coverage of a pixel's three stripes on the colour page (`Rgba8Unorm`), the
    /// mask's in green (ADR-0528 §1).
    Stripes,
}

impl GlyphSlotKind {
    #[inline]
    const fn from_content(content: GlyphContent) -> Self {
        match content {
            GlyphContent::Mask => Self::Mask,
            GlyphContent::Color => Self::Color,
            GlyphContent::Msdf(fineness) => Self::Msdf(fineness),
            GlyphContent::Subpixel => Self::Stripes,
        }
    }

    /// Whether this is a distance field of more texels than the canonical size has.
    #[inline]
    const fn is_finer(self) -> bool {
        matches!(
            self,
            Self::Msdf(FieldFineness::Twice | FieldFineness::FourTimes)
        )
    }

    #[inline]
    const fn page(self) -> PageKind {
        match self {
            Self::Mask => PageKind::Mask,
            Self::Color | Self::Msdf(_) | Self::Stripes => PageKind::Color,
        }
    }
}

/// Where a glyph's bitmap sits in the atlas, and how it hangs off its origin.
#[derive(Debug, Clone, Copy)]
pub(crate) struct GlyphSlot {
    /// Texel origin of the bitmap, inside its border of [`GLYPH_BORDER`].
    pub texel: [u32; 2],
    /// Bitmap size in texels; `[0, 0]` for a glyph that draws nothing.
    pub size: [u32; 2],
    /// Horizontal bearing: bitmap left edge relative to the origin column.
    pub left: i32,
    /// Vertical bearing: bitmap top edge above the baseline row.
    pub top: i32,
    /// Format and shader sampling mode of this slot.
    pub kind: GlyphSlotKind,
}

impl GlyphSlot {
    /// Whether the glyph has any texels to draw.
    pub(crate) fn is_empty(&self) -> bool {
        self.size[0] == 0 || self.size[1] == 0
    }
}

/// How fine the distance fields of an atlas are: finer ones take the room of
/// other letters, and go once one finds none (ADR-0620 §3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fields {
    /// Each is as fine as its letter takes, and none is finer than the
    /// canonical size yet.
    Free,
    /// As [`Self::Free`], with finer ones among them.
    Finer,
    /// One found no room: later ones are canonical, beside finer ones.
    Crowded,
    /// A letter was left out beside finer ones, which go as the frame ends.
    Starved,
    /// All are canonical until [`GlyphAtlas::reset`].
    Canonical,
}

impl Fields {
    const fn are_canonical(self) -> bool {
        matches!(self, Self::Crowded | Self::Starved | Self::Canonical)
    }
}

/// One of the atlas's two pages, by its place in [`GlyphAtlas::pages`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PageKind {
    Mask,
    Color,
}

impl PageKind {
    const ALL: [Self; 2] = [Self::Mask, Self::Color];
}

/// A glyph the atlas holds.
struct Glyph {
    /// Its place on the page of its kind; `None` for one without ink.
    place: Option<Place>,
    /// Its texel holds from the glyph's first read in a frame until the frame
    /// ends: the tile may move before the next one.
    slot: GlyphSlot,
    /// The last span of [`Reads`] that read it, 0 before the first.
    read_in: u64,
}

/// One image's fonts: what draws their glyphs, and the glyphs drawn.
struct Source<R: GlyphRasterizer> {
    name: FontSource,
    rasterizer: R,
    glyphs: FxHashMap<R::Key, Glyph>,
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
    /// The font sources met so far, the one in use at `source`.
    sources: SmallVec<[Source<R>; 1]>,
    source: usize,
    /// The records of the two pages, by [`PageKind`].
    pages: [Page<(FontSource, R::Key)>; 2],
    /// Their textures.
    textures: [PageTexture; 2],
    /// Bound where a page has no texture: one clear texel, which no instance
    /// names.
    clear: wgpu::TextureView,
    layout: wgpu::BindGroupLayout,
    /// What the glyph pipelines read the pages through, made again when a
    /// page's texture is.
    bindings: GlyphBindings,
    /// Skia's correcting table the glyph shaders read coverage through
    /// (ADR-0471 §1), built once with the atlas: it depends on nothing the
    /// atlas holds.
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
    /// The page textures dropped since the last report, which work already
    /// submitted may still sample.
    dropped: DroppedBytes,
    /// Whether a glyph dropped in this frame was reported.
    reported_drop: bool,
    /// Whether the last frame dropped a glyph that has room now
    /// ([`Self::owes_repaint`]).
    owes_repaint: bool,
    /// The generations of the tiles. Never reset, so a tile opened after a
    /// reset never answers the generation of one before it.
    generations: GenerationMint,
    /// The frame and the draw that read now, and what their reads mark.
    reads: Reads,
    /// The glyphs of tiles that just went, empty between calls; kept for its
    /// room.
    gone: Gone<(FontSource, R::Key)>,
    /// The glyphs the open frame found no room for, which it does not
    /// rasterize again however often it draws them.
    left_out: FxHashSet<(FontSource, R::Key)>,
    /// How fine a distance field may be (ADR-0620 §3).
    fields: Fields,
    /// The glyphs without ink in the sources' tables.
    blanks: usize,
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
/// [`GlyphAtlas::slot`] that missed and rasterized, every glyph that went
/// with its tile, how often each page's texture was made larger, the bytes
/// written to them, and the frames it closed.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct GlyphChurn {
    pub(crate) misses: u64,
    pub(crate) evictions: u64,
    pub(crate) mask_grows: u64,
    pub(crate) color_grows: u64,
    pub(crate) written_bytes: u64,
    pub(crate) frames: u64,
}

impl<R: GlyphRasterizer> GlyphAtlas<R> {
    /// An atlas without a tile, whose glyphs `rasterizer` draws for
    /// [`FontSource::Ordinary`].
    pub(crate) fn new(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        layout: &wgpu::BindGroupLayout,
        rasterizer: R,
    ) -> Self {
        let limit = device.limits().max_texture_dimension_2d.min(MAX_PAGE_SIDE);
        let textures = [
            PageTexture::new(wgpu::TextureFormat::R8Unorm, "Glyph Atlas (mask)"),
            PageTexture::new(wgpu::TextureFormat::Rgba8Unorm, "Glyph Atlas (color)"),
        ];
        let coverage_table = CoverageTable::skia_default().create_texture(&device, &queue);
        let clear = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("Glyph Atlas (none)"),
                size: wgpu::Extent3d::default(),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Glyph Atlas Sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let bindings = GlyphBindings::new(
            &device,
            layout,
            [clear.clone(), clear.clone()],
            sampler,
            coverage_table.create_view(&wgpu::TextureViewDescriptor::default()),
        );
        Self {
            sources: smallvec::smallvec![Source {
                name: FontSource::Ordinary,
                rasterizer,
                glyphs: FxHashMap::default(),
            }],
            source: 0,
            pages: [Page::new(limit, 1), Page::new(limit, 4)],
            textures,
            clear,
            layout: layout.clone(),
            bindings,
            coverage_table,
            device,
            queue,
            color_glyphs_unplaced: 0,
            texture_creations: 0,
            bind_group_creations: 0,
            dropped: DroppedBytes::default(),
            reported_drop: false,
            owes_repaint: false,
            generations: GenerationMint::default(),
            reads: Reads::new(),
            gone: Vec::new(),
            left_out: FxHashSet::default(),
            fields: Fields::Free,
            blanks: 0,
            #[cfg(test)]
            held_full: false,
            #[cfg(test)]
            churn: GlyphChurn::default(),
            _one_mutator: std::marker::PhantomData,
        }
    }

    /// Asks the glyphs of `source` for from now on, drawn by the rasterizer
    /// it has, or by the one `make` answers the first time and after
    /// `forget`, which drops what the source had: a face registered anew may
    /// take a blob id an earlier one had. Its texels stay on their tiles,
    /// unread, until those go. The other sources keep their glyphs.
    pub(crate) fn select_source(
        &mut self,
        source: FontSource,
        forget: bool,
        make: impl FnOnce() -> R,
    ) {
        if let Some(at) = self.sources.iter().position(|held| held.name == source) {
            self.source = at;
            if forget {
                let held = &mut self.sources[at];
                held.rasterizer = make();
                self.blanks -= held
                    .glyphs
                    .values()
                    .filter(|glyph| glyph.place.is_none())
                    .count();
                held.glyphs.clear();
                self.left_out.clear();
            }
        } else {
            self.source = self.sources.len();
            self.sources.push(Source {
                name: source,
                rasterizer: make(),
                glyphs: FxHashMap::default(),
            });
        }
    }

    /// The source whose glyphs are asked for now.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn source(&self) -> FontSource {
        self.sources[self.source].name
    }

    /// The rasterizer of the source in use, so a recorder can hand it the
    /// faces a run names before asking for the run's glyphs.
    pub(crate) fn rasterizer_mut(&mut self) -> &mut R {
        &mut self.sources[self.source].rasterizer
    }

    /// The rasterizers of every source met.
    pub(crate) fn rasterizers_mut(&mut self) -> impl Iterator<Item = &mut R> {
        self.sources.iter_mut().map(|source| &mut source.rasterizer)
    }

    /// What the glyph pipelines sample the two pages and the coverage table
    /// through.
    ///
    /// Valid until the next [`Self::send`], which makes it again when a page's
    /// texture changed: a render pass takes it after the frame's recording was
    /// sent, which is the replay's order (record everything, then flush).
    pub(crate) fn bindings(&self) -> &GlyphBindings {
        &self.bindings
    }

    /// Binds the textures the pages have now.
    fn bind(&mut self) {
        let pages = self
            .textures
            .each_ref()
            .map(|page| page.view().unwrap_or(&self.clear).clone());
        self.bindings = self.bindings.over(&self.device, &self.layout, pages);
    }

    /// Where `key`'s bitmap sits, rasterising it on first use.
    ///
    /// `None` when the glyph cannot be placed: the rasterizer cannot draw the
    /// key, or the page is at the device limit and this frame read every tile
    /// that could make room (reported once per frame). The glyph is skipped:
    /// one the rasterizer cannot draw is asked of it again at its next use,
    /// one left out for want of room once the frame ends or a scope is
    /// rewound.
    #[inline]
    pub(crate) fn slot(&mut self, key: R::Key) -> Option<GlyphSlot> {
        let Some(glyph) = self.sources[self.source].glyphs.get_mut(&key) else {
            return self.miss(key);
        };
        if !self.reads.has(glyph) {
            self.reads.note(glyph, &mut self.pages);
        }
        Some(glyph.slot)
    }

    /// Cold miss path: rasterizes the glyph, places it and reads it.
    #[cold]
    #[inline(never)]
    fn miss(&mut self, key: R::Key) -> Option<GlyphSlot> {
        let source = self.sources[self.source].name;
        if self.left_out.contains(&(source, key)) {
            self.reads.spoil_log();
            return None;
        }
        #[cfg(test)]
        {
            self.churn.misses += 1;
        }
        let mut image = self.drawn(key)?;
        let mut room = self.room_for(&image, key);
        if room.is_none() && GlyphSlotKind::from_content(image.content()).is_finer() {
            // The letter is worth more than its outline to half a pixel.
            if self.fields == Fields::Finer {
                self.fields = Fields::Crowded;
            }
            image = self.rasterizer_mut().rasterize_compact(key)?;
            room = self.room_for(&image, key);
        }
        let slot = GlyphSlot {
            texel: [0, 0],
            size: [image.width(), image.height()],
            left: image.left(),
            top: image.top(),
            kind: GlyphSlotKind::from_content(image.content()),
        };
        let place = if slot.is_empty() {
            self.count_blank();
            None
        } else {
            let Some(place) = room else {
                self.leave_out(slot.kind.page(), key, slot.size);
                return None;
            };
            self.pages[slot.kind.page() as usize].write(place, slot.size, image.data());
            if slot.kind.is_finer() && self.fields == Fields::Free {
                self.fields = Fields::Finer;
            }
            Some(place)
        };
        let glyph = self.sources[self.source]
            .glyphs
            .entry(key)
            .insert_entry(Glyph {
                place,
                slot,
                read_in: 0,
            })
            .into_mut();
        self.reads.note(glyph, &mut self.pages);
        Some(glyph.slot)
    }

    /// Notes one more glyph without ink, letting the held ones go once there
    /// are too many.
    fn count_blank(&mut self) {
        if self.blanks >= MAX_BLANKS {
            for source in &mut self.sources {
                source.glyphs.retain(|_, glyph| glyph.place.is_some());
            }
            self.blanks = 0;
        }
        self.blanks += 1;
    }

    /// The bitmap of `key`, the smallest there is where fields are canonical.
    fn drawn(&mut self, key: R::Key) -> Option<GlyphImage> {
        let are_canonical = self.fields.are_canonical();
        let rasterizer = self.rasterizer_mut();
        if are_canonical {
            rasterizer.rasterize_compact(key)
        } else {
            rasterizer.rasterize(key)
        }
    }

    /// Finds room for `image` on its page; one without ink needs none.
    fn room_for(&mut self, image: &GlyphImage, key: R::Key) -> Option<Place> {
        let size = [image.width(), image.height()];
        let kind = GlyphSlotKind::from_content(image.content()).page();
        let page = &mut self.pages[kind as usize];
        let largest = page.largest_glyph();
        if size.contains(&0) || size.iter().any(|&side| side > largest) {
            return None;
        }
        #[cfg(test)]
        if self.held_full {
            return None;
        }
        let glyph = (self.sources[self.source].name, key);
        let now = self.reads.now();
        let place = page.place(glyph, size, now, &self.generations, &mut self.gone);
        self.forget_gone(kind);
        place
    }

    /// Draws the frame without the glyph of `key`, whose bitmap of `size`
    /// texels found no room.
    fn leave_out(&mut self, kind: PageKind, key: R::Key, size: [u32; 2]) {
        let is_reported = std::mem::replace(&mut self.reported_drop, true);
        let largest = self.pages[kind as usize].largest_glyph();
        if size.iter().any(|&side| side > largest) {
            if !is_reported {
                tracing::warn!(
                    width = size[0],
                    height = size[1],
                    limit = largest,
                    "glyph bitmap exceeds the device's texture limit; it is not placed"
                );
            }
            return;
        }
        if !is_reported {
            tracing::warn!(
                page = ?kind,
                "glyph atlas page is full at the device's texture limit; glyphs are being dropped this frame"
            );
        }
        if kind == PageKind::Color && matches!(self.fields, Fields::Finer | Fields::Crowded) {
            self.fields = Fields::Starved;
        }
        // Room could free up once tiles go unread: what was drawn without
        // this glyph is not to be kept.
        self.reads.spoil_log();
        self.left_out.insert((self.sources[self.source].name, key));
    }

    /// Takes the glyphs of the tiles that went from the page of `kind` out of
    /// the tables. A key placed again since its source was reset names
    /// another tile, or one of the other page, and stays.
    fn forget_gone(&mut self, kind: PageKind) {
        #[cfg(test)]
        {
            self.churn.evictions += self.gone.len() as u64;
        }
        for (tile, (source, key)) in self.gone.drain(..) {
            let Some(source) = self.sources.iter_mut().find(|held| held.name == source) else {
                continue;
            };
            if let std::collections::hash_map::Entry::Occupied(glyph) = source.glyphs.entry(key)
                && glyph.get().slot.kind.page() == kind
                && glyph.get().place.is_some_and(|place| place.tile == tile)
            {
                glyph.remove();
            }
        }
    }

    /// Whether a page's texture has another size than its records, which the
    /// next [`Self::send`] mends.
    pub(crate) fn is_resized(&self) -> bool {
        self.pages
            .iter()
            .zip(&self.textures)
            .any(|(page, texture)| texture.outdated(page))
    }

    /// Brings the pages' textures to the glyphs placed so far: a page of
    /// another size gets a new texture with its tiles copied over, and then
    /// the texels new since the last call are written.
    ///
    /// The copies go through `submit` as a submission of their own, before
    /// the writes: wgpu runs a write ahead of the command buffers it is
    /// submitted with, and the frame being drawn may never be submitted
    /// (ADR-0511 §3).
    ///
    /// # Errors
    /// `submit`'s, which leaves the atlas empty: its textures lack what was
    /// to be copied, so nothing recorded against it can be drawn.
    pub(crate) fn send(
        &mut self,
        submit: impl FnOnce(FrameEncoder) -> crate::error::Result<()>,
    ) -> crate::error::Result<()> {
        let mut copies = None;
        let mut changed = false;
        for kind in PageKind::ALL {
            let (page, texture) = (
                &mut self.pages[kind as usize],
                &mut self.textures[kind as usize],
            );
            if texture.outdated(page) {
                changed = true;
                let released = texture.resize(&self.device, page, &mut copies);
                self.dropped.add(MemoryClass::Cache, released);
                if texture.view().is_some() {
                    self.texture_creations = self.texture_creations.saturating_add(1);
                    #[cfg(test)]
                    if released < page.bytes_of(page.grid()) {
                        match kind {
                            PageKind::Mask => self.churn.mask_grows += 1,
                            PageKind::Color => self.churn.color_grows += 1,
                        }
                    }
                }
            }
        }
        if changed {
            self.bind();
            self.bind_group_creations = self.bind_group_creations.saturating_add(1);
        }
        if let Some(copies) = copies
            && let Err(refused) = submit(copies)
        {
            self.reset();
            return Err(refused);
        }
        for (page, texture) in self.pages.iter_mut().zip(&mut self.textures) {
            #[cfg_attr(
                not(test),
                expect(unused_variables, reason = "only a test counts the bytes")
            )]
            let written = texture.write(&self.queue, page);
            #[cfg(test)]
            {
                self.churn.written_bytes += written;
            }
        }
        Ok(())
    }

    /// The misses, evictions, grows and closed frames since the atlas was
    /// made.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn churn(&self) -> GlyphChurn {
        GlyphChurn {
            frames: self.reads.now().frame - 1,
            ..self.churn
        }
    }

    /// Answers every later placement as a full page at the device limit does,
    /// until `full` is `false` again.
    #[cfg(test)]
    pub(crate) fn hold_full(&mut self, full: bool) {
        self.held_full = full;
    }

    /// Once per frame of any slot, as the frame ends, after its submit when it
    /// has one: the tiles it read may go, and a page at its limit keeps room
    /// for the next frame (ADR-0511 §2).
    pub(crate) fn end_frame(&mut self) {
        self.owes_repaint = false;
        for kind in PageKind::ALL {
            self.owes_repaint |=
                self.pages[kind as usize].end_frame(self.reads.now().draw, &mut self.gone);
            self.forget_gone(kind);
        }
        self.left_out.clear();
        self.reads.end_frame();
        self.reported_drop = false;
        if self.fields == Fields::Starved {
            // The letters left out have room where every field is canonical,
            // and a recording that names a finer one is made again.
            self.reset();
            self.fields = Fields::Canonical;
            self.owes_repaint = true;
        }
    }

    /// Whether the frame closed last dropped a glyph there is room for now:
    /// the window it drew owes a repaint (ADR-0511 §2).
    pub(crate) fn owes_repaint(&self) -> bool {
        self.owes_repaint
    }

    /// Gives back every glyph, both pages' textures and their CPU texels:
    /// each glyph is rasterized and placed anew when a run next asks for it.
    /// The rasterizers, with the faces registered on them, stay.
    ///
    /// Call between frames, after the last submit: no recorded run still names
    /// a tile, and dropping a texture only schedules the GPU free once the
    /// submissions that read it finish.
    pub(crate) fn reset(&mut self) {
        for (page, texture) in self.pages.iter_mut().zip(&mut self.textures) {
            page.clear(&mut self.gone);
            // A page without a cell has no texture and nothing to copy.
            let released = texture.resize(&self.device, page, &mut None);
            self.dropped.add(MemoryClass::Cache, released);
        }
        #[cfg(test)]
        {
            self.churn.evictions += self.gone.len() as u64;
        }
        self.gone.clear();
        self.gone.shrink_to_fit();
        for source in &mut self.sources {
            source.glyphs.clear();
            source.glyphs.shrink_to_fit();
        }
        self.blanks = 0;
        self.fields = Fields::Free;
        // What was drawn since the log opened names texels of the pages that
        // went.
        self.reads.spoil_log();
        self.bind();
        self.reported_drop = false;
        self.commit_scope();
    }

    /// Starts noting the tiles the open [`crate::painter::ChunkScope`] is the
    /// first of the frame to read.
    pub(crate) fn begin_scope(&mut self) {
        self.reads.begin_scope();
    }

    /// Keeps the marks of the completed [`crate::painter::ChunkScope`].
    pub(crate) fn commit_scope(&mut self) {
        self.reads.commit_scope();
    }

    /// Takes back the marks only the rewound [`crate::painter::ChunkScope`]
    /// made: an atlas at the device limit can use the room of those tiles
    /// within the same frame.
    pub(crate) fn release_scope(&mut self) {
        self.reads.release_scope(&mut self.pages);
        // What was left out for want of those tiles may find room now.
        self.left_out.clear();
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

    /// Page textures created since the last read.
    pub(crate) fn take_texture_creations(&mut self) -> u64 {
        std::mem::take(&mut self.texture_creations)
    }

    /// Bind groups made for new page textures since the last read.
    pub(crate) fn take_bind_group_creations(&mut self) -> u64 {
        std::mem::take(&mut self.bind_group_creations)
    }

    /// Replaces the coverage table the glyph shaders read, so a test draws
    /// text as it was drawn before the correction ([`CoverageTable::linear`]).
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn set_coverage_table(&self, table: &CoverageTable) {
        table.write(&self.queue, &self.coverage_table);
    }

    /// Starts a log of the tiles [`Self::slot`] reads, dropping any earlier
    /// one.
    pub(crate) fn log_slots(&mut self) {
        self.reads.begin_log();
    }

    /// The tiles read since [`Self::log_slots`], ending the log; `None` when a
    /// glyph asked for in that time missed because its page was full, so what
    /// was drawn without it is not to be kept.
    pub(crate) fn take_slot_log(&mut self) -> Option<GlyphPlacements> {
        self.reads.take_log()
    }

    /// Marks every tile of `placements` read this frame, as drawing its glyphs
    /// does. `false` when one of them went or moved since, so nothing recorded
    /// against it can be drawn (ADR-0511 §4).
    pub(crate) fn retain(&mut self, placements: &GlyphPlacements) -> bool {
        self.reads.retain(placements, &mut self.pages)
    }

    /// Maximum page occupancy across mask and colour pages, in permille (`0..=1000`).
    #[must_use]
    pub(crate) fn occupancy_permille(&self) -> u16 {
        let [mask, color] = &self.pages;
        mask.occupancy_permille().max(color.occupancy_permille())
    }

    /// The bytes of both pages at the size they have now.
    pub(crate) fn page_bytes(&self) -> u64 {
        self.pages
            .iter()
            .map(|page| page.bytes_of(page.grid()))
            .sum()
    }

    /// Destroys the pages' textures, so what reads them next faults.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn destroy_textures(&self) {
        for texture in self.textures.iter().filter_map(PageTexture::texture) {
            texture.destroy();
        }
    }

    /// The glyphs of the source in use that have a place, in no order.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn placed_keys(&self) -> Vec<R::Key> {
        self.sources[self.source]
            .glyphs
            .iter()
            .filter(|(_, glyph)| glyph.place.is_some())
            .map(|(key, _)| *key)
            .collect()
    }

    /// The generation of the tile `key` lies on.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn generation_of(&self, key: R::Key) -> Option<Generation> {
        let glyph = self.sources[self.source].glyphs.get(&key)?;
        self.pages[glyph.slot.kind.page() as usize].generation(glyph.place?.tile)
    }

    /// Whether the current frame read the tile `key` lies on, which holds it
    /// where it is.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn is_pinned_this_frame(&self, key: R::Key) -> bool {
        self.sources[self.source]
            .glyphs
            .get(&key)
            .and_then(|glyph| {
                let tile = glyph.place?.tile;
                Some(
                    self.pages[glyph.slot.kind.page() as usize]
                        .was_read(tile, self.reads.now().frame),
                )
            })
            .unwrap_or(false)
    }

    /// How many glyphs the atlas holds of the source in use, those without
    /// ink included.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn len(&self) -> usize {
        self.sources[self.source].glyphs.len()
    }

    /// Closes the frame and moves to the next draw, as a painter frame that
    /// advances the ledger's tick does.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn next_draw(&mut self) {
        self.end_frame();
        let next = self.reads.now().draw.next();
        MemoryHolder::begin_draw(self, next);
    }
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

impl<R: GlyphRasterizer> MemoryHolder for GlyphAtlas<R> {
    /// The pages at the size of their records: a shrink the order decides is
    /// done before the painter's call that ran the order returns.
    fn report(&mut self, report: &mut HolderReport<'_>) {
        let kind = MemoryHolderKind::Glyphs;
        report.held(kind, MemoryClass::Cache, self.page_bytes());
        report.dropped(kind, &mut self.dropped);
    }

    fn begin_draw(&mut self, now: DrawTick) {
        self.reads.begin_draw(now);
    }

    /// The age of what would have to go for a page to get smaller.
    fn oldest(&self, class: MemoryClass, now: DrawTick) -> Option<DrawTick> {
        if class != MemoryClass::Cache {
            return None;
        }
        self.pages
            .iter()
            .filter_map(|page| page.release_age(self.reads.now().frame))
            .min()
            .filter(|age| *age < now)
    }

    fn evict_oldest(&mut self, class: MemoryClass, before: DrawTick, need: u64) -> EvictionResult {
        let mut eviction_result = EvictionResult::default();
        if class != MemoryClass::Cache {
            return eviction_result;
        }
        for kind in PageKind::ALL {
            if eviction_result.bytes >= need {
                break;
            }
            eviction_result.bytes += self.pages[kind as usize].shrink(
                before,
                need - eviction_result.bytes,
                self.reads.now().frame,
                &self.generations,
                &mut self.gone,
            );
            self.forget_gone(kind);
        }
        eviction_result
    }

    /// Two windows that draw in turn over the budget would otherwise throw
    /// out each other's text on every draw.
    fn spares(&self, class: MemoryClass) -> u64 {
        if class == MemoryClass::Cache {
            IDLE_EVICTION_DRAWS
        } else {
            0
        }
    }

    fn max_age(&self, class: MemoryClass) -> Option<u64> {
        (class == MemoryClass::Cache).then_some(UNREAD_DRAWS)
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests;

// The atlas moves to the raster thread and is used there alone (ADR-0091 §4).
static_assertions::assert_impl_all!(TextAtlas: Send);
static_assertions::assert_not_impl_any!(TextAtlas: Sync);
