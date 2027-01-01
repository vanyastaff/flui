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
        Some(match track.moves() {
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
            Moves::Scroll(scrolls) => (Sweep::Offsets(scrolls.extent()), None),
            &Moves::Scale { factor, about } => {
                let (least, greatest) = factor.extent();
                let largest = least.abs().max(greatest.abs());
                let there = scaled_about(largest, about) * self.base();
                (Sweep::Toward(about), Some(there))
            }
            &Moves::Turn { about, .. } => {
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
    /// (`Scope::turned`) at any place of the motion, `held` in the space it moves: a scale of both
    /// axes keeps it, and a turn by any angle doubles it at the most and adds the half of a pixel
    /// that it turns itself.
    pub(crate) const fn turned(self, held: f64) -> f64 {
        match self {
            Self::Offsets(_) | Self::Toward(_) => held,
            Self::Around { .. } => 2.0 * held + 0.5,
        }
    }

    /// How many device pixels apart two points of one pixel can lie where the motion is told from: a
    /// turn has them a diagonal apart, and as many times that as it stretches. A scale is told from its
    /// largest factor, and one down to a third of that is held. A slide is told from its end.
    pub(crate) const fn spans(self) -> f64 {
        match self {
            Self::Offsets(_) => 0.0,
            Self::Toward(_) => 3.0,
            Self::Around { stretch, .. } => std::f64::consts::SQRT_2 * stretch,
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
    use std::time::Duration;

    use super::*;
    use crate::track::{CubicBezier, CubicBezierTrack, MotionTrack, TrackTime, TransformTrack};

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

    /// A motion seen through a map that turns, leans and stretches: offsets are the box of
    /// their mapped corners, a centre moves with the map, and a turn reaches farther by as much
    /// as the map takes one direction farther than another, measured over sampled directions.
    #[test]
    fn a_motion_seen_through_a_map_moves_as_the_map_takes_it() {
        let turned = Matrix4::translation(40.0, 9.0, 0.0) * Matrix4::rotation_z(0.7);
        let offsets = Rect::from_ltrb(-20.0, -7.0, 35.0, 11.0);
        let about = Point::new(13.0, -5.0);
        for map in [
            turned,
            Matrix4::skew_2d(0.6, 0.0),
            Matrix4::skew_2d(0.0, -0.4),
            Matrix4::scaling(-3.0, 0.5, 1.0),
            turned * Matrix4::scaling(4.0, 1.0, 1.0),
            Matrix4::scaling(0.3, 2.0, 1.0) * turned,
        ] {
            let origin = map.transform_point(0.0, 0.0);
            let moved = |x: f64, y: f64| {
                let (there_x, there_y) = map.transform_point(x, y);
                (there_x - origin.0, there_y - origin.1)
            };
            let Some(Sweep::Offsets(mapped)) = Sweep::Offsets(offsets).under(&map) else {
                panic!("offsets under {map:?} are bounded");
            };
            let corners = [
                moved(offsets.left(), offsets.top()),
                moved(offsets.right(), offsets.top()),
                moved(offsets.left(), offsets.bottom()),
                moved(offsets.right(), offsets.bottom()),
            ];
            let least = |a: f64, b: f64| a.min(b);
            let most = |a: f64, b: f64| a.max(b);
            let expected = [
                corners.iter().map(|c| c.0).fold(f64::INFINITY, least),
                corners.iter().map(|c| c.1).fold(f64::INFINITY, least),
                corners.iter().map(|c| c.0).fold(f64::NEG_INFINITY, most),
                corners.iter().map(|c| c.1).fold(f64::NEG_INFINITY, most),
            ];
            let found = [mapped.left(), mapped.top(), mapped.right(), mapped.bottom()];
            for (found, expected) in found.into_iter().zip(expected) {
                assert!((found - expected).abs() < 1e-9, "{map:?}: {mapped:?}");
            }

            let (x, y) = map.transform_point(about.x, about.y);
            let there = Point::new(x, y);
            assert_eq!(
                Sweep::Toward(about).under(&map),
                Some(Sweep::Toward(there)),
                "{map:?}"
            );
            let (shortest, longest) =
                (0..36_000).fold((f64::INFINITY, 0.0), |(low, high), step| {
                    let angle = f64::from(step) * std::f64::consts::PI / 18_000.0;
                    let (x, y) = moved(angle.cos(), angle.sin());
                    (low.min(x.hypot(y)), f64::max(high, x.hypot(y)))
                });
            let turn = Sweep::Around {
                about,
                stretch: 2.0,
            };
            let Some(Sweep::Around { about, stretch }) = turn.under(&map) else {
                panic!("a turn under {map:?} is bounded");
            };
            assert_eq!(about, there, "{map:?}");
            let expected = 2.0 * longest / shortest;
            assert!(
                (stretch - expected).abs() < 1e-6 * expected,
                "{map:?}: {stretch}, not {expected}"
            );
        }
        let high = Point::new(0.0, 1e200);
        let tall = Matrix4::scaling(1.0, 1e200, 1.0);
        assert_eq!(Sweep::Toward(high).under(&tall), None);
        let mut perspective = Matrix4::IDENTITY;
        perspective.m[3] = 0.001;
        assert_eq!(Sweep::Toward(Point::ZERO).under(&perspective), None);
    }

    /// A tracked layer's sweep is told from where the layer rests: its offsets reach every place
    /// of the slide from there, and a turn is told from the base alone.
    #[test]
    fn a_tracked_layer_sweeps_from_its_rest() {
        let slide = |from, to| {
            let track = CubicBezierTrack::try_new(
                CubicBezier::LINEAR,
                TrackTime::from_nanos(0),
                Duration::from_millis(100),
                from,
                to,
            );
            MotionTrack::from(track.expect("a curve track"))
        };
        let base = Matrix4::translation(5.0, 6.0, 0.0);
        let layer = TransformLayer::tracked(
            base,
            TransformTrack::translation(slide(10.0, 50.0), slide(-30.0, -5.0)),
        );
        let rest = layer.transform().as_translation().expect("a slide");
        let ends = [0, 100_000_000].map(|nanos| {
            let at = TrackTime::from_nanos(nanos);
            let (x, y) = layer.sample(at).0.as_translation().expect("a slide");
            (x - rest.0, y - rest.1)
        });
        assert_eq!(
            layer.swept(),
            Some((
                Sweep::Offsets(Rect::from_ltrb(ends[0].0, ends[0].1, ends[1].0, ends[1].1)),
                None
            ))
        );

        let about = Point::new(3.0, 4.0);
        let turning = TransformTrack::rotation(slide(0.5, 1.0), about);
        let around = Sweep::Around {
            about,
            stretch: 1.0,
        };
        assert_eq!(
            TransformLayer::tracked(base, turning).swept(),
            Some((around, Some(base)))
        );
    }
}
