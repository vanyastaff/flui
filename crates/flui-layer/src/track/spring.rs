//! A damped spring's exact response (ADR-0439 §1): the closed form of
//! `m x'' + c x' + k x = 0` for the under-damped, critically damped and over-damped cases.

use std::time::Duration;

use super::{TrackError, TrackSample, TrackTime};

/// How far `damping_ratio² - 1` may lie from zero for the spring to count as critically
/// damped. Inside the band the other two closed forms divide by a frequency near zero.
const CRITICAL_BAND: f64 = 1e-10;

/// A spring: a mass on a damped linear spring. Its damping is positive, so every motion on it
/// comes to rest.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spring {
    mass: f64,
    stiffness: f64,
    damping: f64,
}

impl Spring {
    /// A spring of `mass`, `stiffness` and `damping`, each positive and finite.
    ///
    /// # Errors
    /// [`TrackError::SpringParameters`] for a parameter that is not.
    pub fn try_new(mass: f64, stiffness: f64, damping: f64) -> Result<Self, TrackError> {
        let positive = |value: f64| value.is_finite() && value > 0.0;
        if !(positive(mass) && positive(stiffness) && positive(damping)) {
            return Err(TrackError::SpringParameters);
        }
        Ok(Self {
            mass,
            stiffness,
            damping,
        })
    }

    /// A spring of `mass` and `stiffness` damped at `ratio` of its critical damping: below 1 it
    /// overshoots, at 1 it reaches rest fastest without overshoot.
    ///
    /// # Errors
    /// [`TrackError::SpringParameters`] for a parameter that is not positive and finite.
    pub fn try_with_damping_ratio(
        mass: f64,
        stiffness: f64,
        ratio: f64,
    ) -> Result<Self, TrackError> {
        Self::try_new(mass, stiffness, ratio * 2.0 * (mass * stiffness).sqrt())
    }

    /// The motion of a displacement `x0` released at velocity `v0`.
    fn response(self, x0: f64, v0: f64) -> Response {
        let omega = (self.stiffness / self.mass).sqrt();
        let ratio = self.damping / (2.0 * (self.stiffness * self.mass).sqrt());
        let discriminant = ratio * ratio - 1.0;
        if discriminant.abs() < CRITICAL_BAND {
            Response::Critical {
                omega,
                a: x0,
                b: v0 + omega * x0,
            }
        } else if discriminant < 0.0 {
            let decay = ratio * omega;
            let damped = omega * (-discriminant).sqrt();
            Response::Under {
                decay,
                omega: damped,
                a: x0,
                b: (v0 + decay * x0) / damped,
            }
        } else {
            let root = discriminant.sqrt();
            let r1 = -omega * (ratio - root);
            let r2 = -omega * (ratio + root);
            let c2 = (v0 - r1 * x0) / (r2 - r1);
            Response::Over {
                r1,
                r2,
                c1: x0 - c2,
                c2,
            }
        }
    }
}

/// The closed form of one released displacement.
#[derive(Debug, Clone, Copy)]
enum Response {
    /// `e^(-decay t) (a cos(omega t) + b sin(omega t))`.
    Under {
        decay: f64,
        omega: f64,
        a: f64,
        b: f64,
    },
    /// `(a + b t) e^(-omega t)`.
    Critical { omega: f64, a: f64, b: f64 },
    /// `c1 e^(r1 t) + c2 e^(r2 t)`, with `r2 < r1 < 0`.
    Over { r1: f64, r2: f64, c1: f64, c2: f64 },
}

impl Response {
    /// The displacement and its velocity `t` seconds after the release.
    fn at(self, t: f64) -> (f64, f64) {
        match self {
            Self::Under { decay, omega, a, b } => {
                let envelope = (-decay * t).exp();
                let (sin, cos) = (omega * t).sin_cos();
                (
                    envelope * (a * cos + b * sin),
                    envelope * ((b * omega - decay * a) * cos - (a * omega + decay * b) * sin),
                )
            }
            Self::Critical { omega, a, b } => {
                let envelope = (-omega * t).exp();
                let reach = a + b * t;
                (envelope * reach, envelope * (b - omega * reach))
            }
            Self::Over { r1, r2, c1, c2 } => {
                let (first, second) = (c1 * (r1 * t).exp(), c2 * (r2 * t).exp());
                (first + second, r1 * first + r2 * second)
            }
        }
    }

    /// The times at which the displacement turns: the first after the release, and the one after
    /// it where the spring swings through its rest. A later turn of a swing lies between those
    /// two, since its envelope only falls.
    fn turns(self) -> [Option<f64>; 2] {
        let after_release = |t: f64| (t.is_finite() && t > 0.0).then_some(t);
        match self {
            Self::Under { decay, omega, a, b } => {
                // The velocity is `e^(-decay t) (p cos(omega t) - q sin(omega t))`.
                let (p, q) = (b * omega - decay * a, a * omega + decay * b);
                let first = p.atan2(q).rem_euclid(std::f64::consts::PI) / omega;
                [
                    after_release(first),
                    after_release(first + std::f64::consts::PI / omega),
                ]
            }
            Self::Critical { omega, a, b } => [after_release(1.0 / omega - a / b), None],
            Self::Over { r1, r2, c1, c2 } => {
                let turn = (-(r2 * c2) / (r1 * c1)).ln() / (r1 - r2);
                [after_release(turn), None]
            }
        }
    }

    /// The first time, in seconds, from which the displacement stays within `rest` of zero:
    /// where a bound of its magnitude that only falls crosses `rest`, so the answer is never
    /// early.
    fn rest_seconds(self, rest: f64) -> f64 {
        match self {
            Self::Under { decay, a, b, .. } => {
                let amplitude = a.hypot(b);
                if amplitude <= rest {
                    0.0
                } else {
                    (amplitude / rest).ln() / decay
                }
            }
            Self::Critical { omega, a, b } => {
                let (a, b) = (a.abs(), b.abs());
                // The bound `(a + b t) e^(-omega t)` rises until here, then only falls.
                let peak = if b > 0.0 {
                    (1.0 / omega - a / b).max(0.0)
                } else {
                    0.0
                };
                first_at_or_under(
                    |t| (a + b * t) * (-omega * t).exp(),
                    peak,
                    1.0 / omega,
                    rest,
                )
            }
            Self::Over { r1, r2, c1, c2 } => first_at_or_under(
                |t| c1.abs() * (r1 * t).exp() + c2.abs() * (r2 * t).exp(),
                0.0,
                -1.0 / r1,
                rest,
            ),
        }
    }
}

/// Where `bound`, which only falls from `from` on, first is at or under `rest`; zero when it
/// is there already, and infinite when it is not within 2^64 steps of `step`. No allocation,
/// at most 128 evaluations.
fn first_at_or_under(bound: impl Fn(f64) -> f64, from: f64, step: f64, rest: f64) -> f64 {
    if bound(from) <= rest {
        // The bound's highest point is within the rest distance: the motion never leaves it.
        return 0.0;
    }
    let mut span = step;
    let mut doublings = 0_u32;
    while bound(from + span) > rest {
        span *= 2.0;
        doublings += 1;
        if doublings > 64 || !span.is_finite() {
            return f64::INFINITY;
        }
    }
    let (mut over, mut under) = (from, from + span);
    for _ in 0..64 {
        let middle = f64::midpoint(over, under);
        if bound(middle) > rest {
            over = middle;
        } else {
            under = middle;
        }
    }
    under
}

/// A value on a [`Spring`], released at a time (ADR-0439 §1).
///
/// The track holds the value it comes to rest at from [`settles_at`](Self::settles_at) on:
/// the first time from which the spring stays within the track's rest distance of it. The
/// step there is at most that distance, which its stater chooses below what the display shows
/// (half a device pixel for a length, ADR-0415).
#[derive(Debug, Clone, Copy)]
pub struct SpringTrack {
    spring: Spring,
    start: TrackTime,
    from: f64,
    velocity: f64,
    to: f64,
    rest_distance: f64,
    /// From `start` until the value holds `to`.
    settle: Duration,
    /// Cached closed-form response for `(from - to, velocity)`.
    response: Response,
    /// Cached `start.saturating_add(settle)`.
    settles_at: TrackTime,
}

impl PartialEq for SpringTrack {
    fn eq(&self, other: &Self) -> bool {
        self.spring == other.spring
            && self.start == other.start
            && self.from == other.from
            && self.velocity == other.velocity
            && self.to == other.to
            && self.rest_distance == other.rest_distance
            && self.settle == other.settle
    }
}

impl SpringTrack {
    /// A value released from `from` with no velocity at `start`, pulled to `to`, at rest
    /// within `rest_distance` of it.
    ///
    /// # Errors
    /// [`TrackError::NonFinite`] for a value that is not finite,
    /// [`TrackError::RestDistance`] for a rest distance that is not positive, and
    /// [`TrackError::NeverRests`] when the spring rests past the end of the timeline.
    pub fn try_new(
        spring: Spring,
        start: TrackTime,
        from: f64,
        to: f64,
        rest_distance: f64,
    ) -> Result<Self, TrackError> {
        Self::try_released(spring, start, TrackSample::resting(from), to, rest_distance)
    }

    /// A value released at `start` from `from`, its velocity included, pulled to `to`: how a
    /// track goes on from the one it replaces.
    ///
    /// # Errors
    /// As [`try_new`](Self::try_new).
    pub fn try_released(
        spring: Spring,
        start: TrackTime,
        from: TrackSample,
        to: f64,
        rest_distance: f64,
    ) -> Result<Self, TrackError> {
        if !(from.is_finite() && to.is_finite()) {
            return Err(TrackError::NonFinite);
        }
        if !(rest_distance.is_finite() && rest_distance > 0.0) {
            return Err(TrackError::RestDistance);
        }
        let response = spring.response(from.value - to, from.velocity);
        let seconds = response.rest_seconds(rest_distance);
        let settle = Duration::try_from_secs_f64(seconds).map_err(|_| TrackError::NeverRests)?;
        let settles_at = start.saturating_add(settle);
        if settles_at == TrackTime::REST {
            return Err(TrackError::NeverRests);
        }
        Ok(Self {
            spring,
            start,
            from: from.value,
            velocity: from.velocity,
            to,
            rest_distance,
            settle,
            response,
            settles_at,
        })
    }

    /// This track's spring and rest distance, released at `start` from `from` toward `to`.
    pub(super) fn try_continuing(
        &self,
        start: TrackTime,
        from: TrackSample,
        to: f64,
    ) -> Result<Self, TrackError> {
        Self::try_released(self.spring, start, from, to, self.rest_distance)
    }

    /// This track's motion with its values and velocity multiplied by `factor`, at rest within
    /// `rest_distance`.
    pub(super) fn try_scaled(&self, factor: f64, rest_distance: f64) -> Result<Self, TrackError> {
        Self::try_released(
            self.spring,
            self.start,
            TrackSample {
                value: self.from * factor,
                velocity: self.velocity * factor,
            },
            self.to * factor,
            rest_distance,
        )
    }

    /// The value and its velocity at `at`.
    #[must_use]
    pub fn evaluate(&self, at: TrackTime) -> TrackSample {
        if at >= self.settles_at {
            return TrackSample::resting(self.to);
        }
        if at < self.start {
            return TrackSample::resting(self.from);
        }
        let (displacement, velocity) = self.response.at(at.seconds_since(self.start));
        TrackSample {
            value: self.to + displacement,
            velocity,
        }
    }

    /// The least and the greatest value of the whole motion, from its release to its rest.
    #[must_use]
    pub fn extent(&self) -> (f64, f64) {
        let response = self.response;
        let ends = (self.from.min(self.to), self.from.max(self.to));
        response
            .turns()
            .into_iter()
            .flatten()
            .fold(ends, |(least, greatest), turn| {
                let value = self.to + response.at(turn).0;
                (least.min(value), greatest.max(value))
            })
    }

    /// The first time from which the track holds its resting value.
    #[must_use]
    pub const fn settles_at(&self) -> TrackTime {
        self.settles_at
    }

    /// The value the track comes to rest at.
    #[must_use]
    pub const fn rest(&self) -> f64 {
        self.to
    }

    /// When the value is released.
    #[must_use]
    pub const fn start(&self) -> TrackTime {
        self.start
    }
}
