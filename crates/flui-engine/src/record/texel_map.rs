//! Where a texture made outside a pass holds the root pixels a quad of the pass shows.

use flui_foundation::geometry::Rect;

/// A part of a texture that holds root pixels, a texel of it as many of them along each axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TexelMap {
    /// The root place of the first corner of [`Self::first`].
    pub(crate) corner: [f64; 2],
    /// Root pixels per texel.
    pub(crate) texel: [f64; 2],
    /// The first texel of the part.
    pub(crate) first: [u32; 2],
    /// The size of the whole texture in texels.
    pub(crate) size: (u32, u32),
}

impl TexelMap {
    /// Whether a texel holds more than one pixel along an axis, so what shows it reads between texels.
    pub(crate) fn is_reduced(&self) -> bool {
        self.texel.iter().any(|texel| *texel > 1.0)
    }

    /// Where `rect`, in root pixels, lies on the texture: `[u0, v0, u1, v1]`.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a coordinate on the texture"
    )]
    pub(crate) fn uv(&self, rect: Rect<f64>) -> [f32; 4] {
        let size = <[u32; 2]>::from(self.size);
        let along = |axis: usize, edge: f64| {
            let texel = (edge - self.corner[axis]) / self.texel[axis] + f64::from(self.first[axis]);
            (texel / f64::from(size[axis])) as f32
        };
        [
            along(0, rect.left()),
            along(1, rect.top()),
            along(0, rect.right()),
            along(1, rect.bottom()),
        ]
    }

    /// Where the middles of the first and the last texel of `rect` lie, as [`Self::uv`] says it: a
    /// read held between them takes nothing from outside `rect`.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a coordinate on the texture"
    )]
    pub(crate) fn middles_of(&self, rect: Rect<f64>) -> [f32; 4] {
        let [left, top, right, bottom] = self.uv(rect);
        let (width, height) = self.size;
        let half = |texels: u32| (0.5 / f64::from(texels)) as f32;
        let held = |first: f32, last: f32, half: f32| {
            let middle = first.midpoint(last);
            ((first + half).min(middle), (last - half).max(middle))
        };
        let (left, right) = held(left, right, half(width));
        let (top, bottom) = held(top, bottom, half(height));
        [left, top, right, bottom]
    }
}
