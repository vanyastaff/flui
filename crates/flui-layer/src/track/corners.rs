//! The motion of the corners of a rounded shape.

use flui_foundation::geometry::{Offset, Rect};

use super::{MotionTrack, TrackTime};

/// A box that stands still and whose four corners, round alike, have a radius that follows a
/// motion track (ADR-0439 §2). A motion that goes below zero leaves the corners square there, and
/// one past half of the shorter side leaves them at that half.
///
/// ```rust
/// use std::time::Duration;
///
/// use flui_foundation::geometry::Rect;
/// use flui_layer::{CornerTrack, CubicBezier, CubicBezierTrack, TrackTime};
///
/// let start = TrackTime::from_nanos(0);
/// let length = Duration::from_millis(100);
/// let round = CubicBezierTrack::try_new(CubicBezier::LINEAR, start, length, 0.0, 8.0)?;
/// let corners = CornerTrack::new(Rect::from_xywh(0.0, 0.0, 100.0, 40.0), round.into());
///
/// assert_eq!(corners.radius_at(start.saturating_add(length / 2)), 4.0);
/// assert_eq!(corners.radius_at(TrackTime::REST), 8.0);
/// # Ok::<(), flui_layer::TrackError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CornerTrack {
    rect: Rect,
    radius: MotionTrack,
}

impl CornerTrack {
    /// The corners of `rect`, rounded by `radius`.
    #[must_use]
    pub const fn new(rect: Rect, radius: MotionTrack) -> Self {
        Self { rect, radius }
    }

    /// The box, which no moment of the motion leaves.
    #[must_use]
    pub const fn rect(&self) -> Rect {
        self.rect
    }

    /// The motion of the radius, as it was stated.
    #[must_use]
    pub const fn radius(&self) -> &MotionTrack {
        &self.radius
    }

    /// The first time from which it holds its resting radius.
    #[must_use]
    pub fn settles_at(&self) -> TrackTime {
        self.radius.settles_at()
    }

    /// The radius drawn at `at`.
    #[must_use]
    pub fn radius_at(&self, at: TrackTime) -> f64 {
        let half = self.rect.width().min(self.rect.height()) * 0.5;
        // In this order a box of no size, whose half is zero, has square corners.
        self.radius.evaluate(at).value.min(half).max(0.0)
    }

    /// The same motion in the space where its own space's origin stands at `origin`.
    #[must_use]
    pub fn translate_offset(&self, origin: Offset) -> Self {
        Self::new(self.rect.translate_offset(origin), self.radius)
    }

    /// The four corners of the box that hold every point the shapes of radius `one` and `other` do
    /// not share.
    pub(crate) fn between(&self, one: f64, other: f64) -> [Rect; 4] {
        let side = one.max(other);
        let Rect { min, max } = self.rect;
        let corner = |x, y| Rect::from_xywh(x, y, side, side);
        [
            corner(min.x, min.y),
            corner(max.x - side, min.y),
            corner(max.x - side, max.y - side),
            corner(min.x, max.y - side),
        ]
    }
}
