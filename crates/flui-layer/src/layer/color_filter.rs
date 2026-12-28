//! `ColorFilterLayer` — recolours its subtree with a [`ColorFilter`], or with a colour that moves.

use std::sync::Arc;

use flui_painting::paint::{BlendMode, ColorFilter, ColorMatrix};

use crate::track::{ColorTrack, TrackTime};

/// Layer that applies a [`ColorFilter`] to its children.
///
/// Color filters transform the color of every pixel rendered by children.
/// The full [`ColorFilter`] enum is supported:
///
/// | Variant | Effect |
/// |---|---|
/// | [`ColorFilter::Matrix`] | 5×4 matrix in un-premultiplied RGBA |
/// | [`ColorFilter::Mode`] | Porter-Duff / W3C blend of a solid color |
/// | [`ColorFilter::ModeThenMatrix`] | the blend, then the matrix over its result |
/// | [`ColorFilter::LinearToSrgbGamma`] | linear → sRGB transfer per RGB channel |
/// | [`ColorFilter::SrgbToLinearGamma`] | sRGB → linear transfer per RGB channel |
///
/// Use the constructors on [`ColorFilter`] directly to build the filter value:
///
/// ```rust
/// use flui_layer::ColorFilterLayer;
/// use flui_painting::paint::{ColorFilter, BlendMode};
/// use flui_painting::styling::Color;
/// use flui_painting::paint::ColorMatrix;
///
/// // Matrix-based filter (e.g. grayscale).
/// let layer = ColorFilterLayer::new(ColorFilter::grayscale());
///
/// // Mode-based filter: tint with 50% opacity blue.
/// let tint = ColorFilterLayer::new(
///     ColorFilter::mode(Color::BLUE, BlendMode::SrcOver),
/// );
///
/// // Identity (no transformation): equivalent to no filter layer.
/// let identity = ColorFilterLayer::identity();
/// ```
///
/// # Performance
///
/// Color filter layers require offscreen rendering and per-pixel computation.
/// One whose filter changes nothing ([`ColorFilter::is_identity`]) is drawn with
/// no group, and so is one that gives a colour ([`Self::tint`], or [`BlendMode::SrcIn`])
/// to a few shapes and glyphs that do not touch.
#[derive(Debug, Clone, PartialEq)]
pub struct ColorFilterLayer(Kind);

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    /// Shared with whoever states it, so a layer built again each frame copies no filter.
    Still(Arc<ColorFilter>),
    Tint(ColorTrack),
}

impl ColorFilterLayer {
    /// Recolours the subtree with `color_filter`.
    #[inline]
    #[must_use]
    pub fn new(color_filter: impl Into<Arc<ColorFilter>>) -> Self {
        Self(Kind::Still(color_filter.into()))
    }

    /// Gives all that is drawn inside the colour `track` has at each time, and leaves it its own
    /// coverage: [`BlendMode::SrcIn`] of a colour the raster side samples at each tick
    /// (ADR-0439 §2). Ink of opaque white shows the colour itself.
    #[inline]
    #[must_use]
    pub fn tint(track: ColorTrack) -> Self {
        Self(Kind::Tint(track))
    }

    /// A filter that changes nothing, which the engine draws with no group.
    #[inline]
    #[must_use]
    pub fn identity() -> Self {
        Self::new(ColorFilter::Matrix(ColorMatrix::identity()))
    }

    /// The filter applied to the subtree, for a [tint](Self::tint) that of the colour it rests at.
    #[inline]
    #[must_use]
    pub fn color_filter(&self) -> ColorFilter {
        self.color_filter_at(TrackTime::REST)
    }

    /// The filter at `at`: the one read the raster side takes at each tick.
    #[must_use]
    pub fn color_filter_at(&self, at: TrackTime) -> ColorFilter {
        match &self.0 {
            Kind::Still(filter) => **filter,
            Kind::Tint(track) => ColorFilter::mode(track.color_at(at), BlendMode::SrcIn),
        }
    }

    /// The track of a [tint](Self::tint), `None` for a filter that does not move.
    #[inline]
    #[must_use]
    pub const fn track(&self) -> Option<&ColorTrack> {
        match &self.0 {
            Kind::Still(_) => None,
            Kind::Tint(track) => Some(track),
        }
    }
}

impl Default for ColorFilterLayer {
    #[inline]
    fn default() -> Self {
        Self::identity()
    }
}
