//! What the alpha of a material's base colour means (ADR-0583).

use super::{PbrMaterial, SurfaceContent};
use crate::paint::Image;

/// How the alpha of a [`PbrMaterial`]'s base colour, its texture's times that
/// of [`base_color`](PbrMaterial::base_color) and that of the [colours of the mesh](super::Mesh3d::with_colors),
/// is read.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub enum AlphaMode {
    /// A painted surface: where its texture or its vertices are not opaque it blends over what was drawn before it,
    /// and a base colour whose own alpha is below one makes the whole of it translucent.
    #[default]
    Painted,
    /// Alpha is ignored: the surface covers what is behind it everywhere.
    Opaque,
    /// The surface is there where its alpha is at least `cutoff`, and nowhere else: a leaf, a
    /// grille. It casts a shadow of its shape, and the order of such surfaces changes nothing.
    ///
    /// A ray goes through its holes where its texture is an image of decoded pixels, and meets the
    /// whole mesh where it is `KTX2` blocks or a live surface, whose alpha the processor does not have.
    Cutout {
        /// From `0.0`, everything, to `1.0`, only what is wholly opaque.
        cutoff: f32,
    },
    /// The whole surface is translucent, as [`PbrMaterial::is_translucent`](super::PbrMaterial::is_translucent)
    /// says.
    Blend,
}

impl PbrMaterial {
    /// Whether a surface of this material is there at `uv`, where its vertices let through `share` of its alpha,
    /// for a ray: everywhere but in the holes of a
    /// cut-out, which are where the shader finds them from near.
    pub(super) fn is_there(&self, uv: [f32; 2], share: f32) -> bool {
        let AlphaMode::Cutout { cutoff } = self.alpha_mode else {
            return true;
        };
        let texel = match &self.base_color_texture {
            Some(SurfaceContent::Image(image)) => alpha_between_texels(image, uv).unwrap_or(1.0),
            Some(SurfaceContent::Picture { .. } | SurfaceContent::Layer(_)) | None => 1.0,
        };
        f64::from(self.base_color[3]) * f64::from(share) * texel >= f64::from(cutoff)
    }
}

/// The alpha of `image` at `uv`, between its four nearest texels, the image repeated past its sides as
/// the sampler of a material repeats it. `None` for one whose pixels are not decoded.
fn alpha_between_texels(image: &Image, uv: [f32; 2]) -> Option<f64> {
    let along = |at: f32, side: u32| {
        let side = f64::from(side);
        let at = f64::from(at).mul_add(side, -0.5);
        let texel = |step: f64| (at.floor() + step).rem_euclid(side) as u32;
        ([texel(0.0), texel(1.0)], at - at.floor())
    };
    let ([left, right], across) = along(uv[0], image.width());
    let ([top, bottom], down) = along(uv[1], image.height());
    let between = |from: f64, to: f64, part: f64| (to - from).mul_add(part, from);
    let row = |y| {
        let [from, to] = [left, right].map(|x| image.alpha_at(x, y));
        Some(between(f64::from(from?), f64::from(to?), across))
    };
    Some(between(row(top)?, row(bottom)?, down))
}
