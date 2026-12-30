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
            Some(SurfaceContent::Image(image)) => self.alpha_of(image, uv).unwrap_or(1.0),
            Some(SurfaceContent::Picture { .. } | SurfaceContent::Layer(_)) | None => 1.0,
        };
        f64::from(self.base_color[3]) * f64::from(share) * texel >= f64::from(cutoff)
    }

    /// The alpha of `image` at `uv` as the sampler of the material reads it from near: between the four nearest
    /// texels, or that of the texel there where they are [`pixelated`](Self::pixelated). `None` for one whose pixels
    /// are not decoded, or that has none.
    fn alpha_of(&self, image: &Image, uv: [f32; 2]) -> Option<f64> {
        if image.width() == 0 || image.height() == 0 {
            return None;
        }
        let [along_u, along_v] = self.effective_wrap();
        let at = |uv: f32, side: u32| f64::from(uv) * f64::from(side);
        let alpha = |x: f64, y: f64| {
            let (x, y) = (
                along_u.texel(x, image.width()),
                along_v.texel(y, image.height()),
            );
            Some(f64::from(image.alpha_at(x, y)?))
        };
        let (x, y) = (at(uv[0], image.width()), at(uv[1], image.height()));
        if self.shows_pixels() {
            return alpha(x.floor(), y.floor());
        }
        let ((left, across), (top, down)) = (before(x), before(y));
        let row = |y| Some(between(alpha(left, y)?, alpha(left + 1.0, y)?, across));
        Some(between(row(top)?, row(top + 1.0)?, down))
    }
}

/// The texel whose middle is before `at`, and how far `at` is from it to the next.
fn before(at: f64) -> (f64, f64) {
    let texel = (at - 0.5).floor();
    (texel, at - 0.5 - texel)
}

fn between(from: f64, to: f64, part: f64) -> f64 {
    (to - from).mul_add(part, from)
}
