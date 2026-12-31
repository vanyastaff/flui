//! The way a map goes from one place to another that it is told to show.
//!
//! A straight way between two far places is a smear: at the zoom of a street the whole country goes
//! by. The way that seems shortest goes out until both ends are near, along, and in again. Which
//! one that is was worked out by Jarke J. van Wijk and Wim A. A. Nuij, "Smooth and Efficient
//! Zooming and Panning", 2003; the names of the values are the paper's.

use std::time::Duration;

use flui_sdk::geometry::Size;

use crate::camera::{MapCamera, Zoom};
use crate::geo::World;

/// How much is zoomed for the way along: the value people liked in the paper's trial.
const RHO: f64 = 1.42;

/// How many screens a map goes a second, a doubling of the zoom counted by [`RHO`].
const SPEED: f64 = 1.8;

const SHORTEST: Duration = Duration::from_millis(250);
const LONGEST: Duration = Duration::from_millis(2500);

/// A way between two cameras.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Flight {
    from: MapCamera,
    to: MapCamera,
    /// From one centre to the other, the shorter way round the earth, in worlds.
    along: (f64, f64),
    /// How much of the world the view shows across, at the beginning.
    w0: f64,
    /// The length of the way, in screens.
    length: f64,
    course: Course,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Course {
    /// The centre stays: in, or out.
    Straight {
        /// 1 for out, -1 for in.
        sign: f64,
    },
    Arc {
        r0: f64,
        /// From one centre to the other.
        u1: f64,
    },
}

impl Flight {
    pub(crate) fn new(from: MapCamera, to: MapCamera, view: Size<f64>) -> Self {
        let across = view.width.max(view.height).max(1.0);
        let (w0, w1) = (across / from.zoom().side(), across / to.zoom().side());
        let start = from.world_centre();
        let end = to.world_centre().beside(start.x);
        let along = (end.x - start.x, end.y - start.y);
        let u1 = along.0.hypot(along.1);
        // Less than a hundredth of a point is no way, and would divide by nothing.
        let (length, course) = if u1 * from.zoom().side().min(to.zoom().side()) < 0.01 {
            let zoomed = (w1 / w0).ln();
            let course = Course::Straight {
                sign: zoomed.signum(),
            };
            (zoomed.abs() / RHO, course)
        } else {
            let (rho2, rho4) = (RHO * RHO, RHO.powi(4));
            let r = |w: f64, sign: f64| {
                let b = (w1 * w1 - w0 * w0 + sign * rho4 * u1 * u1) / (2.0 * w * rho2 * u1);
                -b.asinh()
            };
            let (r0, r1) = (r(w0, 1.0), r(w1, -1.0));
            ((r1 - r0) / RHO, Course::Arc { r0, u1 })
        };
        Self {
            from,
            to,
            along,
            w0,
            length,
            course,
        }
    }

    /// How long it takes. Nothing, where there is no way to go.
    pub(crate) fn lasts(&self) -> Duration {
        let turn = self.turn().abs() / 180.0;
        let screens = self.length.max(turn);
        if screens.is_nan() || screens <= 1e-6 {
            return Duration::ZERO;
        }
        Duration::try_from_secs_f64(screens / SPEED)
            .unwrap_or(LONGEST)
            .clamp(SHORTEST, LONGEST)
    }

    /// The camera after the share `time` of it, from 0 to 1.
    pub(crate) fn at(&self, time: f64) -> MapCamera {
        if time >= 1.0 {
            return self.to;
        }
        // Begins and ends slowly.
        let eased = time.max(0.0).powi(2) * 2.0_f64.mul_add(-time.max(0.0), 3.0);
        let s = eased * self.length;
        let (w, gone) = match self.course {
            Course::Straight { sign } => (self.w0 * (sign * RHO * s).exp(), eased),
            Course::Arc { r0, u1 } => {
                let r = RHO.mul_add(s, r0);
                let u = self.w0 / (RHO * RHO) * r0.cosh().mul_add(r.tanh(), -r0.sinh());
                (self.w0 * r0.cosh() / r.cosh(), (u / u1).clamp(0.0, 1.0))
            }
        };
        // The zoom that shows so much more of the world than the one at the beginning.
        let zoom = Zoom::new(self.from.zoom().get() - (w / self.w0).log2());
        let start = self.from.world_centre();
        MapCamera::centred_on(
            World {
                x: self.along.0.mul_add(gone, start.x),
                y: self.along.1.mul_add(gone, start.y),
            },
            zoom,
            self.turn().mul_add(eased, self.from.bearing()),
        )
    }

    /// How much the map turns, the shorter way round, in degrees.
    fn turn(&self) -> f64 {
        (self.to.bearing() - self.from.bearing() + 180.0).rem_euclid(360.0) - 180.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geo::GeoPoint;

    const VIEW: Size<f64> = Size::new(800.0, 600.0);

    fn at(latitude: f64, longitude: f64, zoom: f64) -> MapCamera {
        let place = GeoPoint::try_new(latitude, longitude).expect("a place");
        MapCamera::at(place, Zoom::new(zoom))
    }

    fn near(a: MapCamera, b: MapCamera) -> bool {
        let side = b.zoom().side();
        let (a_at, b_at) = (
            a.world_centre(),
            b.world_centre().beside(a.world_centre().x),
        );
        (a_at.x - b_at.x).hypot(a_at.y - b_at.y) * side < 0.5
            && (a.zoom().get() - b.zoom().get()).abs() < 1e-3
            && (a.bearing() - b.bearing()).abs() < 1e-2
    }

    #[test]
    fn a_flight_begins_and_ends_where_it_was_told_to() {
        for (from, to) in [
            (at(48.86, 2.35, 12.0), at(-33.87, 151.21, 14.5)),
            (at(48.86, 2.35, 18.0), at(48.8601, 2.3502, 18.0)),
            (at(10.0, 179.9, 6.0), at(12.0, -179.9, 4.0).facing(350.0)),
            (at(48.86, 2.35, 3.0), at(48.86, 2.35, 17.0)),
            (at(48.86, 2.35, 9.0).facing(80.0), at(48.86, 2.35, 9.0)),
        ] {
            let flight = Flight::new(from, to, VIEW);
            assert!(near(flight.at(0.0), from), "{:?}", flight.at(0.0));
            assert_eq!(flight.at(1.0), to);
            let last = flight.at(1.0 - 1e-6);
            assert!(near(last, to), "{last:?} is not beside {to:?}");
            assert!(flight.lasts() >= SHORTEST && flight.lasts() <= LONGEST);
        }
    }

    #[test]
    fn a_far_place_is_reached_from_afar_and_a_near_one_along_the_ground() {
        let paris = at(48.86, 2.35, 12.0);
        let farthest_out = |to: MapCamera| {
            let flight = Flight::new(paris, to, VIEW);
            (0..=100)
                .map(|step| flight.at(f64::from(step) / 100.0).zoom().get())
                .fold(f64::INFINITY, f64::min)
        };
        // Both ends are in the view there: they are half a world of 256 points apart.
        let out = farthest_out(at(-33.87, 151.21, 12.0));
        assert!((2.5..3.0).contains(&out), "{out}");
        assert!(farthest_out(at(48.87, 2.36, 12.0)) > 11.5);
    }

    #[test]
    fn it_goes_the_shorter_way_round() {
        let flight = Flight::new(at(0.0, 170.0, 4.0), at(0.0, -170.0, 4.0), VIEW);
        let middle = flight.at(0.5).centre().longitude();
        assert!(middle.abs() > 179.0, "{middle}");
        let turned = Flight::new(
            at(0.0, 0.0, 4.0).facing(350.0),
            at(0.0, 0.0, 4.0).facing(10.0),
            VIEW,
        );
        let up = turned.at(0.5).bearing();
        assert!(!(1.0..=359.0).contains(&up), "{up}");
    }

    #[test]
    fn no_way_takes_no_time() {
        let here = at(48.86, 2.35, 12.0);
        assert_eq!(Flight::new(here, here, VIEW).lasts(), Duration::ZERO);
    }
}
