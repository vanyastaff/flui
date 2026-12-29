//! What one frame clears to before content (ADR-0469 §2): the scene's
//! background as the target it is drawn into shows it.

use flui_layer::SceneBackground;

/// The colour every clear of one frame writes: the full clear, the clear a
/// partial frame draws inside its damage, an offscreen or headless clear and
/// the clear of a present blit. Premultiplied, as every pass writes: a
/// transparent background is `(0, 0, 0, 0)` and an opaque one its colour.
///
/// The channels map straight through, as the painter maps a fill's colour, so
/// a full frame and a partial frame clear to the same texels
/// (`partial_equals_full_inside_damage`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ClearColor([f32; 4]);

impl ClearColor {
    /// Nothing, whatever the scene's background: an image an application lays
    /// over what it draws itself (ADR-0554 §5).
    pub(crate) const NOTHING: Self = Self([0.0; 4]);

    /// `background` on a target that shows what lies behind it when
    /// `shows_backdrop`: a transparent background clears to `(0, 0, 0, 0)`
    /// there and to its fallback elsewhere, so a window whose surface cannot
    /// carry alpha shows its colour and not black (ADR-0469 §3).
    pub(crate) fn of(background: SceneBackground, shows_backdrop: bool) -> Self {
        if background.is_transparent() && shows_backdrop {
            return Self::NOTHING;
        }
        Self(background.opaque_color().color().to_rgba_f32_array())
    }

    /// The colour of an offscreen or headless frame of `background`: its
    /// texture keeps alpha, so a transparent background shows as alpha 0.
    pub(crate) fn offscreen(background: SceneBackground) -> Self {
        Self::of(background, true)
    }

    /// Whether it leaves what lies behind the target to be seen.
    pub(crate) fn shows_what_is_behind(self) -> bool {
        self.0[3] < 1.0
    }

    /// The colour, premultiplied.
    pub(crate) const fn rgba(self) -> [f32; 4] {
        self.0
    }

    /// The colour as a render pass's clear value.
    pub(crate) fn wgpu(self) -> wgpu::Color {
        let [r, g, b, a] = self.0.map(f64::from);
        wgpu::Color { r, g, b, a }
    }
}

impl Default for ClearColor {
    /// An offscreen frame with no scene's background: white, the colour of
    /// [`SceneBackground::default`]. Only test and bench paths that draw no
    /// scene's version take it; a window's frame clears to its version's.
    fn default() -> Self {
        Self::offscreen(SceneBackground::default())
    }
}

#[cfg(test)]
mod tests {
    use flui_painting::styling::OpaqueColor;

    use super::*;

    #[test]
    fn a_transparent_background_clears_to_alpha_zero_only_where_it_shows() {
        let transparent = SceneBackground::for_window(OpaqueColor::BLACK, true);
        assert_eq!(ClearColor::of(transparent, true).rgba(), [0.0; 4]);
        assert_eq!(
            ClearColor::of(transparent, false).rgba(),
            [0.0, 0.0, 0.0, 1.0],
            "a surface that cannot show the backdrop clears to the fallback"
        );
        let white = SceneBackground::default();
        assert_eq!(ClearColor::of(white, true).rgba(), [1.0; 4]);
        assert_eq!(ClearColor::offscreen(white).wgpu(), wgpu::Color::WHITE);
    }
}
