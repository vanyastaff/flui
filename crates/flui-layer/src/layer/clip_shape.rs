//! What a rounded clip layer clips to: one shape, or a box whose corners move.

use std::fmt::Debug;

use flui_foundation::geometry::{Offset, Point, RRect, RSuperellipse, Rect};

use crate::track::{CornerTrack, TrackTime};

/// A shape a [`LayerClip`] clips to: [`RRect`] or [`RSuperellipse`].
pub trait RoundedShape: Copy + Debug + PartialEq + sealed::Sealed + 'static {
    /// `rect` with four corners of `radius`.
    fn rounded(rect: Rect, radius: f64) -> Self;

    /// The box around the shape.
    fn outer(&self) -> Rect;

    /// The shape moved by `offset`.
    #[must_use]
    fn moved(&self, offset: Offset) -> Self;

    /// Whether `point` is inside the shape as it is drawn.
    fn holds(&self, point: Point) -> bool;
}

mod sealed {
    pub trait Sealed {}
    impl Sealed for super::RRect {}
    impl Sealed for super::RSuperellipse {}
}

impl RoundedShape for RRect {
    fn rounded(rect: Rect, radius: f64) -> Self {
        Self::from_rect_circular(rect, radius)
    }

    fn outer(&self) -> Rect {
        self.bounding_rect()
    }

    fn moved(&self, offset: Offset) -> Self {
        self.translate_offset(offset)
    }

    fn holds(&self, point: Point) -> bool {
        self.contains(point)
    }
}

impl RoundedShape for RSuperellipse {
    fn rounded(rect: Rect, radius: f64) -> Self {
        Self::from_rect_circular(rect, radius)
    }

    fn outer(&self) -> Rect {
        self.outer_rect()
    }

    fn moved(&self, offset: Offset) -> Self {
        self.translate_offset(offset)
    }

    fn holds(&self, point: Point) -> bool {
        self.contains(point)
    }
}

/// The shape of a [`ClipRRectLayer`](crate::ClipRRectLayer) or a
/// [`ClipSuperellipseLayer`](crate::ClipSuperellipseLayer): one that stands still, or a
/// [`CornerTrack`] the raster side samples at each tick (ADR-0439 §2).
///
/// ```
/// use flui_foundation::geometry::{RRect, Rect};
/// use flui_layer::LayerClip;
///
/// let card = RRect::from_rect_circular(Rect::from_xywh(0.0, 0.0, 100.0, 40.0), 8.0);
/// let clip = LayerClip::from(card);
/// assert_eq!(clip.at_rest(), card);
/// assert!(clip.track().is_none());
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayerClip<S>(Kind<S>);

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind<S> {
    Still(S),
    Corners(CornerTrack),
}

impl<S: RoundedShape> LayerClip<S> {
    /// A shape that stands still.
    #[must_use]
    pub const fn still(shape: S) -> Self {
        Self(Kind::Still(shape))
    }

    /// The shape at `at`: the one read the raster side takes at each tick.
    #[must_use]
    pub fn at(&self, at: TrackTime) -> S {
        match &self.0 {
            Kind::Still(shape) => *shape,
            Kind::Corners(track) => S::rounded(track.rect(), track.radius_at(at)),
        }
    }

    /// The shape, for a track the one it comes to rest at: what hits, semantics and a reader of
    /// the tree take the clip for.
    #[must_use]
    pub fn at_rest(&self) -> S {
        self.at(TrackTime::REST)
    }

    /// The box around the shape at every time.
    #[must_use]
    pub fn bounds(&self) -> Rect {
        match &self.0 {
            Kind::Still(shape) => shape.outer(),
            Kind::Corners(track) => track.rect(),
        }
    }

    /// The track the shape follows, `None` for one that does not move.
    #[must_use]
    pub const fn track(&self) -> Option<&CornerTrack> {
        match &self.0 {
            Kind::Still(_) => None,
            Kind::Corners(track) => Some(track),
        }
    }

    /// The same clip in the space where its own space's origin stands at `origin`.
    #[must_use]
    pub fn translate_offset(&self, origin: Offset) -> Self {
        Self(match &self.0 {
            Kind::Still(shape) => Kind::Still(shape.moved(origin)),
            Kind::Corners(track) => Kind::Corners(track.translate_offset(origin)),
        })
    }

    /// Whether `point` is inside the shape at rest.
    #[must_use]
    pub fn contains(&self, point: Point) -> bool {
        self.at_rest().holds(point)
    }
}

impl From<RRect> for LayerClip<RRect> {
    fn from(shape: RRect) -> Self {
        Self::still(shape)
    }
}

impl From<RSuperellipse> for LayerClip<RSuperellipse> {
    fn from(shape: RSuperellipse) -> Self {
        Self::still(shape)
    }
}

impl<S: RoundedShape> From<CornerTrack> for LayerClip<S> {
    fn from(track: CornerTrack) -> Self {
        Self(Kind::Corners(track))
    }
}
