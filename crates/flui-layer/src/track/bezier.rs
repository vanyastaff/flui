//! A cubic Bézier easing over a fixed duration (ADR-0439 §1), with the velocity it takes over
//! from the track it replaces.

use std::time::Duration;

use super::{TrackError, TrackSample, TrackTime};

/// How close the curve's `x` is brought to the time asked for: below what an `f64` progress
/// in `0.0..=1.0` can show on any display.
const SOLVE_TOLERANCE: f64 = 1e-13;

/// Below this slope of `x` over the parameter, Newton's step is not taken and the curve's
/// tangent reads as vertical.
const FLAT_SLOPE: f64 = 1e-9;

/// A cubic Bézier easing curve from `(0, 0)` to `(1, 1)` through two control points, the CSS
/// `cubic-bezier()` function. Both control points lie at `x` in `0.0..=1.0`, so the curve has
/// one value at each time.
///
/// ```rust
/// use flui_layer::CubicBezier;
///
/// assert!((CubicBezier::LINEAR.ease(0.25).value - 0.25).abs() < 1e-12);
/// assert!(CubicBezier::EASE_IN_OUT.ease(0.25).value < 0.25);
/// assert!(CubicBezier::try_new(1.5, 0.0, 0.5, 1.0).is_err());
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CubicBezier {
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
}

impl CubicBezier {
    /// Progress equal to time.
    pub const LINEAR: Self = Self {
        x1: 0.0,
        y1: 0.0,
        x2: 1.0,
        y2: 1.0,
    };

    /// CSS `ease`: a quick start and a long finish.
    pub const EASE: Self = Self {
        x1: 0.25,
        y1: 0.1,
        x2: 0.25,
        y2: 1.0,
    };

    /// CSS `ease-in-out`: slow at both ends.
    pub const EASE_IN_OUT: Self = Self {
        x1: 0.42,
        y1: 0.0,
        x2: 0.58,
        y2: 1.0,
    };

    /// The curve through control points `(x1, y1)` and `(x2, y2)`.
    ///
    /// # Errors
    /// [`TrackError::NonFinite`] for a coordinate that is not finite and
    /// [`TrackError::CurveControls`] for an `x` outside `0.0..=1.0`.
    pub fn try_new(x1: f64, y1: f64, x2: f64, y2: f64) -> Result<Self, TrackError> {
        if !(x1.is_finite() && y1.is_finite() && x2.is_finite() && y2.is_finite()) {
            return Err(TrackError::NonFinite);
        }
        if !((0.0..=1.0).contains(&x1) && (0.0..=1.0).contains(&x2)) {
            return Err(TrackError::CurveControls);
        }
        Ok(Self { x1, y1, x2, y2 })
    }

    /// The progress at `time`, a fraction of the duration clamped to `0.0..=1.0`, and its
    /// slope over that fraction. Where the curve's tangent is vertical the slope reads zero.
    #[must_use]
    pub fn ease(self, time: f64) -> TrackSample {
        let time = if time.is_nan() {
            0.0
        } else {
            time.clamp(0.0, 1.0)
        };
        let parameter = self.parameter_at(time);
        let (_, run, run_bend) = cubic(self.x1, self.x2, parameter);
        let (value, rise, rise_bend) = cubic(self.y1, self.y2, parameter);
        let velocity = if run >= FLAT_SLOPE {
            rise / run
        } else if rise.abs() < FLAT_SLOPE && run_bend.abs() >= FLAT_SLOPE {
            // Both coordinates stand still over the parameter (a control point on its end
            // point, as in `0, 0, 1, 1`): the tangent is the ratio of their second slopes.
            rise_bend / run_bend
        } else {
            0.0
        };
        TrackSample { value, velocity }
    }

    /// The least and the greatest progress over the whole curve.
    fn extent(self) -> (f64, f64) {
        // The slope of the progress over the parameter is `3a s² + 2b s + c`.
        let c = 3.0 * self.y1;
        let b = 3.0 * (self.y2 - self.y1) - c;
        let a = 1.0 - c - b;
        let (square, half, constant) = (3.0 * a, b, c);
        let inside = half * half - square * constant;
        if !inside.is_finite() {
            // Control points past the squares' range: the curve stays within their hull.
            return (self.y1.min(self.y2).min(0.0), self.y1.max(self.y2).max(1.0));
        }
        let root = inside.max(0.0).sqrt();
        // Both roots without a difference of near equals, a slope of the first degree included.
        let far = -(half + root.copysign(half));
        [far / square, constant / far]
            .into_iter()
            .filter(|turn| (0.0..=1.0).contains(turn))
            .fold((0.0, 1.0), |(least, greatest): (f64, f64), turn| {
                let (value, _, _) = cubic(self.y1, self.y2, turn);
                (least.min(value), greatest.max(value))
            })
    }

    /// The shares of the time its four controls lie at.
    pub(super) const fn times(self) -> [f64; 4] {
        [0.0, self.x1, self.x2, 1.0]
    }

    /// The values at its four controls on the way from `from` to `to`.
    pub(super) fn values_between(self, from: f64, to: f64) -> [f64; 4] {
        let span = to - from;
        [from, from + span * self.y1, from + span * self.y2, to]
    }

    /// The curve parameter whose `x` is `time`: Newton's method from `time`, which converges
    /// in a few steps where `x` has slope, and bisection where a step would leave `0.0..=1.0`
    /// or the slope is flat. `x` never falls, so bisection always closes in.
    pub(super) fn parameter_at(self, time: f64) -> f64 {
        let mut parameter = time;
        for _ in 0..8 {
            let (x, slope, _) = cubic(self.x1, self.x2, parameter);
            let error = x - time;
            if error.abs() < SOLVE_TOLERANCE {
                return parameter;
            }
            if slope < FLAT_SLOPE {
                break;
            }
            let next = parameter - error / slope;
            if !(0.0..=1.0).contains(&next) {
                break;
            }
            parameter = next;
        }
        let (mut low, mut high) = (0.0_f64, 1.0_f64);
        parameter = time;
        for _ in 0..64 {
            let (x, _, _) = cubic(self.x1, self.x2, parameter);
            if (x - time).abs() < SOLVE_TOLERANCE {
                break;
            }
            if x < time {
                low = parameter;
            } else {
                high = parameter;
            }
            parameter = f64::midpoint(low, high);
        }
        parameter
    }
}

/// One coordinate of the curve with control values `p1` and `p2` at `parameter`, with its
/// first and second slopes over the parameter.
fn cubic(p1: f64, p2: f64, parameter: f64) -> (f64, f64, f64) {
    let c = 3.0 * p1;
    let b = 3.0 * (p2 - p1) - c;
    let a = 1.0 - c - b;
    (
        ((a * parameter + b) * parameter + c) * parameter,
        (3.0 * a * parameter + 2.0 * b) * parameter + c,
        6.0 * a * parameter + 2.0 * b,
    )
}

/// The value at `parameter` of the curve with these four control values.
pub(super) fn cubic_through([start, first, second, end]: [f64; 4], parameter: f64) -> f64 {
    let left = 1.0 - parameter;
    // As steps from the start: a curve whose controls are alike stays at them to the last bit.
    start
        + 3.0 * left * left * parameter * (first - start)
        + 3.0 * left * parameter * parameter * (second - start)
        + parameter * parameter * parameter * (end - start)
}

/// A value eased along a [`CubicBezier`] from a time, over a duration (ADR-0439 §1).
///
/// A track that goes on from another ([`try_continuing_from`](Self::try_continuing_from))
/// starts at that one's velocity and arrives with none, whatever slopes the curve has at its
/// ends. Two terms over the fraction `u` of the duration `d` bend the curve for it:
/// `carry · d · u (1 - u)²`, which changes the velocity at the start alone, and
/// `arrival · u² (1 - u)`, which changes it at the end alone. Both are zero at both ends, so
/// the track still arrives at its resting value on time.
#[derive(Debug, Clone, Copy)]
pub struct CubicBezierTrack {
    curve: CubicBezier,
    start: TrackTime,
    duration: Duration,
    from: f64,
    to: f64,
    /// The velocity at the start beyond the curve's own, per second.
    carry: f64,
    /// The curve's own slope over the fraction of the duration at the end, in units of the
    /// value, where the track arrives with no velocity; zero where it arrives with the curve's.
    arrival: f64,
    /// Cached `start.saturating_add(duration)`.
    settles_at: TrackTime,
    /// Cached `duration.as_secs_f64()`.
    duration_secs: f64,
    /// Cached `1.0 / duration_secs`.
    inv_duration_secs: f64,
}

impl PartialEq for CubicBezierTrack {
    fn eq(&self, other: &Self) -> bool {
        self.curve == other.curve
            && self.start == other.start
            && self.duration == other.duration
            && self.from == other.from
            && self.to == other.to
            && self.carry == other.carry
            && self.arrival == other.arrival
    }
}

impl CubicBezierTrack {
    /// A value eased along `curve` from `from` at `start` to `to`, `duration` later.
    ///
    /// # Errors
    /// [`TrackError::NonFinite`] for a value that is not finite, [`TrackError::Duration`] for
    /// no duration, and [`TrackError::NeverRests`] for an end past the end of the timeline.
    pub fn try_new(
        curve: CubicBezier,
        start: TrackTime,
        duration: Duration,
        from: f64,
        to: f64,
    ) -> Result<Self, TrackError> {
        if !(from.is_finite() && to.is_finite() && (to - from).is_finite()) {
            return Err(TrackError::NonFinite);
        }
        if duration.is_zero() {
            return Err(TrackError::Duration);
        }
        let settles_at = start.saturating_add(duration);
        if settles_at == TrackTime::REST {
            return Err(TrackError::NeverRests);
        }
        let duration_secs = duration.as_secs_f64();
        Ok(Self {
            curve,
            start,
            duration,
            from,
            to,
            carry: 0.0,
            arrival: 0.0,
            settles_at,
            duration_secs,
            inv_duration_secs: 1.0 / duration_secs,
        })
    }

    /// A value eased along `curve` to `to` that starts at `start` from `from`, its velocity
    /// included, and arrives with no velocity: how a track goes on from the one it replaces,
    /// and how a value at rest leaves for another one. A curve whose ends are flat moves a
    /// value at rest as [`try_new`](Self::try_new) does.
    ///
    /// # Errors
    /// As [`try_new`](Self::try_new).
    pub fn try_continuing_from(
        curve: CubicBezier,
        start: TrackTime,
        duration: Duration,
        from: TrackSample,
        to: f64,
    ) -> Result<Self, TrackError> {
        if !from.velocity.is_finite() {
            return Err(TrackError::NonFinite);
        }
        let mut track = Self::try_new(curve, start, duration, from.value, to)?;
        let seconds = duration.as_secs_f64();
        let own = (to - from.value) * curve.ease(0.0).velocity / seconds;
        track.carry = from.velocity - own;
        track.arrival = (to - from.value) * curve.ease(1.0).velocity;
        if !((track.carry * seconds).is_finite() && track.arrival.is_finite()) {
            return Err(TrackError::NonFinite);
        }
        Ok(track)
    }

    /// This track's curve and duration, from `from` at `start` toward `to`.
    pub(super) fn try_continuing(
        &self,
        start: TrackTime,
        from: TrackSample,
        to: f64,
    ) -> Result<Self, TrackError> {
        Self::try_continuing_from(self.curve, start, self.duration, from, to)
    }

    /// This track with its values and its velocities multiplied by `factor`.
    pub(super) fn try_scaled(&self, factor: f64) -> Result<Self, TrackError> {
        let mut track = Self::try_new(
            self.curve,
            self.start,
            self.duration,
            self.from * factor,
            self.to * factor,
        )?;
        track.carry = self.carry * factor;
        track.arrival = self.arrival * factor;
        let bent = track.carry * self.duration.as_secs_f64();
        if !(track.carry.is_finite() && bent.is_finite() && track.arrival.is_finite()) {
            return Err(TrackError::NonFinite);
        }
        Ok(track)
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
        let seconds = self.duration_secs;
        let inv_seconds = self.inv_duration_secs;
        let fraction = at.seconds_since(self.start) * inv_seconds;
        let eased = self.curve.ease(fraction);
        let left = 1.0 - fraction;
        let span = self.to - self.from;
        TrackSample {
            value: self.from
                + span * eased.value
                + self.carry * seconds * fraction * left * left
                + self.arrival * fraction * fraction * left,
            velocity: span * eased.velocity * inv_seconds
                + self.carry * left * (1.0 - 3.0 * fraction)
                + self.arrival * fraction * (2.0 - 3.0 * fraction) * inv_seconds,
        }
    }

    /// A least and a greatest value of the whole motion: the curve's own, each moved by the most
    /// the velocity taken over and the one given up at the end add on that side.
    #[must_use]
    pub fn extent(&self) -> (f64, f64) {
        /// The greatest of `u (1 - u)²` over `0.0..=1.0`, at a third, and of `u² (1 - u)`,
        /// at two thirds.
        const BENT: f64 = 4.0 / 27.0;
        let (least, greatest) = self.curve.extent();
        let span = self.to - self.from;
        let (one, other) = (self.from + span * least, self.from + span * greatest);
        let carried = self.carry * self.duration_secs * BENT;
        let arriving = self.arrival * BENT;
        (
            one.min(other).min(self.to) + carried.min(0.0) + arriving.min(0.0),
            one.max(other).max(self.to) + carried.max(0.0) + arriving.max(0.0),
        )
    }

    /// When the track arrives: its start plus its duration.
    #[must_use]
    pub const fn settles_at(&self) -> TrackTime {
        self.settles_at
    }

    /// The value the track arrives at.
    #[must_use]
    pub const fn rest(&self) -> f64 {
        self.to
    }

    /// When the track starts.
    #[must_use]
    pub const fn start(&self) -> TrackTime {
        self.start
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn try_new_rejects_overflowing_span() {
        let res = CubicBezierTrack::try_new(
            CubicBezier::LINEAR,
            TrackTime::ZERO,
            Duration::from_secs(1),
            -1e308,
            1e308,
        );
        assert_eq!(res.unwrap_err(), TrackError::NonFinite);
    }

    #[test]
    fn try_continuing_from_rejects_overflowing_carry_velocity() {
        let res = CubicBezierTrack::try_continuing_from(
            CubicBezier::LINEAR,
            TrackTime::ZERO,
            Duration::from_nanos(1),
            TrackSample {
                value: 0.0,
                velocity: 0.0,
            },
            1e305,
        );
        assert_eq!(res.unwrap_err(), TrackError::NonFinite);
    }
}
