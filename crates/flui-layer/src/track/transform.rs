//! The motion of a transform layer: which part of its matrix its tracks drive.

use std::f64::consts::TAU;
use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Offset, Point};

use super::{MotionTrack, TrackTime};

/// The motion of a transform layer, in its parent's space: a translation, or a scale or a turn
/// about a point that stands still (ADR-0439 §2).
///
/// ```rust
/// use flui_foundation::geometry::Point;
/// use flui_layer::{CubicBezier, CubicBezierTrack, TrackTime, TransformTrack};
/// use std::time::Duration;
///
/// let start = TrackTime::from_nanos(0);
/// let length = Duration::from_millis(100);
/// let grow = CubicBezierTrack::try_new(CubicBezier::LINEAR, start, length, 0.0, 1.0)?;
/// let track = TransformTrack::scale(grow.into(), Point::new(20.0, 20.0));
///
/// let half = track.matrix_at(start.saturating_add(length / 2));
/// assert_eq!(half.transform_point(20.0, 20.0), (20.0, 20.0));
/// assert_eq!(half.transform_point(40.0, 20.0), (30.0, 20.0));
/// # Ok::<(), flui_layer::TrackError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TransformTrack(Moves);

/// What the tracks of a [`TransformTrack`] drive.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Moves {
    /// The offset along each axis.
    Offset { x: MotionTrack, y: MotionTrack },
    /// The factor of both axes about a point.
    Scale { factor: MotionTrack, about: Point },
    /// The angle about a point, in turns.
    Turn { turns: MotionTrack, about: Point },
}

impl TransformTrack {
    /// A translation by `x` and `y`.
    #[must_use]
    pub const fn translation(x: MotionTrack, y: MotionTrack) -> Self {
        Self(Moves::Offset { x, y })
    }

    /// A scale of both axes by `factor`, about a finite point that stands still.
    #[must_use]
    pub const fn scale(factor: MotionTrack, about: Point) -> Self {
        Self(Moves::Scale { factor, about })
    }

    /// A rotation by `turns`, about a finite point that stands still: `1.0` is one revolution,
    /// clockwise in the y-down plane.
    #[must_use]
    pub const fn rotation(turns: MotionTrack, about: Point) -> Self {
        Self(Moves::Turn { turns, about })
    }

    /// The matrix at `at`.
    #[must_use]
    pub fn matrix_at(&self, at: TrackTime) -> Matrix4 {
        match self.0 {
            Moves::Offset { x, y } => {
                Matrix4::translation(x.evaluate(at).value, y.evaluate(at).value, 0.0)
            }
            Moves::Scale { factor, about } => scaled_about(factor.evaluate(at).value, about),
            // One turn at most: a large count would lose the angle in the multiplication.
            Moves::Turn { turns, about } => conjugated(
                Matrix4::rotation_z(turns.evaluate(at).value.rem_euclid(1.0) * TAU),
                about,
            ),
        }
    }

    /// The first time from which it holds its resting matrix.
    #[must_use]
    pub fn settles_at(&self) -> TrackTime {
        match self.0 {
            Moves::Offset { x, y } => x.settles_at().max(y.settles_at()),
            Moves::Scale { factor: track, .. } | Moves::Turn { turns: track, .. } => {
                track.settles_at()
            }
        }
    }

    /// Whether it holds its resting matrix at `at`.
    #[must_use]
    pub fn is_settled(&self, at: TrackTime) -> bool {
        at >= self.settles_at()
    }

    /// The same motion in the space where its own space's origin stands at `origin`. A
    /// translation is the same in both, and stays shared.
    #[must_use]
    pub fn placed_at(self: Arc<Self>, origin: Offset) -> Arc<Self> {
        if origin == Offset::ZERO {
            return self;
        }
        let moved = |about: Point| Point::new(about.x + origin.dx, about.y + origin.dy);
        match self.0 {
            Moves::Offset { .. } => self,
            Moves::Scale { factor, about } => Arc::new(Self::scale(factor, moved(about))),
            Moves::Turn { turns, about } => Arc::new(Self::rotation(turns, moved(about))),
        }
    }

    /// What the tracks drive.
    pub(crate) const fn moves(&self) -> &Moves {
        &self.0
    }
}

/// A scale of both axes by `factor` about `about`.
pub(crate) fn scaled_about(factor: f64, about: Point) -> Matrix4 {
    conjugated(Matrix4::scaling(factor, factor, 1.0), about)
}

/// `linear` about `about` in place of the origin.
fn conjugated(linear: Matrix4, about: Point) -> Matrix4 {
    Matrix4::translation(about.x, about.y, 0.0)
        * linear
        * Matrix4::translation(-about.x, -about.y, 0.0)
}
