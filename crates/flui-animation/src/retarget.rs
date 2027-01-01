//! Retargeting: a new motion that starts from the value and velocity of the
//! old one.
//!
//! [`MotionSpec`] says how a value moves toward a target. A *segment* is one
//! stretch of that motion, from the instant it was (re)targeted to the next
//! retarget or rest. Every segment starts from the position `x0` and velocity
//! `v0` the previous segment had at the seam, so the motion is continuous in
//! value and velocity (C⁰ and C¹) however often it is interrupted.
//!
//! - A **spring** segment is the damped spring from `(x0, v0)` toward the
//!   target until its rest start, the first moment after which it stays
//!   within its rest distance and speed. A cubic Hermite transition carries that
//!   position and velocity to the exact target at rest. Its duration is at
//!   most one inverse natural frequency, shortened when needed to keep the
//!   inherited displacement within the distance. No sample snaps: both joins
//!   are C¹, and for a constant device pixel ratio the finite completion time
//!   is independent of the frame that observes it. A ratio change before the
//!   transition re-plans its start from the tick that reads it
//!   ([`replan_rest`], ADR-0415 §4).
//! - A **curve** segment follows `x0 + Δ·c(τ)` over the duration, `τ = t / D`,
//!   bent by two Hermite terms, `r·D·τ(1 − τ)²` with `r = v0 − Δ·c'(0) / D`
//!   and `a·τ²(1 − τ)` with `a = Δ·c'(1)`. Both are zero at both ends; the
//!   first has derivative `r` at the start and zero at the end, the second
//!   zero at the start and `−a/D` at the end. So the segment starts with the
//!   inherited velocity, arrives exactly at `D` with zero velocity (the rest
//!   that follows is reached C¹ even for a curve such as linear whose own
//!   terminal slope is not zero), and strays from the plain curve by at most
//!   `(|r|·D + |a|)·4/27`. With no inherited excess velocity and a curve that
//!   ends flat it is the plain curve. A sample whose exact value is not
//!   representable reads as the target (value) or zero (velocity).

use std::time::Duration;

use flui_foundation::geometry::DevicePixelRatio;

use crate::curve::{Curve, SharedCurve};
use crate::motion_value::RestDistance;
use crate::simulation::{
    Simulation, SimulationError, SimulationParameter, SpringDescription, SpringSimulation,
    Tolerance,
};

/// How a value moves toward a new target.
///
/// Both modes keep the value and the velocity continuous when the target
/// changes mid-flight. Equality is by value: two specs are equal when their
/// durations and curves (by [`SharedCurve`]'s equality) or springs are.
///
/// # Examples
///
/// ```
/// use flui_animation::{SharedCurve, curves, MotionSpec, SpringDescription};
/// use std::time::Duration;
///
/// let eased = MotionSpec::Curve {
///     duration: Duration::from_millis(200),
///     curve: SharedCurve::new(curves::EASE_IN_OUT),
/// };
/// let sprung = MotionSpec::Spring(
///     SpringDescription::with_damping_ratio(1.0, 100.0, 1.0).unwrap(),
/// );
/// assert_ne!(eased, sprung);
/// ```
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum MotionSpec {
    /// Over `duration` along `curve`. A segment that starts with a velocity
    /// the curve does not have bends by a term that vanishes at both ends, so
    /// it still arrives at the target exactly after `duration`. Reversing
    /// toward where the previous segment started shortens the duration by
    /// the eased fraction already travelled (CSS Transitions, "Faster
    /// reversing of interrupted transitions"), but not below one
    /// millisecond. Every segment arrives at rest, with zero velocity.
    Curve {
        /// How long a full segment takes. Below one millisecond a segment
        /// jumps to its target.
        duration: Duration,
        /// The easing of the segment's progress.
        curve: SharedCurve,
    },
    /// A damped spring. A retarget keeps the inherited velocity.
    Spring(SpringDescription),
}

impl MotionSpec {
    /// The duration of [`MotionSpec::default`].
    pub const DEFAULT_DURATION: Duration = Duration::from_millis(200);

    /// Curve motion over `duration`, keeping this spec's easing. A spring has
    /// none to keep, so it takes the default easing.
    ///
    /// ```
    /// use flui_animation::{SharedCurve, MotionSpec, curves};
    /// use std::time::Duration;
    ///
    /// let spec = MotionSpec::default()
    ///     .curve(curves::LINEAR)
    ///     .duration(Duration::from_millis(500));
    /// assert_eq!(
    ///     spec,
    ///     MotionSpec::Curve {
    ///         duration: Duration::from_millis(500),
    ///         curve: SharedCurve::new(curves::LINEAR),
    ///     }
    /// );
    /// ```
    #[must_use]
    pub fn duration(self, duration: Duration) -> Self {
        let curve = match self {
            Self::Curve { curve, .. } => curve,
            Self::Spring(_) => SharedCurve::new(crate::curves::EASE_IN_OUT),
        };
        Self::Curve { duration, curve }
    }

    /// Curve motion eased by `curve`, keeping this spec's duration. A spring
    /// has none to keep, so it takes [`DEFAULT_DURATION`](Self::DEFAULT_DURATION).
    #[must_use]
    pub fn curve(self, curve: impl Curve + 'static) -> Self {
        let duration = match self {
            Self::Curve { duration, .. } => duration,
            Self::Spring(_) => Self::DEFAULT_DURATION,
        };
        Self::Curve {
            duration,
            curve: SharedCurve::new(curve),
        }
    }

    /// Whether a segment under this spec jumps straight to its target without
    /// ticking (a curve shorter than one millisecond).
    #[must_use]
    pub fn is_immediate(&self) -> bool {
        match self {
            Self::Curve { duration, .. } => duration.as_secs_f64() < MIN_CURVE_SECONDS,
            Self::Spring(_) => false,
        }
    }
}

/// 200 ms ease-in-out: the motion an implicit animation uses until told
/// otherwise.
impl Default for MotionSpec {
    fn default() -> Self {
        Self::Curve {
            duration: Self::DEFAULT_DURATION,
            curve: SharedCurve::new(crate::curves::EASE_IN_OUT),
        }
    }
}

/// Below this configured duration a curve segment jumps straight to its
/// target, and a reversal never shortens a segment below it: the Hermite
/// term's `r = v0 − Δ·c'(0)/D` would grow without bound as `D → 0`. The
/// remainder a curve-only change runs ([`CurveLength::Remaining`]) is not
/// floored: its span is what the interrupted segment had left to travel, so
/// `Δ/D` stays bounded by that segment's speed.
const MIN_CURVE_SECONDS: f64 = 1e-3;

/// How long a curve segment runs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum CurveLength {
    /// The configured duration times a factor clamped to `[0, 1]`: 1, or a
    /// reversal's [`Reversal::shortening`]. The scaled segment never runs
    /// below [`MIN_CURVE_SECONDS`]; a non-finite factor counts as 1.
    Scaled(f64),
    /// What is left of the interrupted segment's deadline, run as it is, so a
    /// curve-only change arrives when the interrupted segment would have
    /// (Flutter's `AnimationController.animateTo` likewise runs the remaining
    /// fraction of its duration and settles at once only when none is left).
    Remaining(Duration),
}

/// What a curve segment remembers so the next one can reverse faster (CSS
/// Transitions, "Faster reversing of interrupted transitions"): the
/// reversing-adjusted start a reversal aims at, and the factor that scaled
/// this segment's configured duration. Scalar and vector owners share it, so
/// both apply `S' = |c(τ)·S + (1 − S)|`, `D' = D·S'` identically.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reversal<V> {
    adjusted_start: V,
    shortening: f64,
}

impl<V: Copy + PartialEq> Reversal<V> {
    /// A segment from `start` that does not reverse an earlier one.
    pub const fn from_start(start: V) -> Self {
        Self {
            adjusted_start: start,
            shortening: 1.0,
        }
    }

    /// The factor that scales the configured curve duration, in `[0, 1]`.
    pub(crate) const fn shortening(&self) -> f64 {
        self.shortening
    }

    /// How long this segment of a curve motion of `duration` runs, or `None` where it jumps
    /// to its target ([`MotionSpec::is_immediate`]).
    pub fn run_length(&self, duration: Duration) -> Option<Duration> {
        let full = duration.as_secs_f64();
        (full >= MIN_CURVE_SECONDS)
            .then(|| duration.mul_f64(self.shortening.max(MIN_CURVE_SECONDS / full).min(1.0)))
    }

    /// The reversal of a segment toward `goal`, moving as `motion` says, that
    /// interrupts this one at the seam value `seam`. Only a curve segment whose
    /// goal equals the reversing-adjusted start shortens; `progress` then
    /// yields the interrupted segment's target and the eased fraction of its
    /// curve it had travelled, or `None` if it had no curve to reverse.
    /// Otherwise the segment starts afresh from the seam, and `progress`,
    /// which may call a user curve, is not called.
    ///
    /// The recorded factor is the one the segment actually runs with, after the
    /// one-millisecond floor, so a later reversal shortens the motion that ran.
    #[must_use]
    pub fn interrupt(
        self,
        seam: V,
        goal: V,
        motion: &MotionSpec,
        progress: impl FnOnce() -> Option<(V, f64)>,
    ) -> Self {
        let MotionSpec::Curve { duration, .. } = motion else {
            return Self::from_start(seam);
        };
        if goal != self.adjusted_start {
            return Self::from_start(seam);
        }
        let Some((target, eased)) = progress() else {
            return Self::from_start(seam);
        };
        let old = self.shortening;
        let requested = (eased * old + (1.0 - old)).abs().clamp(0.0, 1.0);
        Self {
            adjusted_start: target,
            shortening: effective_shortening(requested, duration.as_secs_f64()),
        }
    }
}

/// The factor a curve segment of `full` configured seconds actually runs with:
/// [`Segment::start`] ignores a non-finite factor and never runs a shortened
/// segment below [`MIN_CURVE_SECONDS`].
fn effective_shortening(requested: f64, full: f64) -> f64 {
    if !requested.is_finite() {
        1.0
    } else if full >= MIN_CURVE_SECONDS {
        requested.max(MIN_CURVE_SECONDS / full)
    } else {
        requested
    }
}

/// The eased fraction of a `duration`-second curve segment travelled after
/// `elapsed` seconds, or `None` for a segment with no duration. Calls the
/// user's curve, so owners call it outside their state borrows.
pub(crate) fn eased_progress(curve: &SharedCurve, elapsed: f64, duration: f64) -> Option<f64> {
    (duration > 0.0).then(|| curve.transform((elapsed / duration).clamp(0.0, 1.0)))
}

/// One component's motion from a seam to its target.
///
/// Time `t` is in seconds since the seam; negative or NaN `t` reads as the
/// seam itself.
#[derive(Clone, Debug)]
pub(crate) enum Segment {
    /// At rest at a value.
    Rest(f64),
    /// A spring from the seam's value and velocity.
    ///
    /// Native spring motion followed by a continuous transition to exact rest.
    /// The seam reads `x0` and `v0` exactly, and is never done.
    Spring {
        simulation: SpringSimulation,
        x0: f64,
        v0: f64,
        rest: SpringRest,
    },
    /// A curve with a Hermite velocity correction.
    Curve(CurveSegment),
}

impl Simulation for Segment {
    fn x(&self, time: f64) -> f64 {
        Self::x(self, time)
    }

    fn dx(&self, time: f64) -> f64 {
        Self::dx(self, time)
    }

    fn is_done(&self, time: f64) -> bool {
        Self::is_done(self, time)
    }
}

/// A curve segment:
/// `from + span·c(τ) + excess·duration·τ(1 − τ)² + arrival·τ²(1 − τ)`,
/// exactly `to` from `duration` on.
#[derive(Clone, Debug)]
pub(crate) struct CurveSegment {
    from: f64,
    to: f64,
    span: f64,
    /// Seconds; positive, and at least [`MIN_CURVE_SECONDS`] unless it is a
    /// [`CurveLength::Remaining`] remainder.
    duration: f64,
    /// Kept independently so a much larger natural rate cannot round it away.
    v0: f64,
    start_slope: f64,
    end_slope: f64,
    curve: SharedCurve,
}

/// The small remaining spring displacement, retired without a final snap.
#[derive(Clone, Debug)]
pub(crate) struct SpringRest {
    start: f64,
    duration: f64,
    end: f64,
    from: f64,
    target: f64,
    velocity: f64,
}

impl SpringRest {
    fn try_new(
        simulation: &SpringSimulation,
        x0: f64,
        v0: f64,
        target: f64,
    ) -> Result<Self, SimulationError> {
        let (start, duration) = simulation.rest_transition();
        Self::at(simulation, x0, v0, target, start, duration)
    }

    fn at(
        simulation: &SpringSimulation,
        x0: f64,
        v0: f64,
        target: f64,
        start: f64,
        duration: f64,
    ) -> Result<Self, SimulationError> {
        let (from, velocity) = if start == 0.0 {
            (x0, v0)
        } else {
            simulation.analytic_sample(start)
        };
        let end = start + duration;
        if !end.is_finite()
            || end <= start
            || !(velocity * duration).is_finite()
            || !(from - target).is_finite()
        {
            return Err(SimulationError::Overflow);
        }
        Ok(Self {
            start,
            duration,
            end,
            from,
            target,
            velocity,
        })
    }

    fn x(&self, t: f64) -> f64 {
        if t <= self.start {
            return self.from;
        }
        if t >= self.end {
            return self.target;
        }
        let tau = (t - self.start) / self.duration;
        let u = 1.0 - tau;
        // Factoring the remaining displacement keeps both endpoint weights
        // exact and avoids subtraction of nearly equal cubic polynomials.
        finite_or(
            self.target
                + (self.from - self.target) * u * u * (1.0 + 2.0 * tau)
                + self.velocity * self.duration * tau * u * u,
            self.target,
        )
    }

    fn dx(&self, t: f64) -> f64 {
        if t <= self.start {
            return self.velocity;
        }
        if t >= self.end {
            return 0.0;
        }
        let tau = (t - self.start) / self.duration;
        let u = 1.0 - tau;
        finite_or(
            rate(self.target - self.from, 6.0 * tau * u, self.duration)
                + self.velocity * u * (1.0 - 3.0 * tau),
            0.0,
        )
    }

    fn x_dx(&self, t: f64) -> (f64, f64) {
        if t <= self.start {
            return (self.from, self.velocity);
        }
        if t >= self.end {
            return (self.target, 0.0);
        }
        let tau = (t - self.start) / self.duration;
        let u = 1.0 - tau;
        let u2 = u * u;
        let x = finite_or(
            self.target
                + (self.from - self.target) * u2 * (1.0 + 2.0 * tau)
                + self.velocity * self.duration * tau * u2,
            self.target,
        );
        let dx = finite_or(
            rate(self.target - self.from, 6.0 * tau * u, self.duration)
                + self.velocity * u * (1.0 - 3.0 * tau),
            0.0,
        );
        (x, dx)
    }
}

impl Segment {
    pub(crate) fn matches_spring(&self, target: f64, description: SpringDescription) -> bool {
        matches!(self, Self::Spring { simulation, rest, .. }
            if rest.target == target && simulation.matches_description(description))
    }

    pub(crate) fn rest_start(&self) -> Option<f64> {
        match self {
            Self::Spring { rest, .. } => Some(rest.start),
            _ => None,
        }
    }

    pub(crate) fn rest_duration_at(&self, start: f64) -> Option<f64> {
        match self {
            Self::Spring { simulation, .. } => Some(simulation.rest_duration_at(start)),
            _ => None,
        }
    }

    pub(crate) fn synchronize_rest(
        &mut self,
        start: f64,
        duration: f64,
    ) -> Result<(), SimulationError> {
        if let Self::Spring {
            simulation,
            x0,
            v0,
            rest,
        } = self
        {
            *rest = SpringRest::at(simulation, *x0, *v0, rest.target, start, duration)?;
        }
        Ok(())
    }

    /// A curve segment's target and the eased fraction it had travelled after
    /// `t` seconds; `None` for rest and springs, which a reversal cannot shorten.
    pub(crate) fn eased_progress(&self, t: f64) -> Option<(f64, f64)> {
        match self {
            Self::Curve(curve) => eased_progress(&curve.curve, seam_time(t), curve.duration)
                .map(|eased| (curve.to, eased)),
            Self::Rest(_) | Self::Spring { .. } => None,
        }
    }

    pub(crate) fn curve_duration(&self) -> Option<Duration> {
        match self {
            Self::Rest(_) => Some(Duration::ZERO),
            Self::Curve(curve) => {
                Some(Duration::try_from_secs_f64(curve.duration).unwrap_or(Duration::MAX))
            }
            Self::Spring { .. } => None,
        }
    }

    /// The segment that starts at `x0` with velocity `v0` and moves to
    /// `target` as `motion` says.
    ///
    /// `length` says how long a curve runs; a spring ignores it. A configured
    /// curve duration below [`MIN_CURVE_SECONDS`], or no time remaining, jumps
    /// to the target. A non-finite `x0` or `target`, or a span that overflows,
    /// is refused; a non-finite `v0` counts as zero.
    pub(crate) fn start(
        x0: f64,
        v0: f64,
        target: f64,
        motion: &MotionSpec,
        length: CurveLength,
        tolerance: Tolerance,
    ) -> Result<Self, SimulationError> {
        for position in [x0, target] {
            if !position.is_finite() {
                return Err(SimulationError::NonFinite {
                    parameter: SimulationParameter::Position,
                });
            }
        }
        let span = target - x0;
        if !span.is_finite() {
            return Err(SimulationError::Overflow);
        }
        let v0 = if v0.is_finite() { v0 } else { 0.0 };
        if span == 0.0 && v0 == 0.0 {
            return Ok(Self::Rest(target));
        }
        Ok(match motion {
            MotionSpec::Spring(spring) => {
                let simulation = SpringSimulation::try_new(*spring, x0, target, v0, tolerance)?;
                let rest = SpringRest::try_new(&simulation, x0, v0, target)?;
                Self::Spring {
                    simulation,
                    x0,
                    v0,
                    rest,
                }
            }
            MotionSpec::Curve { duration, curve } => {
                let full = duration.as_secs_f64();
                if full < MIN_CURVE_SECONDS {
                    return Ok(Self::Rest(target));
                }
                let duration = match length {
                    CurveLength::Scaled(factor) => {
                        let scale = if factor.is_finite() {
                            factor.clamp(0.0, 1.0)
                        } else {
                            1.0
                        };
                        // A reversal shortens, but never below the floor: the
                        // seam's value and velocity are kept however early it
                        // reverses.
                        (full * scale).max(MIN_CURVE_SECONDS)
                    }
                    CurveLength::Remaining(remaining) => {
                        let remaining = remaining.as_secs_f64();
                        if remaining == 0.0 {
                            return Ok(Self::Rest(target));
                        }
                        remaining
                    }
                };
                let start_slope = curve.slope(0.0);
                let end_slope = curve.slope(1.0);
                if !(start_slope.is_finite() && end_slope.is_finite()) {
                    return Err(SimulationError::Overflow);
                }
                Self::Curve(CurveSegment {
                    from: x0,
                    to: target,
                    span,
                    duration,
                    v0,
                    start_slope,
                    end_slope,
                    curve: curve.clone(),
                })
            }
        })
    }

    /// The value `t` seconds after the seam.
    pub(crate) fn x(&self, t: f64) -> f64 {
        let t = seam_time(t);
        match self {
            Self::Rest(value) => *value,
            Self::Spring { x0, .. } if t == 0.0 => *x0,
            // A non-finite sample means the phase or the polynomial term
            // overflowed long after the exponential decayed to zero: the
            // spring's limit, its target.
            Self::Spring { rest, .. } if t >= rest.start => rest.x(t),
            Self::Spring { simulation, .. } => {
                finite_or(simulation.analytic_sample(t).0, simulation.x(f64::INFINITY))
            }
            Self::Curve(curve) => curve.x(t),
        }
    }

    /// The velocity `t` seconds after the seam, per second.
    pub(crate) fn dx(&self, t: f64) -> f64 {
        let t = seam_time(t);
        match self {
            Self::Rest(_) => 0.0,
            Self::Spring { v0, .. } if t == 0.0 => *v0,
            Self::Spring { rest, .. } if t >= rest.start => rest.dx(t),
            Self::Spring { simulation, .. } => finite_or(simulation.analytic_sample(t).1, 0.0),
            Self::Curve(curve) => curve.dx(t),
        }
    }

    /// Whether the segment has arrived at its exact target with zero velocity.
    pub(crate) fn is_done(&self, t: f64) -> bool {
        let t = seam_time(t);
        match self {
            Self::Rest(_) => true,
            Self::Spring { rest, .. } => t >= rest.end,
            Self::Curve(curve) => t >= curve.duration,
        }
    }

    /// Combined position, velocity, and completion sample at `t` seconds after
    /// the seam. Spring and rest segments evaluate their propagator once without
    /// invoking user code; curve segments check `current` after each curve call.
    pub(crate) fn sample(&self, t: f64, current: &dyn Fn() -> bool) -> Option<(f64, f64, bool)> {
        let t = seam_time(t);
        match self {
            Self::Rest(value) => Some((*value, 0.0, true)),
            Self::Spring { x0, v0, rest, .. } if t == 0.0 => Some((*x0, *v0, t >= rest.end)),
            Self::Spring { rest, .. } if t >= rest.start => {
                let (x, dx) = rest.x_dx(t);
                Some((x, dx, t >= rest.end))
            }
            Self::Spring {
                simulation, rest, ..
            } => {
                let (x, dx) = simulation.analytic_sample(t);
                Some((
                    finite_or(x, simulation.x(f64::INFINITY)),
                    finite_or(dx, 0.0),
                    t >= rest.end,
                ))
            }
            Self::Curve(curve) => {
                if curve.curve.is_builtin() {
                    let (x, dx) = curve.x_dx(t);
                    return Some((x, dx, t >= curve.duration));
                }
                let x = curve.x(t);
                if !current() {
                    return None;
                }
                let dx = curve.dx(t);
                if !current() {
                    return None;
                }
                Some((x, dx, t >= curve.duration))
            }
        }
    }
}

/// The spring simulations and rests a re-plan builds before it writes any:
/// one entry per spring component, in component order. Its capacity is the
/// value's component count, reserved at admission, so a re-plan on the frame
/// path allocates nothing.
pub(crate) type ReplannedRests = Vec<(SpringSimulation, Option<SpringRest>)>;

/// Re-plans the rest of one value's spring components at `now` seconds after
/// their seam, each resting within its `distances` entry resolved at `ratio`
/// (ADR-0415 §4).
///
/// The analytic spring each component follows is kept, so every sample before
/// `now` is unchanged. The rest time is searched once per component, and the
/// components share the latest new rest start, no earlier than `now`, with
/// the shortest permitted Hermite duration at it, so both joins stay C¹. A
/// value at or past its rest start keeps its Hermite segment, and so does a value
/// without springs. On an error nothing changes: every new rest is built in
/// `replanned` before the first is written. Calls no user code, and allocates
/// nothing while `replanned` holds one entry per component.
pub(crate) fn replan_rest(
    components: &mut [Segment],
    distances: &[RestDistance],
    ratio: DevicePixelRatio,
    now: f64,
    replanned: &mut ReplannedRests,
) -> Result<(), SimulationError> {
    // Every spring component of one value shares its rest start.
    match components.iter().find_map(Segment::rest_start) {
        Some(start) if now < start => {}
        _ => return Ok(()),
    }
    replanned.clear();
    let mut start = now;
    for (component, distance) in components.iter().zip(distances) {
        if let Segment::Spring { simulation, .. } = component {
            let simulation = simulation.with_tolerance(distance.tolerance(ratio)?)?;
            start = start.max(simulation.rest_transition().0);
            replanned.push((simulation, None));
        }
    }
    let duration = replanned
        .iter()
        .map(|(simulation, _)| simulation.rest_duration_at(start))
        .fold(f64::INFINITY, f64::min);
    for ((simulation, rest), (x0, v0, target)) in
        replanned
            .iter_mut()
            .zip(components.iter().filter_map(|component| match component {
                Segment::Spring { x0, v0, rest, .. } => Some((*x0, *v0, rest.target)),
                Segment::Rest(_) | Segment::Curve(_) => None,
            }))
    {
        *rest = Some(SpringRest::at(simulation, x0, v0, target, start, duration)?);
    }
    let springs = components
        .iter_mut()
        .filter_map(|component| match component {
            Segment::Spring {
                simulation, rest, ..
            } => Some((simulation, rest)),
            Segment::Rest(_) | Segment::Curve(_) => None,
        });
    for ((simulation, rest), (replanned, replanned_rest)) in springs.zip(replanned.drain(..)) {
        *rest = replanned_rest.expect("BUG: every spring's rest was built before the first write");
        *simulation = replanned;
    }
    Ok(())
}

/// Negative or NaN time reads as the seam.
fn seam_time(t: f64) -> f64 {
    if t > 0.0 { t } else { 0.0 }
}

impl CurveSegment {
    fn x(&self, t: f64) -> f64 {
        if t == 0.0 {
            return self.from;
        }
        if t >= self.duration {
            return self.to;
        }
        let tau = t / self.duration;
        let u = 1.0 - tau;
        // Weight and combine the curve's corrections before scaling by its span.
        // An unweighted endpoint rate can overflow even though this sample fits.
        let departure_weight = tau * u * u;
        let arrival_weight = tau * tau * u;
        let progress = self.end_slope.mul_add(
            arrival_weight,
            self.curve.transform(tau) - self.start_slope * departure_weight,
        );
        let inherited = self.v0 * departure_weight * self.duration;
        finite_or(self.from + self.span * progress + inherited, self.to)
    }

    fn dx(&self, t: f64) -> f64 {
        if t == 0.0 {
            return self.v0;
        }
        if t >= self.duration {
            return 0.0;
        }
        let tau = t / self.duration;
        let departure_weight = (1.0 - tau) * (1.0 - 3.0 * tau);
        let arrival_weight = tau * (2.0 - 3.0 * tau);
        let slope = self.end_slope.mul_add(
            arrival_weight,
            self.curve.slope(tau) - self.start_slope * departure_weight,
        );
        let mut velocity = rate(self.span, slope, self.duration) + self.v0 * departure_weight;
        if !velocity.is_finite() {
            let scale = self.span.abs().max(self.v0.abs());
            velocity = (rate(self.span / scale, slope, self.duration)
                + (self.v0 / scale) * departure_weight)
                * scale;
        }
        finite_or(velocity, 0.0)
    }

    /// Evaluates `(x(t), dx(t))` together using one curve solve.
    fn x_dx(&self, t: f64) -> (f64, f64) {
        if t == 0.0 {
            return (self.from, self.v0);
        }
        if t >= self.duration {
            return (self.to, 0.0);
        }
        let tau = t / self.duration;
        let u = 1.0 - tau;
        let (eased, curve_slope) = self.curve.transform_and_slope(tau);

        let departure_weight = tau * u * u;
        let arrival_weight = tau * tau * u;
        let progress = self
            .end_slope
            .mul_add(arrival_weight, eased - self.start_slope * departure_weight);
        let inherited = self.v0 * departure_weight * self.duration;
        let x = finite_or(self.from + self.span * progress + inherited, self.to);

        let d_departure = u * (1.0 - 3.0 * tau);
        let d_arrival = tau * (2.0 - 3.0 * tau);
        let slope = self
            .end_slope
            .mul_add(d_arrival, curve_slope - self.start_slope * d_departure);
        let mut velocity = rate(self.span, slope, self.duration) + self.v0 * d_departure;
        if !velocity.is_finite() {
            let scale = self.span.abs().max(self.v0.abs());
            velocity = (rate(self.span / scale, slope, self.duration)
                + (self.v0 / scale) * d_departure)
                * scale;
        }
        (x, finite_or(velocity, 0.0))
    }
}

/// `a · b / d` without intermediate overflow or avoidable underflow: tries the
/// grouping that keeps the intermediate in range for a small `b`, then the one
/// for a large `b`, then dividing `b` first. Non-finite only when the rate
/// itself is not representable.
pub(crate) fn rate(a: f64, b: f64, d: f64) -> f64 {
    let product_first = a * b / d;
    for candidate in [product_first, a / d * b, a * (b / d)] {
        if candidate.is_finite() && candidate != 0.0 {
            return candidate;
        }
    }
    // A zero may be intermediate underflow; try each association before
    // accepting it. Preserve an unrepresentable result for admission to refuse.
    product_first
}

/// [`rate`] `a · b / d` times a clock `scale`, without first overflowing or
/// underflowing the slope product or the unscaled rate. With `scale == 1`
/// this is [`rate`]; like it, the result is non-finite only when the scaled
/// rate is not representable or an input is not finite.
pub(crate) fn scaled_rate(a: f64, b: f64, d: f64, scale: f64) -> f64 {
    let direct = rate(a, b * scale, d);
    for candidate in [direct, rate(a, b, d) * scale, rate(a, scale, d) * b] {
        if candidate.is_finite() && candidate != 0.0 {
            return candidate;
        }
    }
    direct
}

/// `value` if finite, else `fallback`: a sample of finite admitted state
/// whose exact value is not representable never publishes inf or NaN.
fn finite_or(value: f64, fallback: f64) -> f64 {
    if value.is_finite() { value } else { fallback }
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::DevicePixelRatio;

    use super::{CurveLength, MotionSpec, ReplannedRests, Segment, replan_rest};
    use crate::motion_value::RestDistance;
    use crate::simulation::SpringDescription;

    fn ratio(value: f64) -> DevicePixelRatio {
        DevicePixelRatio::try_new(value).expect("a ratio within MIN..=MAX")
    }

    /// Two components of one value, each resting within half a device pixel
    /// at ratio 1 and sharing one rest, as admission plans them.
    fn admitted(spring: SpringDescription) -> Vec<Segment> {
        let distance = RestDistance::DevicePixels(0.5);
        let mut components: Vec<Segment> = [(0.0, 100.0), (40.0, -60.0)]
            .into_iter()
            .map(|(x0, target)| {
                Segment::start(
                    x0,
                    0.0,
                    target,
                    &MotionSpec::Spring(spring),
                    CurveLength::Scaled(1.0),
                    distance.tolerance(ratio(1.0)).expect("a finite tolerance"),
                )
                .expect("an admitted spring")
            })
            .collect();
        let start = components
            .iter()
            .filter_map(Segment::rest_start)
            .fold(0.0, f64::max);
        let duration = components
            .iter()
            .filter_map(|component| component.rest_duration_at(start))
            .fold(f64::INFINITY, f64::min);
        for component in &mut components {
            component
                .synchronize_rest(start, duration)
                .expect("a finite shared rest");
        }
        components
    }

    fn samples(components: &[Segment]) -> Vec<(f64, f64)> {
        (0..=40)
            .flat_map(|frame| {
                let t = f64::from(frame) * 0.05;
                components
                    .iter()
                    .map(move |component| (component.x(t), component.dx(t)))
            })
            .collect()
    }

    /// A re-plan reads nothing an earlier one left in its scratch: a re-plan
    /// that failed after it built one component's spring leaves that entry
    /// behind, and the next re-plan writes the same rests as one from an
    /// empty scratch.
    #[test]
    fn a_replan_ignores_what_an_earlier_one_left_in_its_scratch() {
        let spring = SpringDescription::with_damping_ratio(1.0, 100.0, 1.0).expect("a spring");
        let distances = [RestDistance::DevicePixels(0.5); 2];
        let now = 0.05;

        let mut clean = admitted(spring);
        let mut scratch = ReplannedRests::with_capacity(2);
        replan_rest(&mut clean, &distances, ratio(3.0), now, &mut scratch)
            .expect("a finite re-plan");

        let mut reused = admitted(spring);
        let Segment::Spring { simulation, .. } = &reused[0] else {
            panic!("a moving component is a spring");
        };
        let left = simulation
            .with_tolerance(distances[0].tolerance(ratio(2.0)).expect("a tolerance"))
            .expect("a finite rest time");
        let mut scratch = ReplannedRests::with_capacity(2);
        scratch.push((left, None));
        replan_rest(&mut reused, &distances, ratio(3.0), now, &mut scratch)
            .expect("a finite re-plan");

        assert_ne!(
            samples(&clean),
            samples(&admitted(spring)),
            "the re-plan at ratio 3 moved the rest"
        );
        assert_eq!(samples(&reused), samples(&clean));
    }

    #[test]
    fn curve_segment_fused_x_dx_matches_separate_evaluations() {
        use crate::curves;

        let curves_to_test: &[crate::SharedCurve] = &[
            crate::SharedCurve::new(curves::LINEAR),
            crate::SharedCurve::new(curves::EASE),
            crate::SharedCurve::new(curves::EASE_IN_OUT),
            crate::SharedCurve::new(curves::EASE_IN_OUT_CUBIC_EMPHASIZED),
            crate::SharedCurve::new(curves::EASE_IN_OUT_EXPO),
            crate::SharedCurve::new(crate::FlippedCurve::new(curves::EASE_IN)),
            crate::SharedCurve::new(crate::Interval::new(0.1, 0.9, curves::EASE_OUT)),
        ];
        for curve in curves_to_test {
            let spec = MotionSpec::Curve {
                duration: std::time::Duration::from_millis(250),
                curve: curve.clone(),
            };
            let segment = Segment::start(
                10.0,
                45.0,
                120.0,
                &spec,
                CurveLength::Scaled(1.0),
                crate::Tolerance::DEFAULT,
            )
            .expect("curve segment");
            for step in 0..=50 {
                let t = f64::from(step) * 0.005;
                let (x, dx, done) = segment
                    .sample(t, &|| true)
                    .expect("builtin curve segment never yields None");
                assert_eq!(x, segment.x(t), "x mismatch at t={t}");
                assert_eq!(dx, segment.dx(t), "dx mismatch at t={t}");
                assert_eq!(done, segment.is_done(t), "done mismatch at t={t}");
            }
        }
    }
}
