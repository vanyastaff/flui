//! `ClipSuperellipseLayer` — clips its subtree to an iOS-style squircle.

use flui_foundation::geometry::{RSuperellipse, Rect};
use flui_painting::paint::Clip;

use super::clip_shape::LayerClip;
use crate::track::{CornerTrack, TrackTime};

/// Layer that clips children to a superellipse (squircle) shape.
///
/// Superellipse clipping provides smoother corner transitions than
/// standard rounded rectangles, matching iOS/SwiftUI's `.continuous`
/// corner style.
///
/// # Architecture
///
/// ```text
/// ClipSuperellipseLayer
///   │
///   │ Apply superellipse clip (GPU stencil or shader)
///   ▼
/// Children rendered within clipped bounds
/// ```
///
/// # Example
///
/// ```rust
/// use flui_layer::ClipSuperellipseLayer;
/// use flui_foundation::geometry::{RSuperellipse, Radius, Rect};
/// use flui_painting::paint::Clip;
///
/// // Create superellipse with 20px corner radius
/// let squircle = RSuperellipse::from_rect_circular(
///     Rect::from_xywh(0.0, 0.0, 100.0, 100.0),
///     20.0,
/// );
/// let layer = ClipSuperellipseLayer::new(squircle, Clip::AntiAlias);
///
/// assert_eq!(layer.clip_superellipse().width(), 100.0);
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct ClipSuperellipseLayer {
    /// The superellipse to clip to
    shape: LayerClip<RSuperellipse>,

    /// Clip behavior (HardEdge, AntiAlias, etc.)
    clip_behavior: Clip,
}

impl ClipSuperellipseLayer {
    /// Clips the subtree to a superellipse, one that stands still or one whose corners follow a
    /// [`CornerTrack`]; `Clip::None` is accepted and lowered as no clip.
    #[inline]
    #[must_use]
    pub fn new(shape: impl Into<LayerClip<RSuperellipse>>, clip_behavior: Clip) -> Self {
        Self {
            shape: shape.into(),
            clip_behavior,
        }
    }

    /// Anti-aliased clip edge.
    #[inline]
    #[must_use]
    pub fn anti_alias(clip_superellipse: RSuperellipse) -> Self {
        Self::new(clip_superellipse, Clip::AntiAlias)
    }

    /// Aliased clip: cheapest, jagged on curves and diagonals.
    #[inline]
    #[must_use]
    pub fn hard_edge(clip_superellipse: RSuperellipse) -> Self {
        Self::new(clip_superellipse, Clip::HardEdge)
    }

    /// The clip shape, for one that moves the shape it comes to rest at.
    #[inline]
    #[must_use]
    pub fn clip_superellipse(&self) -> RSuperellipse {
        self.shape.at_rest()
    }

    /// The clip shape at `at`: what the raster side draws at that tick.
    #[inline]
    #[must_use]
    pub fn clip_superellipse_at(&self, at: TrackTime) -> RSuperellipse {
        self.shape.at(at)
    }

    /// The track the corners follow, `None` for a shape that does not move.
    #[inline]
    #[must_use]
    pub const fn track(&self) -> Option<&CornerTrack> {
        self.shape.track()
    }

    /// How the edge is rasterised; `Clip::None` means no clip.
    #[inline]
    #[must_use]
    pub fn clip_behavior(&self) -> Clip {
        self.clip_behavior
    }

    /// The clip shape's bounding box, which holds it at every time.
    #[inline]
    #[must_use]
    pub fn bounds(&self) -> Rect<f64> {
        self.shape.bounds()
    }

    /// Whether the layer clips at all (`clip_behavior != Clip::None`).
    #[inline]
    #[must_use]
    pub fn is_clipping(&self) -> bool {
        self.clip_behavior.is_clipping()
    }
}
