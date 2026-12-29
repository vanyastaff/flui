//! The letters of ordinary text: quads that lie on whole device pixels, one atlas texel to a
//! pixel.
//!
//! A frame is mostly these, and each is copied from a kept recording into its segment and from
//! there into a buffer, so a [`GlyphInstance`] holds only what one letter differs from the next
//! by. A glyph that is mapped, read off a distance field or drawn in a gradient carries that in
//! a [`PlacedGlyphInstance`], in a list of its own. [`GlyphQuad`] is what the two answer alike.

use bytemuck::{Pod, Zeroable};

use super::batches::field_quad_bounds;
use super::ink::transform_quad_aabb;
use super::instancing::{GlyphPage, GlyphPageKind, PlacedGlyphInstance};
use super::pixel_shift::Shift;

/// A quad on whole device pixels, its texels one to a pixel.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct GlyphInstance {
    /// The left top corner, in device pixels.
    pub(crate) at: [f32; 2],
    /// Width and height, in texels and so in pixels.
    pub(crate) size: [u16; 2],
    /// The left top texel in the page. In texels, which a grown atlas keeps, and not as a part
    /// of its size.
    pub(crate) texel: [u16; 2],
    /// Straight alpha. `65535` for one, so that every colour of eight bits is a whole number of
    /// these; half floats under [`WIDE_BIT`], in which a colour of a wide gamut (ADR-0470) keeps
    /// the channels it has outside `0.0..=1.0`.
    pub(super) color: [u16; 4],
    /// [`GlyphPage::bits`] and [`WIDE_BIT`] in the low byte, the slot in the segment's clip table above it.
    pub(super) page_and_clip: u32,
}

const _: () = assert!(size_of::<GlyphInstance>() == 28);

/// Where the slot stands in [`GlyphInstance::page_and_clip`].
const CLIP_SHIFT: u32 = 8;

/// Set in [`GlyphInstance::page_and_clip`] where the colour is four half floats. No
/// [`GlyphPage`] has it.
const WIDE_BIT: u32 = 128;

impl GlyphInstance {
    /// The texels from `texel` of `page`, `size` across, at the whole pixel `at`, in the straight-alpha
    /// `color`. `None` where a side or a texel passes 16 bits, which no atlas page does.
    #[inline]
    pub(crate) fn new(
        at: [f32; 2],
        size: [u32; 2],
        texel: [u32; 2],
        page: GlyphPage,
        color: [f32; 4],
    ) -> Option<Self> {
        debug_assert!(
            at.iter().all(|axis| axis.fract() == 0.0),
            "BUG: a letter at {at:?} stands between pixels"
        );
        let narrow = |[x, y]: [u32; 2]| Some([u16::try_from(x).ok()?, u16::try_from(y).ok()?]);
        let mut letter = Self {
            at,
            size: narrow(size)?,
            texel: narrow(texel)?,
            color: [0; 4],
            page_and_clip: u32::from(page.bits()),
        };
        letter.set_color(color);
        Some(letter)
    }

    fn set_color(&mut self, color: [f32; 4]) {
        let is_narrow = color.iter().all(|channel| (0.0..=1.0).contains(channel));
        self.page_and_clip &= !WIDE_BIT;
        self.color = if is_narrow {
            color.map(unorm16)
        } else {
            self.page_and_clip |= WIDE_BIT;
            color.map(|channel| half::f16::from_f32(channel).to_bits())
        };
    }

    /// The colour's channels as they are drawn.
    pub(crate) fn color(&self) -> [f32; 4] {
        if self.page_and_clip & WIDE_BIT == 0 {
            self.color.map(from_unorm16)
        } else {
            self.color.map(|bits| half::f16::from_bits(bits).to_f32())
        }
    }

    /// The slot in the segment's clip table; `0` for none.
    #[inline]
    pub(crate) const fn clip_id(&self) -> u32 {
        self.page_and_clip >> CLIP_SHIFT
    }

    /// The glyph cut by the slot `clip_id` of the segment's clip table, one of at most
    /// [`MAX_SEGMENT_CLIPS`](super::clip_table::MAX_SEGMENT_CLIPS).
    #[must_use]
    #[inline]
    pub(crate) const fn with_clip_id(mut self, clip_id: u32) -> Self {
        self.page_and_clip = self.page_and_clip & ((1 << CLIP_SHIFT) - 1) | clip_id << CLIP_SHIFT;
        self
    }

    /// The letter as the longer instance that draws the same.
    pub(crate) fn as_placed(&self) -> PlacedGlyphInstance {
        let [x, y] = self.at;
        let [width, height] = self.size.map(f32::from);
        let page = self.page().expect("a recorded letter names its page");
        PlacedGlyphInstance::with_rgba(
            [x, y, width, height],
            self.texel.map(u32::from),
            page,
            self.color(),
        )
        .with_clip_id(self.clip_id())
    }

    pub(crate) const fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
            2 => Float32x2,
            3 => Uint16x4,
            4 => Uint32x2,
            5 => Uint32,
        ];
        wgpu::VertexBufferLayout {
            array_stride: size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: ATTRIBUTES,
        }
    }
}

/// `channel` of `65535`, the nearest.
#[inline]
fn unorm16(channel: f32) -> u16 {
    (channel * f32::from(u16::MAX) + 0.5) as u16
}

#[inline]
fn from_unorm16(channel: u16) -> f32 {
    f32::from(channel) / f32::from(u16::MAX)
}

/// A [`GlyphInstance`] as the early-Z pass draws it, with its depth and packed scissor
/// (ADR-0427 §3).
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub(crate) struct CompactGlyphInstance {
    pub(crate) glyph: GlyphInstance,
    pub(crate) depth_z: f32,
    /// [`pack_texel_scissor`](super::instancing::pack_texel_scissor) of the glyph's scissor.
    pub(crate) scissor: [u32; 2],
}

const _: () = assert!(size_of::<CompactGlyphInstance>() == 40);

impl CompactGlyphInstance {
    pub(crate) const fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: &[wgpu::VertexAttribute] = &wgpu::vertex_attr_array![
            2 => Float32x2,
            3 => Uint16x4,
            4 => Uint32x2,
            5 => Uint32,
            6 => Float32,
            7 => Uint32x2,
        ];
        wgpu::VertexBufferLayout {
            array_stride: size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: ATTRIBUTES,
        }
    }
}

/// A quad and the map that places it: `origin + linear × (rect.xy + corner × rect.zw)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct MappedQuad {
    /// `[x, y, width, height]`.
    pub(crate) rect: [f32; 4],
    /// Column-major.
    pub(crate) linear: [f32; 4],
    pub(crate) origin: [f32; 2],
}

/// The linear part of a quad in device pixels.
pub(crate) const UPRIGHT: [f32; 4] = [1.0, 0.0, 0.0, 1.0];

/// What the glyphs of either list answer.
pub(crate) trait GlyphQuad: Shift {
    /// Where the glyph lies.
    fn quad(&self) -> MappedQuad;

    /// The page it reads; `None` for one no constructor wrote.
    fn page(&self) -> Option<GlyphPage>;

    /// Reads `page` from now on, one that lies where the glyph's did.
    fn set_page(&mut self, page: GlyphPage);

    /// Puts the straight-alpha colour through `change`.
    fn recolor(&mut self, change: impl FnOnce([f32; 4]) -> [f32; 4]);

    /// The whole pixels `(x, y, width, height)` the quad reaches; `None` where it is not finite.
    fn device_box(&self) -> Option<(i64, i64, i64, i64)> {
        let MappedQuad {
            rect,
            linear,
            origin,
        } = self.quad();
        field_quad_bounds(linear, origin, rect)
    }

    /// `[left, top, right, bottom]` of the quad on the device; `None` where it is not finite.
    fn drawn_box(&self) -> Option<[f32; 4]> {
        let MappedQuad {
            rect,
            linear,
            origin,
        } = self.quad();
        transform_quad_aabb(rect, linear, origin)
    }

    /// Whether the glyph is coverage drawn in the instance's one colour: neither the texels of a
    /// colour image nor a gradient.
    fn is_in_its_own_colour(&self) -> bool {
        self.page()
            .is_some_and(|page| !page.is_gradient() && page.kind() != GlyphPageKind::Color)
    }

    /// The glyph drawn as a silhouette ([`GlyphPage::silhouette`]).
    #[must_use]
    fn silhouette(mut self) -> Self {
        if let Some(page) = self.page() {
            self.set_page(page.silhouette());
        }
        self
    }
}

impl GlyphQuad for GlyphInstance {
    fn quad(&self) -> MappedQuad {
        let [x, y] = self.at;
        let [width, height] = self.size.map(f32::from);
        MappedQuad {
            rect: [x, y, width, height],
            linear: UPRIGHT,
            origin: [0.0; 2],
        }
    }

    fn page(&self) -> Option<GlyphPage> {
        GlyphPage::from_bits((self.page_and_clip & (WIDE_BIT - 1)) as u8)
    }

    fn set_page(&mut self, page: GlyphPage) {
        self.page_and_clip = self.page_and_clip & !(WIDE_BIT - 1) | u32::from(page.bits());
    }

    fn recolor(&mut self, change: impl FnOnce([f32; 4]) -> [f32; 4]) {
        self.set_color(change(self.color()));
    }

    fn device_box(&self) -> Option<(i64, i64, i64, i64)> {
        let [x, y] = self.at;
        let [width, height] = self.size.map(i64::from);
        // Whole pixels, as `new` takes them and a shift keeps them.
        (x.is_finite() && y.is_finite()).then_some((x as i64, y as i64, width, height))
    }

    fn drawn_box(&self) -> Option<[f32; 4]> {
        let [x, y] = self.at;
        let [width, height] = self.size.map(f32::from);
        (x.is_finite() && y.is_finite()).then_some([x, y, x + width, y + height])
    }
}

impl GlyphQuad for PlacedGlyphInstance {
    fn quad(&self) -> MappedQuad {
        let [x, y, _] = self.origin;
        MappedQuad {
            rect: self.dst_rect,
            linear: self.transform,
            origin: [x, y],
        }
    }

    fn page(&self) -> Option<GlyphPage> {
        GlyphPage::from_lane(self.atlas[2])
    }

    fn set_page(&mut self, page: GlyphPage) {
        self.atlas[2] = page.lane();
    }

    fn recolor(&mut self, change: impl FnOnce([f32; 4]) -> [f32; 4]) {
        self.color = change(self.color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn letter(color: [f32; 4]) -> GlyphInstance {
        let page = GlyphPage::new(GlyphPageKind::Mask);
        GlyphInstance::new([3.0, -7.0], [9, 14], [120, 4000], page, color).expect("it fits")
    }

    #[test]
    fn every_colour_of_eight_bits_is_kept() {
        for channel in 0..=u8::MAX {
            let drawn = f32::from(channel) / 255.0;
            let [.., alpha] = letter([0.0, 0.0, 0.0, drawn]).color;
            assert_eq!(alpha, u16::from(channel) * 257, "{channel}");
        }
    }

    #[test]
    fn a_page_and_a_slot_share_a_word() {
        let last = super::super::clip_table::MAX_SEGMENT_CLIPS as u32 - 1;
        let mut glyph = letter([1.0; 4]).with_clip_id(last);
        let shadow = GlyphPage::new(GlyphPageKind::Color).silhouette();
        glyph.set_page(shadow);
        assert_eq!((glyph.clip_id(), glyph.page()), (last, Some(shadow)));
        let moved = glyph.with_clip_id(3);
        assert_eq!((moved.clip_id(), moved.page()), (3, Some(shadow)));
    }

    /// The quick box is the one the map of any quad gives.
    #[test]
    fn a_letter_reaches_the_pixels_it_lies_on() {
        let glyph = letter([1.0; 4]);
        let MappedQuad {
            rect,
            linear,
            origin,
        } = glyph.quad();
        assert_eq!(glyph.device_box(), Some((3, -7, 9, 14)));
        assert_eq!(glyph.device_box(), field_quad_bounds(linear, origin, rect));
    }

    #[test]
    fn what_passes_sixteen_bits_is_refused() {
        let page = GlyphPage::new(GlyphPageKind::Mask);
        for (size, texel) in [([65_536, 1], [0, 0]), ([1, 1], [0, 65_536])] {
            assert_eq!(
                GlyphInstance::new([0.0; 2], size, texel, page, [1.0; 4]),
                None
            );
        }
    }
}
