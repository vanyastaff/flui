//! How far a motion track moves what it holds from one place of its motion.

use flui_foundation::geometry::{Matrix4, Point, Rect};

use super::closure::is_projective;
use crate::layer::TransformLayer;
use crate::track::{Moves, scaled_about};

/// The places a tracked transform takes over its whole motion, told from one of them
/// ([`TransformLayer::swept`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Sweep {
    /// Any offset of this rect, which holds no offset too.
    Offsets(Rect<f64>),
    /// Nearer along each axis to this point, or as near on its other side.
    Toward(Point),
    /// Turned by any angle about this point, no farther from it than `stretch` times as far.
    Around { about: Point, stretch: f64 },
}

impl TransformLayer {
    /// The motion of the layer's track and the matrix it is told from, `None` where that is
    /// the layer's own at rest. `None` for a layer with no track.
    ///
    /// A scale is told from the largest factor it takes: a reach of a filter in device pixels
    /// grows no farther than there, and the box around it holds every smaller one.
    pub(crate) fn swept(&self) -> Option<(Sweep, Option<Matrix4>)> {
        let track = self.track()?;
        Some(match *track.moves() {
            Moves::Offset { x, y } => {
                let ((left, right), (top, bottom)) = (x.extent(), y.extent());
                let offsets = Rect::from_ltrb(
                    left - x.rest(),
                    top - y.rest(),
                    right - x.rest(),
                    bottom - y.rest(),
                );
                (Sweep::Offsets(offsets), None)
            }
            Moves::Scale { factor, about } => {
                let (least, greatest) = factor.extent();
                let largest = least.abs().max(greatest.abs());
                let there = scaled_about(largest, about) * self.base();
                (Sweep::Toward(about), Some(there))
            }
            Moves::Turn { about, .. } => {
                let around = Sweep::Around {
                    about,
                    stretch: 1.0,
                };
                (around, Some(self.base()))
            }
        })
    }
}

impl Sweep {
    /// The device pixels to add on each side of what the motion sweeps. The box it is told
    /// from is the one an upright pixel touches; a turned one touches a point as far as its
    /// diagonal away, and a moving translation is carried up to a pixel (ADR-0425 §3).
    pub(crate) const fn loose(self) -> f64 {
        match self {
            Self::Offsets(_) => 0.0,
            Self::Toward(_) | Self::Around { .. } => 3.0,
        }
    }

    /// How many device pixels a turned pixel can stand beside the box of what a clip left
    /// ([`Scope::turned`](crate::scene::geometry::scope::Scope::turned)) at any place of the motion, `held` in the space it
    /// moves: a scale of both axes keeps it, and a turn by any angle doubles it at the most and adds
    /// the half of a pixel that it turns itself.
    pub(crate) const fn turned(self, held: f64) -> f64 {
        match self {
            Self::Offsets(_) | Self::Toward(_) => held,
            Self::Around { .. } => 2.0 * held + 0.5,
        }
    }

    /// The same motion as the space `matrix` leads to sees it; `None` where it has no bound
    /// there: under a perspective, where an offset is no one distance, and where a number of
    /// it leaves the range of an `f64`.
    pub(crate) fn under(self, matrix: &Matrix4) -> Option<Self> {
        if is_projective(matrix) {
            return None;
        }
        let m = &matrix.m;
        let moved = |about: Point| {
            let (x, y) = matrix.transform_point(about.x, about.y);
            (x.is_finite() && y.is_finite()).then(|| Point::new(x, y))
        };
        match self {
            Self::Offsets(offsets) => {
                if !offsets.is_finite() {
                    return None;
                }
                let axis = |along: f64, across: f64| {
                    let (x, y) = (
                        [along * offsets.left(), along * offsets.right()],
                        [across * offsets.top(), across * offsets.bottom()],
                    );
                    (
                        x[0].min(x[1]) + y[0].min(y[1]),
                        x[0].max(x[1]) + y[0].max(y[1]),
                    )
                };
                let ((left, right), (top, bottom)) = (axis(m[0], m[4]), axis(m[1], m[5]));
                Some(Rect::from_ltrb(left, top, right, bottom))
                    .filter(Rect::is_finite)
                    .map(Self::Offsets)
            }
            // A scale of both axes is the same one in every linear map.
            Self::Toward(about) => moved(about).map(Self::Toward),
            // A turn in a map that stretches one direction more than another takes a point
            // along an ellipse, at most as many times farther as the two differ.
            Self::Around { about, stretch } => {
                let stretch = stretch * uneven(matrix);
                moved(about)
                    .filter(|_| stretch.is_finite())
                    .map(|about| Self::Around { about, stretch })
            }
        }
    }

    /// Everywhere `rect` stands during the motion.
    pub(crate) fn rect(self, rect: Rect<f64>) -> Rect<f64> {
        let around = |about: Point, x: f64, y: f64| {
            Rect::from_ltrb(about.x - x, about.y - y, about.x + x, about.y + y)
        };
        let farthest = |about: Point| {
            (
                (rect.left() - about.x)
                    .abs()
                    .max((rect.right() - about.x).abs()),
                (rect.top() - about.y)
                    .abs()
                    .max((rect.bottom() - about.y).abs()),
            )
        };
        match self {
            Self::Offsets(offsets) => Rect::from_ltrb(
                rect.left() + offsets.left(),
                rect.top() + offsets.top(),
                rect.right() + offsets.right(),
                rect.bottom() + offsets.bottom(),
            ),
            Self::Toward(about) => {
                let (x, y) = farthest(about);
                around(about, x, y)
            }
            Self::Around { about, stretch } => {
                let (x, y) = farthest(about);
                let radius = x.hypot(y) * stretch;
                around(about, radius, radius)
            }
        }
    }
}

/// How many times farther the linear part of `matrix` takes one direction than another; not
/// finite where it takes one nowhere.
fn uneven(matrix: &Matrix4) -> f64 {
    let m = &matrix.m;
    let (sum, area) = (
        m[0] * m[0] + m[1] * m[1] + m[4] * m[4] + m[5] * m[5],
        2.0 * (m[0] * m[5] - m[1] * m[4]).abs(),
    );
    (sum + ((sum - area) * (sum + area)).max(0.0).sqrt()) / area
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A number past the range is no bound, not a box of nothing: `0 · inf` is not a number,
    /// and the least of it and another is the other.
    #[test]
    fn a_motion_out_of_range_has_no_bound() {
        let far = Matrix4::scaling(1e200, 1.0, 1.0);
        let flat = Matrix4::scaling(0.0, 1.0, 1.0);
        let about = Point::new(1e200, 0.0);
        let offsets = |right| Sweep::Offsets(Rect::from_ltrb(0.0, 0.0, right, 1.0));
        assert_eq!(offsets(1e200).under(&far), None);
        assert_eq!(offsets(f64::INFINITY).under(&flat), None);
        assert_eq!(Sweep::Toward(about).under(&far), None);
        let turn = Sweep::Around {
            about: Point::ZERO,
            stretch: 1.0,
        };
        assert_eq!(turn.under(&flat), None, "a disc seen from its edge");
    }
}
