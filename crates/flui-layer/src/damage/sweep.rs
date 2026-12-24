//! How far a motion track moves what it holds from where that comes to rest.

use flui_foundation::geometry::{Matrix4, Rect};

use super::closure::is_projective;
use crate::track::TransformTrack;

/// The offsets a tracked translation takes from its resting place over its whole motion, as a
/// rect that holds them, its rest (no offset) included.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Sweep(Rect<f64>);

impl Sweep {
    /// No motion.
    pub(crate) const STILL: Self = Self(Rect::ZERO);

    /// The whole motion of `track`, in the space it translates in.
    pub(crate) fn of(track: &TransformTrack) -> Self {
        let (extent, rest) = (track.extent(), track.rest());
        Self(Rect::from_ltrb(
            extent.left() - rest.dx,
            extent.top() - rest.dy,
            extent.right() - rest.dx,
            extent.bottom() - rest.dy,
        ))
    }

    /// The same motion as the space `matrix` leads to sees it; `None` under a perspective,
    /// where an offset is no one distance.
    pub(crate) fn under(self, matrix: &Matrix4) -> Option<Self> {
        if is_projective(matrix) {
            return None;
        }
        let m = &matrix.m;
        let axis = |along: f64, across: f64| {
            let (x, y) = (
                [along * self.0.left(), along * self.0.right()],
                [across * self.0.top(), across * self.0.bottom()],
            );
            (
                x[0].min(x[1]) + y[0].min(y[1]),
                x[0].max(x[1]) + y[0].max(y[1]),
            )
        };
        let ((left, right), (top, bottom)) = (axis(m[0], m[4]), axis(m[1], m[5]));
        Some(Self(Rect::from_ltrb(left, top, right, bottom)))
    }

    /// This motion inside another.
    pub(crate) fn within(self, outer: Self) -> Self {
        Self(Rect::from_ltrb(
            self.0.left() + outer.0.left(),
            self.0.top() + outer.0.top(),
            self.0.right() + outer.0.right(),
            self.0.bottom() + outer.0.bottom(),
        ))
    }

    /// Everywhere `rect` stands during the motion.
    pub(crate) fn rect(self, rect: Rect<f64>) -> Rect<f64> {
        Rect::from_ltrb(
            rect.left() + self.0.left(),
            rect.top() + self.0.top(),
            rect.right() + self.0.right(),
            rect.bottom() + self.0.bottom(),
        )
    }
}
