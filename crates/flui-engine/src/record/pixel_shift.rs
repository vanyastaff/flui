//! Moving recorded IR by whole device pixels (ADR-0304 §9).
//!
//! A chunk's IR depends on its transform's linear part and on the fraction
//! of its translation; the whole pixels of the translation, its
//! `PixelOrigin`, only move it. A kept recording replays at another origin
//! by adding the difference, a `PixelShift`, to every device position it
//! holds. Each `Shift` impl destructures its instance whole, so a field
//! added to one has to say here whether it is a device position. Positions in
//! a shape's local space, colours, texel coordinates and the SDF clip (the
//! entry's, which does not move with the chunk) stay as recorded.
//!
//! Two layouts place an instance: a baked one, whose bounds are device
//! pixels under an identity linear part and a zero translation, and an
//! affine one, whose translation carries the device placement. An instance
//! with an identity linear part and a zero translation is moved as a baked
//! one either way: both draw it at its bounds.
//!
//! The shift is a whole number below 2^24, so it is exact in `f32`, and
//! adding it to a whole or dyadic position of that range is exact. Any other
//! position rounds once, within one `f32` ulp of what recording at the new
//! origin computes.
//!
//! A glyph on the device grid is placed in whole pixels and a subpixel bin
//! from numbers that hold no whole pixel of the translation: the rest
//! frame's fraction (`PixelFrame::fraction`, which the recording key holds)
//! plus the scaled position of the paragraph, whose bin is taken along a line
//! (`ShapedRun::placed_glyphs`) and which is fitted across it. A
//! replay shares those bits with a recording at the new origin, so its glyphs
//! are the ones that recording places, at every magnitude the key admits, as
//! long as the translation the paragraph is drawn under is the chunk's own. A
//! translation pushed inside the chunk is composed with the chunk's in `f64`
//! at the device magnitude, so its fraction can round to other bits at
//! another whole pixel, and a glyph at a rounding boundary can then land a
//! bin or a row from where a fresh recording puts it.

use crate::pixel_space::RootRect;
use crate::record::effects::{
    LinearGradientInstance, RadialGradientInstance, ShadowInstance, SweepGradientInstance,
};
use crate::record::glyph_quad::GlyphInstance;
use crate::record::ink::PixelBox;
use crate::record::instancing::{
    ArcInstance, EllipticalRectInstance, PlacedGlyphInstance, RectInstance, TextureInstance,
};
use crate::record::vertex::Vertex;

/// The whole device pixels of a chunk's translation, `floor(t)` on each axis.
/// [`crate::record::cache::RasterKey::from_ctm`] admits translations below 2^23,
/// so each axis fits an `f32` exactly and two of them differ by less than
/// 2^24.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct PixelOrigin {
    x: i64,
    y: i64,
}

impl PixelOrigin {
    /// The origin of a translation already bounded below 2^23 pixels.
    pub(crate) fn from_bounded(tx: f64, ty: f64) -> Self {
        debug_assert!(tx.abs() < 8_388_608.0 && ty.abs() < 8_388_608.0);
        Self {
            x: split_translation(tx).0 as i64,
            y: split_translation(ty).0 as i64,
        }
    }

    /// The whole device pixels of the origin, `(x, y)`.
    #[cfg(test)]
    pub(crate) fn pixels(self) -> (i64, i64) {
        (self.x, self.y)
    }

    /// `pixels`, recorded with a chunk at `self`, once the chunk stands at `to`.
    pub(crate) fn carried(self, to: Self, pixels: RootRect) -> RootRect {
        RootRect {
            x: pixels.x.saturating_add(to.x - self.x),
            y: pixels.y.saturating_add(to.y - self.y),
            ..pixels
        }
    }

    /// The move from `self` to `to`; `None` when they are the same, so a
    /// replay in place copies its IR bit for bit (adding `0.0` would turn
    /// `-0.0` into `0.0`).
    pub(crate) fn shift_to(self, to: Self) -> Option<PixelShift> {
        // Each axis is below 2^23 in magnitude, so the difference is below
        // 2^24 and exact as `f32`.
        let (dx, dy) = (to.x - self.x, to.y - self.y);
        (dx != 0 || dy != 0).then_some(PixelShift {
            dx: dx as f32,
            dy: dy as f32,
        })
    }
}

/// A device translation `t` as its whole pixels and the rest, `floor(t)` and
/// a fraction in `[0, 1)`: the fraction the recording cache keys a chunk by
/// and the one text is placed from, so a recording and its replay at another
/// whole pixel compute the same bits.
pub(crate) fn split_translation(t: f64) -> (f64, f64) {
    let whole = t.floor();
    // `t - floor(t)` is exact but for a `t` in (-1/2, 0), where it rounds,
    // and to 1.0 when `-t` is at most 2^-54; clamped below 1, so that `t`
    // keys apart from a whole one. A whole `t` of either sign has the
    // fraction `+0.0`.
    (whole, (t - whole).min(1.0_f64.next_down()))
}

/// How far from the origin of the device a position rounds by a 32nd of a pixel at most as it moves, in pixels.
/// Farther ones round by whole pixels, and a shape that starts there may still end inside a target.
pub(crate) const NEAR: f32 = (1_u32 << 20) as f32;

/// A move by whole device pixels, right and down; never zero.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PixelShift {
    dx: f32,
    dy: f32,
}

impl PixelShift {
    /// The move by whole pixels `right` and `down`, each less than 2^24; `None` where there is none.
    pub(crate) fn by([right, down]: [i64; 2]) -> Option<Self> {
        PixelOrigin { x: 0, y: 0 }.shift_to(PixelOrigin { x: right, y: down })
    }

    /// `rect` moved; one past what an `i64` holds stops there.
    pub(crate) fn of_rect(self, rect: RootRect) -> RootRect {
        RootRect {
            x: rect.x.saturating_add(self.dx as i64),
            y: rect.y.saturating_add(self.dy as i64),
            ..rect
        }
    }

    /// The numbers it adds to a place across and down.
    pub(crate) const fn parts(self) -> [f32; 2] {
        [self.dx, self.dy]
    }

    fn apply(self, position: &mut [f32]) {
        position[0] += self.dx;
        position[1] += self.dy;
    }

    /// The longer of its two moves.
    pub(crate) fn longest(self) -> f32 {
        self.dx.abs().max(self.dy.abs())
    }
}

/// IR that holds device positions and moves with its chunk.
pub(crate) trait Shift: Copy {
    /// Calls `visit` with each device position `self` holds, its x and y at
    /// the front of the slice.
    fn positions(&mut self, visit: impl FnMut(&mut [f32]));

    /// `self` drawn `by` further right and down.
    #[must_use]
    fn shifted(mut self, by: PixelShift) -> Self {
        self.positions(|position| by.apply(position));
        self
    }
}

/// `item` moved by `shift`, or as it is when there is none.
pub(crate) fn moved<T: Shift>(item: T, shift: Option<PixelShift>) -> T {
    match shift {
        Some(by) => item.shifted(by),
        None => item,
    }
}

/// How far the farthest position of `items` lies from the origin of the
/// device along either axis, in pixels.
pub(crate) fn farthest<T: Shift>(items: impl IntoIterator<Item = T>) -> f32 {
    let mut far = 0.0_f32;
    for mut item in items {
        item.positions(|position| far = far.max(position[0].abs()).max(position[1].abs()));
    }
    far
}

/// The device rectangle `[x, y, w, h]` that a recording's glyphs on the
/// device grid cover, in whole pixels, which moves with them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GridExtent(pub(crate) [f32; 4]);

/// Where a draw lands, in device pixels.
impl Shift for [f32; 2] {
    fn positions(&mut self, mut visit: impl FnMut(&mut [f32])) {
        visit(self);
    }
}

impl Shift for GridExtent {
    fn positions(&mut self, mut visit: impl FnMut(&mut [f32])) {
        visit(&mut self.0);
    }
}

impl PixelBox {
    /// The box `by` further right and down. An edge at infinity, of an empty
    /// box or of one that holds everything, stays there.
    pub(crate) fn shifted(self, by: PixelShift) -> Self {
        let Self {
            left,
            top,
            right,
            bottom,
        } = self;
        Self {
            left: left + by.dx,
            top: top + by.dy,
            right: right + by.dx,
            bottom: bottom + by.dy,
        }
    }
}

impl Shift for crate::record::command_ir::ResidentMeshDraw {
    fn positions(&mut self, mut visit: impl FnMut(&mut [f32])) {
        let Self { affine, color: _ } = self;
        visit(&mut affine[4..]);
    }
}

#[cfg(test)]
const IDENTITY: [f32; 4] = [1.0, 0.0, 0.0, 1.0];

/// Whether `transform`, a linear part by column, is the identity. Asked of every box of a frame more
/// than once, where `==` of two arrays of floats is a call.
#[inline]
pub(crate) const fn is_identity([a, b, c, d]: [f32; 4]) -> bool {
    a == 1.0 && b == 0.0 && c == 0.0 && d == 1.0
}

/// The placement of an instance in one of the two layouts: `bounds` when
/// `transform` is the identity and `translate` is zero, `translate`
/// otherwise.
fn place(
    bounds: &mut [f32; 4],
    transform: [f32; 4],
    translate: &mut [f32],
    mut visit: impl FnMut(&mut [f32]),
) {
    if is_identity(transform) && translate[0] == 0.0 && translate[1] == 0.0 {
        visit(bounds);
    } else {
        visit(translate);
    }
}

impl Shift for RectInstance {
    fn positions(&mut self, visit: impl FnMut(&mut [f32])) {
        let Self {
            bounds,
            color: _,
            corner_radii: _,
            transform,
            transform_translate,
            clip_id: _,
            shape_flags: _,
            stroke_width: _,
        } = self;
        place(bounds, *transform, transform_translate, visit);
    }
}

impl Shift for EllipticalRectInstance {
    fn positions(&mut self, visit: impl FnMut(&mut [f32])) {
        let Self {
            bounds,
            color: _,
            radii_x: _,
            radii_y: _,
            transform,
            transform_translate,
            clip_id: _,
            shape_flags: _,
            inner_insets: _,
            hole: _,
            stroke_width: _,
        } = self;
        place(bounds, *transform, transform_translate, visit);
    }
}

impl Shift for ArcInstance {
    fn positions(&mut self, mut visit: impl FnMut(&mut [f32])) {
        // The centre is always placed by the translation.
        let Self {
            center_radius: _,
            angles: _,
            color: _,
            transform: _,
            transform_translate,
            clip_id: _,
            padding: _,
        } = self;
        visit(transform_translate);
    }
}

impl Shift for ShadowInstance {
    fn positions(&mut self, mut visit: impl FnMut(&mut [f32])) {
        // `bounds` and `outer_center` are device-pixel coordinates; `inv_linear`,
        // `local_size`, `inner_size`, and `shadow_offset` are translation-invariant.
        let Self {
            bounds,
            outer_center,
            local_size: _,
            inv_linear: _,
            outer_radii_x: _,
            outer_radii_y: _,
            inner_size: _,
            shadow_offset: _,
            blur_and_spread: _,
            flags_and_depth: _,
            shadow_color: _,
        } = self;
        visit(bounds);
        visit(outer_center);
    }
}

impl Shift for LinearGradientInstance {
    fn positions(&mut self, mut visit: impl FnMut(&mut [f32])) {
        let Self {
            bounds: _,
            linear_parameter: _,
            corner_radii: _,
            stop_count: _,
            stop_offset: _,
            clip_id: _,
            flags: _,
            transform: _,
            transform_translate,
            corner_radii_y: _,
        } = self;
        visit(transform_translate);
    }
}

impl Shift for RadialGradientInstance {
    fn positions(&mut self, mut visit: impl FnMut(&mut [f32])) {
        let Self {
            bounds: _,
            center: _,
            radius: _,
            padding: _,
            corner_radii: _,
            stop_count: _,
            stop_offset: _,
            clip_id: _,
            flags: _,
            transform: _,
            transform_translate,
            focal: _,
            corner_radii_y: _,
        } = self;
        visit(transform_translate);
    }
}

impl Shift for SweepGradientInstance {
    fn positions(&mut self, mut visit: impl FnMut(&mut [f32])) {
        let Self {
            bounds: _,
            center: _,
            angles: _,
            corner_radii: _,
            stop_count: _,
            stop_offset: _,
            clip_id: _,
            flags: _,
            transform: _,
            transform_translate,
            corner_radii_y: _,
        } = self;
        visit(transform_translate);
    }
}

impl Shift for GlyphInstance {
    fn positions(&mut self, mut visit: impl FnMut(&mut [f32])) {
        let Self {
            at,
            size: _,
            texel: _,
            color: _,
            page_and_clip: _,
        } = self;
        visit(at);
    }
}

impl Shift for PlacedGlyphInstance {
    fn positions(&mut self, visit: impl FnMut(&mut [f32])) {
        // A uniform CTM records the device rectangle with no origin; any
        // other records raster-space rectangles under a device origin.
        let Self {
            dst_rect,
            atlas: _,
            color: _,
            transform,
            origin,
            clip_id: _,
        } = self;
        place(dst_rect, *transform, origin, visit);
    }
}

impl Shift for TextureInstance {
    fn positions(&mut self, mut visit: impl FnMut(&mut [f32])) {
        let Self {
            origin_and_x,
            src_uv: _,
            tint: _,
            axis_y: _,
            clip_and_read: _,
            near: _,
            far: _,
        } = self;
        visit(origin_and_x);
    }
}

impl Shift for Vertex {
    fn positions(&mut self, mut visit: impl FnMut(&mut [f32])) {
        // Tessellated with the transform baked in; `tex_coord` is a texture
        // coordinate.
        let Self {
            position,
            color: _,
            tex_coord: _,
        } = self;
        visit(position);
    }
}

#[cfg(test)]
mod tests {
    use std::mem::offset_of;

    use super::{
        ArcInstance, EllipticalRectInstance, GlyphInstance, IDENTITY, LinearGradientInstance,
        PixelOrigin, PlacedGlyphInstance, RadialGradientInstance, RectInstance, ShadowInstance,
        Shift, SweepGradientInstance, TextureInstance, Vertex,
    };

    /// `T` with every word a distinct whole float.
    fn patterned<T: bytemuck::Pod>() -> T {
        let mut item = T::zeroed();
        let words: &mut [f32] = bytemuck::cast_slice_mut(bytemuck::bytes_of_mut(&mut item));
        for (index, word) in (0_u16..).zip(words.iter_mut()) {
            *word = 10.0 + f32::from(index);
        }
        item
    }

    /// The words `item` shifted by `(3, -2)` changes: each one's byte offset
    /// and how far it moved.
    fn moved<T: Shift + bytemuck::Pod>(item: T) -> Vec<(usize, f32)> {
        let by = PixelOrigin { x: 1, y: 5 }
            .shift_to(PixelOrigin { x: 4, y: 3 })
            .expect("the origins differ");
        let shifted = item.shifted(by);
        let before: &[f32] = bytemuck::cast_slice(bytemuck::bytes_of(&item));
        let after: &[f32] = bytemuck::cast_slice(bytemuck::bytes_of(&shifted));
        before
            .iter()
            .zip(after)
            .enumerate()
            .filter(|(_, (was, is))| was.to_bits() != is.to_bits())
            .map(|(index, (was, is))| (index * 4, is - was))
            .collect()
    }

    /// The words a shift by `(3, -2)` moves: the x and y of each position at
    /// `offsets`.
    fn positions(offsets: &[usize]) -> Vec<(usize, f32)> {
        let mut words: Vec<(usize, f32)> = offsets
            .iter()
            .flat_map(|&offset| [(offset, 3.0), (offset + 4, -2.0)])
            .collect();
        words.sort_by_key(|&(offset, _)| offset);
        words
    }

    /// Each instance type moves exactly its device positions, every other
    /// word untouched: a placement by translation unless the instance is in
    /// the baked layout, whose bounds are device pixels.
    #[test]
    fn a_shift_moves_exactly_the_device_positions() {
        let baked_rect = RectInstance {
            transform: IDENTITY,
            transform_translate: [0.0; 2],
            ..patterned()
        };
        let uniform_glyph = PlacedGlyphInstance {
            transform: IDENTITY,
            origin: [0.0; 3],
            ..patterned()
        };
        type Row = (&'static str, Vec<(usize, f32)>, Vec<usize>);
        let baked_elliptical_rect = EllipticalRectInstance {
            transform: IDENTITY,
            transform_translate: [0.0; 2],
            ..patterned()
        };
        let rows: [Row; 15] = [
            (
                "an affine rect",
                moved(patterned::<RectInstance>()),
                vec![offset_of!(RectInstance, transform_translate)],
            ),
            (
                "a baked rect",
                moved(baked_rect),
                vec![offset_of!(RectInstance, bounds)],
            ),
            (
                "an affine elliptical rect",
                moved(patterned::<EllipticalRectInstance>()),
                vec![offset_of!(EllipticalRectInstance, transform_translate)],
            ),
            (
                "a baked elliptical rect",
                moved(baked_elliptical_rect),
                vec![offset_of!(EllipticalRectInstance, bounds)],
            ),
            (
                "an arc",
                moved(patterned::<ArcInstance>()),
                vec![offset_of!(ArcInstance, transform_translate)],
            ),
            (
                "a shadow",
                moved(patterned::<ShadowInstance>()),
                vec![
                    offset_of!(ShadowInstance, bounds),
                    offset_of!(ShadowInstance, outer_center),
                ],
            ),
            (
                "a linear gradient",
                moved(patterned::<LinearGradientInstance>()),
                vec![offset_of!(LinearGradientInstance, transform_translate)],
            ),
            (
                "a radial gradient",
                moved(patterned::<RadialGradientInstance>()),
                vec![offset_of!(RadialGradientInstance, transform_translate)],
            ),
            (
                "a sweep gradient",
                moved(patterned::<SweepGradientInstance>()),
                vec![offset_of!(SweepGradientInstance, transform_translate)],
            ),
            (
                "a letter",
                moved(patterned::<GlyphInstance>()),
                vec![offset_of!(GlyphInstance, at)],
            ),
            (
                "an affine glyph",
                moved(patterned::<PlacedGlyphInstance>()),
                vec![offset_of!(PlacedGlyphInstance, origin)],
            ),
            (
                "a placed glyph on the device grid",
                moved(uniform_glyph),
                vec![offset_of!(PlacedGlyphInstance, dst_rect)],
            ),
            (
                "an image",
                moved(patterned::<TextureInstance>()),
                vec![offset_of!(TextureInstance, origin_and_x)],
            ),
            (
                "a tessellated vertex",
                moved(patterned::<Vertex>()),
                vec![offset_of!(Vertex, position)],
            ),
            (
                "a rect at the device origin",
                moved(RectInstance {
                    bounds: [0.0, 0.0, 4.0, 4.0],
                    ..baked_rect
                }),
                vec![offset_of!(RectInstance, bounds)],
            ),
        ];
        for (row, words, offsets) in rows {
            assert_eq!(words, positions(&offsets), "{row}");
        }
    }
}
