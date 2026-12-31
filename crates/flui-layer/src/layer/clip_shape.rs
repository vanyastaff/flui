//! What a rounded clip layer clips to: one shape, or one whose sides and corners move.

use std::fmt::Debug;
use std::sync::Arc;

use flui_foundation::geometry::{Offset, Point, RRect, RSuperellipse, Rect};

use crate::track::{ClipTrack, TrackTime};

/// A shape a [`LayerClip`] clips to: [`RRect`] or [`RSuperellipse`].
pub trait RoundedShape: Copy + Debug + PartialEq + sealed::Sealed + 'static {
    /// The shape in the box of `shape`, with its radii.
    fn like(shape: RRect) -> Self;

    /// The box around the shape.
    fn outer(&self) -> Rect;

    /// The horizontal radius of the top left corner.
    fn first_radius(&self) -> f64;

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
    fn like(shape: RRect) -> Self {
        shape
    }

    fn outer(&self) -> Rect {
        self.bounding_rect()
    }

    fn first_radius(&self) -> f64 {
        self.top_left.x
    }

    fn moved(&self, offset: Offset) -> Self {
        self.translate_offset(offset)
    }

    fn holds(&self, point: Point) -> bool {
        self.contains(point)
    }
}

impl RoundedShape for RSuperellipse {
    fn like(shape: RRect) -> Self {
        Self::from_rect_and_corners(
            shape.rect,
            shape.top_left,
            shape.top_right,
            shape.bottom_right,
            shape.bottom_left,
        )
    }

    fn outer(&self) -> Rect {
        self.outer_rect()
    }

    fn first_radius(&self) -> f64 {
        self.tl_radius().x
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
/// [`ClipTrack`] the raster side samples at each tick (ADR-0439 §2).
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
#[derive(Debug, Clone, PartialEq)]
pub struct LayerClip<S>(Kind<S>);

/// The shape in the fewest bytes it takes, so that a clip layer sits inline in a
/// [`Layer`](crate::Layer): a card, a pill or a chip is one radius, and its clip asks the heap for
/// nothing. A shape takes the first form that holds it whole ([`Kind::of`]), so two equal shapes
/// have one form.
#[derive(Debug, Clone, PartialEq)]
enum Kind<S> {
    /// Four round corners of one radius.
    Round {
        outer: Rect,
        radius: f64,
    },
    /// Any other corners.
    Cornered(Arc<S>),
    Moving(ClipTrack),
}

impl<S: RoundedShape> Kind<S> {
    fn of(shape: S) -> Self {
        let (outer, radius) = (shape.outer(), shape.first_radius());
        if round::<S>(outer, radius) == shape {
            Self::Round { outer, radius }
        } else {
            Self::Cornered(Arc::new(shape))
        }
    }
}

/// `outer` with four round corners of `radius`.
fn round<S: RoundedShape>(outer: Rect, radius: f64) -> S {
    S::like(RRect::from_rect_circular(outer, radius))
}

impl<S: RoundedShape> LayerClip<S> {
    /// A shape that stands still.
    #[must_use]
    pub fn still(shape: S) -> Self {
        Self(Kind::of(shape))
    }

    /// The shape at `at`: the one read the raster side takes at each tick.
    #[must_use]
    pub fn at(&self, at: TrackTime) -> S {
        match &self.0 {
            Kind::Round { outer, radius } => round(*outer, *radius),
            Kind::Cornered(shape) => **shape,
            Kind::Moving(track) => S::like(track.shape_at(at)),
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
            Kind::Round { outer, .. } => *outer,
            Kind::Cornered(shape) => shape.outer(),
            Kind::Moving(track) => track.bounds(),
        }
    }

    /// The track the shape follows, `None` for one that does not move.
    #[must_use]
    pub const fn track(&self) -> Option<&ClipTrack> {
        match &self.0 {
            Kind::Round { .. } | Kind::Cornered(_) => None,
            Kind::Moving(track) => Some(track),
        }
    }

    /// The same clip in the space where its own space's origin stands at `origin`.
    #[must_use]
    pub fn translate_offset(&self, origin: Offset) -> Self {
        Self(match &self.0 {
            Kind::Round { outer, radius } => Kind::Round {
                outer: outer.translate_offset(origin),
                radius: *radius,
            },
            Kind::Cornered(shape) => Kind::Cornered(Arc::new(shape.moved(origin))),
            Kind::Moving(track) => Kind::Moving(track.translate_offset(origin)),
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

impl<S: RoundedShape> From<ClipTrack> for LayerClip<S> {
    fn from(track: ClipTrack) -> Self {
        Self(Kind::Moving(track))
    }
}
