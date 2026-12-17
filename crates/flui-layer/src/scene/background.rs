//! What a frame clears to before content (ADR-0469 §1).

use flui_painting::styling::OpaqueColor;

/// What a frame clears to before content.
///
/// A [`SceneVersion`](super::SceneVersion) carries one, so it orders with the
/// frame that draws it, and a version whose background differs from the
/// version before it damages the whole frame. The UI runtime derives it for a
/// window from the window's colour and whether the window system draws a
/// backdrop behind it ([`Self::for_window`]).
///
/// ```
/// use flui_layer::SceneBackground;
/// use flui_painting::styling::OpaqueColor;
///
/// assert_eq!(SceneBackground::default(), SceneBackground::Opaque(OpaqueColor::WHITE));
/// assert_eq!(
///     SceneBackground::for_window(OpaqueColor::BLACK, true),
///     SceneBackground::Transparent { fallback: OpaqueColor::BLACK },
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SceneBackground {
    /// An opaque colour.
    Opaque(OpaqueColor),
    /// Transparent, so the window's backdrop shows; `fallback` where the
    /// surface cannot show it.
    Transparent {
        /// The colour a surface that cannot show the backdrop clears to.
        fallback: OpaqueColor,
    },
}

impl Default for SceneBackground {
    /// White, what a scene with no window behind it clears to.
    fn default() -> Self {
        Self::Opaque(OpaqueColor::WHITE)
    }
}

impl SceneBackground {
    /// The background of a window whose colour is `color`: transparent over
    /// `color` while the window system draws a backdrop behind the window,
    /// else `color`.
    #[must_use]
    pub const fn for_window(color: OpaqueColor, backdrop: bool) -> Self {
        if backdrop {
            Self::Transparent { fallback: color }
        } else {
            Self::Opaque(color)
        }
    }

    /// The colour a target that cannot show the backdrop clears to: the
    /// opaque colour, or a transparent background's fallback.
    #[must_use]
    pub const fn opaque_color(self) -> OpaqueColor {
        match self {
            Self::Opaque(color) | Self::Transparent { fallback: color } => color,
        }
    }

    /// Whether the backdrop shows where nothing is drawn.
    #[must_use]
    pub const fn is_transparent(self) -> bool {
        matches!(self, Self::Transparent { .. })
    }
}
