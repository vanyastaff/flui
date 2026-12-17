//! A colour whose alpha is 1: what a window's background is, so an opaque
//! background cannot hold a translucent colour (ADR-0469 §1).

use super::Color;

/// A [`Color`] whose alpha is 1.
///
/// ```
/// use flui_painting::styling::{Color, OpaqueColor};
///
/// let white = OpaqueColor::try_new(Color::WHITE).expect("white is opaque");
/// assert_eq!(white.color(), Color::WHITE);
/// assert!(OpaqueColor::try_new(Color::rgba(0, 0, 0, 128)).is_err());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OpaqueColor(Color);

/// The colour given to [`OpaqueColor::try_new`] is not opaque.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the colour {0:?} is not opaque")]
pub struct TranslucentColor(pub Color);

impl OpaqueColor {
    /// White.
    pub const WHITE: Self = Self(Color::WHITE);

    /// Black.
    pub const BLACK: Self = Self(Color::BLACK);

    /// `color`, when its alpha is 1.
    ///
    /// # Errors
    /// [`TranslucentColor`] for a colour whose alpha is below 1.
    pub const fn try_new(color: Color) -> Result<Self, TranslucentColor> {
        if color.is_opaque() {
            Ok(Self(color))
        } else {
            Err(TranslucentColor(color))
        }
    }

    /// The opaque colour of `r`, `g` and `b`, in sRGB bytes.
    #[must_use]
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self(Color::rgb(r, g, b))
    }

    /// The colour, alpha 1.
    #[must_use]
    pub const fn color(self) -> Color {
        self.0
    }
}

impl From<OpaqueColor> for Color {
    fn from(opaque: OpaqueColor) -> Self {
        opaque.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_opaque_colour_is_taken() {
        assert_eq!(
            OpaqueColor::try_new(Color::rgb(1, 2, 3)).map(OpaqueColor::color),
            Ok(Color::rgb(1, 2, 3))
        );
        let translucent = Color::rgba(1, 2, 3, 254);
        assert_eq!(
            OpaqueColor::try_new(translucent),
            Err(TranslucentColor(translucent))
        );
        assert!(OpaqueColor::try_new(Color::TRANSPARENT).is_err());
        assert_eq!(OpaqueColor::rgb(9, 8, 7).color(), Color::rgb(9, 8, 7));
    }
}
