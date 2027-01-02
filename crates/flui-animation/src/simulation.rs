//! Physics simulations: springs, friction and scroll flings that rest at a
//! precomputed time.

use std::f64::consts::TAU;
use std::fmt;
use std::time::Duration;

use flui_foundation::geometry::DevicePixelRatio;

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// The input a [`SimulationError::NonFinite`] or [`SimulationError::OutOfRange`]
/// refers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SimulationParameter {
    /// A spring's mass.
    Mass,
    /// A spring's stiffness.
    Stiffness,
    /// A spring's damping coefficient.
    Damping,
    /// A spring's damping ratio `ζ`.
    DampingRatio,
    /// A perceptual spring's duration or response, in seconds.
    Duration,
    /// A perceptual spring's bounce.
    Bounce,
    /// A perceptual spring's damping fraction.
    DampingFraction,
    /// A friction drag coefficient.
    Drag,
    /// A start or target position.
    Position,
    /// An initial velocity.
    Velocity,
    /// A tolerance's [`SpeedLimit::AtMost`] speed.
    SpeedLimit,
    /// A tolerance's distance.
    Distance,
    /// A distance tolerance on a unit (0 → 1) motion, such as a spring
    /// curve's: it must leave the initial displacement visibly in motion.
    UnitDistance,
}

impl SimulationParameter {
    /// The values this parameter admits, for an out-of-range message.
    /// Position and an initial velocity admit every finite value.
    const fn allowed(self) -> &'static str {
        match self {
            Self::Mass
            | Self::Stiffness
            | Self::Damping
            | Self::DampingRatio
            | Self::DampingFraction
            | Self::Duration
            | Self::SpeedLimit
            | Self::Distance => "(0, ∞)",
            Self::Bounce => "(-1, 1)",
            Self::Drag | Self::UnitDistance => "(0, 1)",
            Self::Position | Self::Velocity => "the finite values",
        }
    }
}

impl fmt::Display for SimulationParameter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Mass => "mass",
            Self::Stiffness => "stiffness",
            Self::Damping => "damping",
            Self::DampingRatio => "damping ratio",
            Self::Duration => "duration",
            Self::Bounce => "bounce",
            Self::DampingFraction => "damping fraction",
            Self::Drag => "drag",
            Self::Position => "position",
            Self::Velocity => "velocity",
            Self::SpeedLimit => "speed limit",
            Self::Distance => "distance",
            Self::UnitDistance => "unit distance",
        })
    }
}

/// Why a simulation, spring, tolerance or bounds value could not be built.
#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum SimulationError {
    /// One input is NaN or infinite where only finite values are admitted.
    #[error("{parameter} is not finite")]
    NonFinite {
        /// The refused input.
        parameter: SimulationParameter,
    },
    /// One input is finite but outside the range its parameter admits.
    #[error("{parameter} = {value} is outside {}", parameter.allowed())]
    OutOfRange {
        /// The refused input.
        parameter: SimulationParameter,
        /// The refused numeric value; duration inputs are expressed in seconds.
        value: f64,
    },
    /// Every input is in range, but a constant derived from them is not a
    /// finite non-zero `f64` (for example `ω²` of an extremely stiff, light
    /// spring, or an initial displacement `start - end` that overflows).
    #[error("simulation constants are not representable as finite f64 values")]
    Overflow,
    /// Bounds that are not finite or whose `min > max`.
    #[error("bounds must be finite and ordered, got [{min}, {max}]")]
    InvalidBounds {
        /// The refused lower bound.
        min: f64,
        /// The refused upper bound.
        max: f64,
    },
}

/// The refusal of `value` for `parameter`: [`SimulationError::NonFinite`] for
/// NaN or an infinity, otherwise [`SimulationError::OutOfRange`].
fn refused(parameter: SimulationParameter, value: f64) -> SimulationError {
    if value.is_finite() {
        SimulationError::OutOfRange { parameter, value }
    } else {
        SimulationError::NonFinite { parameter }
    }
}

/// `Ok(value)` when `value` is finite and `> 0`.
fn positive(parameter: SimulationParameter, value: f64) -> Result<f64, SimulationError> {
    if value.is_finite() && value > 0.0 {
        Ok(value)
    } else {
        Err(refused(parameter, value))
    }
}

fn finite(parameter: SimulationParameter, value: f64) -> Result<f64, SimulationError> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(refused(parameter, value))
    }
}

/// `Ok(value)` when a derived constant is finite.
fn representable(value: f64) -> Result<f64, SimulationError> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(SimulationError::Overflow)
    }
}

/// Before the simulation began: `t < 0` or `t` is NaN.
fn before_start(time: f64) -> bool {
    time.is_nan() || time < 0.0
}

// ---------------------------------------------------------------------------
// Tolerance
// ---------------------------------------------------------------------------

/// The speed a simulation must fall below before it rests, beside its
/// [`Tolerance`] distance.
///
/// Flutter's `Tolerance.velocity` is a plain `double`; here the two ways to
/// bound speed are variants, so "derive it" is a case the compiler checks
/// rather than a sentinel float (`f64::INFINITY`) every reader has to know.
///
/// # Examples
///
/// ```
/// use flui_animation::{SpeedLimit, Tolerance};
///
/// let screen = Tolerance::try_new(0.25, SpeedLimit::Derived)?;
/// let precise = Tolerance::try_new(1e-4, SpeedLimit::AtMost(1e-4))?;
/// let two = flui_foundation::geometry::DevicePixelRatio::try_new(2.0).expect("a ratio");
/// assert_eq!(screen, Tolerance::for_device_pixel_ratio(two));
/// assert_ne!(precise, screen);
/// assert!(Tolerance::try_new(0.25, SpeedLimit::AtMost(f64::INFINITY)).is_err());
/// # Ok::<(), flui_animation::SimulationError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum SpeedLimit {
    /// Derived from the motion's own time scale: `distance * ω` for a
    /// spring, and for friction the speed at which the remaining glide is
    /// `distance`. Speed still counts; only its bound is derived.
    Derived,
    /// At most this speed (finite, `> 0`) in position units per second.
    AtMost(f64),
}

/// How close to rest a simulation must be before it reports done.
///
/// A simulation rests from the first moment after which it stays within
/// `distance` of its resting position and below its [`SpeedLimit`] in speed.
///
/// # Examples
///
/// ```
/// use flui_animation::{SpeedLimit, Tolerance};
///
/// let precise = Tolerance::try_new(1e-4, SpeedLimit::AtMost(1e-4))?;
/// let two = flui_foundation::geometry::DevicePixelRatio::try_new(2.0).expect("a ratio");
/// let screen = Tolerance::for_device_pixel_ratio(two); // a quarter logical pixel
/// assert_ne!(precise, screen);
/// assert!(Tolerance::try_new(f64::NAN, SpeedLimit::AtMost(1.0)).is_err());
/// # Ok::<(), flui_animation::SimulationError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tolerance {
    pub(crate) distance: f64,
    /// An `AtMost` limit here is finite and positive.
    pub(crate) speed: SpeedLimit,
}

impl Tolerance {
    /// `distance` of `0.001` and a speed limit of `0.001` per second, in the
    /// simulation's own units.
    pub const DEFAULT: Self = Self {
        distance: 1e-3,
        speed: SpeedLimit::AtMost(1e-3),
    };

    /// A tolerance of `distance` (finite, `> 0`) in position units and
    /// `speed`.
    ///
    /// # Errors
    ///
    /// [`SimulationError::NonFinite`] naming [`SimulationParameter::Distance`]
    /// or [`SimulationParameter::SpeedLimit`] for a NaN or infinite distance or
    /// [`SpeedLimit::AtMost`] speed; [`SimulationError::OutOfRange`] for a
    /// non-positive one.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_animation::{SpeedLimit, Tolerance};
    ///
    /// assert!(Tolerance::try_new(0.5, SpeedLimit::Derived).is_ok());
    /// assert!(Tolerance::try_new(0.0, SpeedLimit::AtMost(1.0)).is_err());
    /// assert!(Tolerance::try_new(0.5, SpeedLimit::AtMost(0.0)).is_err());
    /// ```
    pub fn try_new(distance: f64, speed: SpeedLimit) -> Result<Self, SimulationError> {
        let distance = positive(SimulationParameter::Distance, distance)?;
        if let SpeedLimit::AtMost(limit) = speed {
            positive(SimulationParameter::SpeedLimit, limit)?;
        }
        Ok(Self { distance, speed })
    }

    /// Half a device pixel ([`REST_DEVICE_PIXELS`](crate::REST_DEVICE_PIXELS))
    /// at `ratio`, in logical pixels, with a [`SpeedLimit::Derived`] speed: the
    /// tolerance for a motion in logical pixels whose rest must not be visible
    /// (ADR-0415 §5). Infallible: a [`DevicePixelRatio`] is within
    /// `1/32..=32`, where half a device pixel is a finite, positive length.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_animation::{SpeedLimit, Tolerance};
    /// use flui_foundation::geometry::DevicePixelRatio;
    ///
    /// let two = DevicePixelRatio::try_new(2.0).expect("a ratio in range");
    /// assert_eq!(
    ///     Tolerance::for_device_pixel_ratio(two),
    ///     Tolerance::try_new(0.25, SpeedLimit::Derived)?,
    /// );
    /// # Ok::<(), flui_animation::SimulationError>(())
    /// ```
    #[must_use]
    pub fn for_device_pixel_ratio(ratio: DevicePixelRatio) -> Self {
        Self {
            distance: ratio.to_logical(crate::REST_DEVICE_PIXELS),
            speed: SpeedLimit::Derived,
        }
    }

    /// The speed limit for a motion whose natural rate is `rate` per second.
    fn velocity_limit(self, rate: f64) -> f64 {
        match self.speed {
            SpeedLimit::Derived => self.distance * rate,
            SpeedLimit::AtMost(limit) => limit,
        }
    }
}

impl Default for Tolerance {
    fn default() -> Self {
        Self::DEFAULT
    }
}

// ---------------------------------------------------------------------------
// Simulation
// ---------------------------------------------------------------------------

/// A one-dimensional motion sampled at `time` seconds since it began: a
/// position [`x`](Self::x), a velocity [`dx`](Self::dx) and a monotonic
/// [`is_done`](Self::is_done).
///
/// Implementations used by the framework guarantee: `x` and `dx` are finite
/// for every `time`; a `time` before the start (negative or NaN) yields the
/// initial state; `is_done` is monotonic in `time`.
///
/// Every simulation this crate defines is an immutable value with no
/// callbacks; share one as `Rc<dyn Simulation>`. Constructors validate their
/// input and return [`SimulationError`], so a simulation that was built never
/// publishes a non-finite position or velocity.
///
/// Rest is a moment, not a sample. Each of them computes at construction the
/// time after which it is guaranteed to stay within its [`Tolerance`]; from
/// that time on `x` is exactly the resting position and `dx` is `0.0`, so
/// `is_done` never flickers and does not depend on how time is sampled.
///
/// # Examples
///
/// ```
/// use flui_animation::{Simulation, SpringDescription, SpringSimulation, Tolerance};
/// use std::time::Duration;
///
/// # fn main() -> Result<(), flui_animation::SimulationError> {
/// let spring = SpringDescription::with_duration_and_bounce(Duration::from_millis(500), 0.2)?;
/// let sim = SpringSimulation::try_new(spring, 0.0, 1.0, 0.0, Tolerance::DEFAULT)?;
///
/// assert_eq!(sim.x(0.0), 0.0);
/// assert!(sim.x(0.1) > 0.0);
/// assert!(sim.is_done(10.0));
/// assert_eq!(sim.x(10.0), 1.0); // exactly the target once at rest
/// # Ok(())
/// # }
/// ```
pub trait Simulation {
    /// The position at `time` seconds.
    fn x(&self, time: f64) -> f64;

    /// The velocity, in position units per second, at `time` seconds.
    fn dx(&self, time: f64) -> f64;

    /// Whether the motion has come to rest at `time` seconds.
    fn is_done(&self, time: f64) -> bool;
}

/// Lets a `Box<dyn Simulation>` (as `ScrollPhysics` returns) be passed where
/// `S: Simulation` is expected.
impl<S: Simulation + ?Sized> Simulation for Box<S> {
    #[inline]
    fn x(&self, time: f64) -> f64 {
        (**self).x(time)
    }

    #[inline]
    fn dx(&self, time: f64) -> f64 {
        (**self).dx(time)
    }

    #[inline]
    fn is_done(&self, time: f64) -> bool {
        (**self).is_done(time)
    }
}

// ---------------------------------------------------------------------------
// SpringDescription
// ---------------------------------------------------------------------------

/// A damped spring, stored as its natural angular frequency `ω` (radians per
/// second) and damping ratio `ζ`.
///
/// The fields are private, so a spring outside the admitted domain — `ω` and
/// `ζ` finite and positive, `ω²` and `ζω` finite — cannot be written down.
/// Mass does not appear: motion depends on `ω = sqrt(k/m)` and
/// `ζ = c / (2 * sqrt(km))` only. An undamped spring (`ζ = 0`) is refused because
/// it never comes to rest.
///
/// `tests/compile_fail/spring_description_is_not_a_literal.rs` pins the diagnostic (the facade's `tests/thread_boundary_ui.rs`).
///
/// Construction through the validated public constructor compiles:
///
/// ```
/// use flui_animation::SpringDescription;
///
/// let spring = SpringDescription::try_new(1.0, 100.0, 20.0).unwrap();
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpringDescription {
    omega: f64,
    zeta: f64,
}

impl SpringDescription {
    /// A spring of `mass`, `stiffness` and `damping` coefficient, each finite
    /// and `> 0`.
    ///
    /// # Errors
    ///
    /// [`SimulationError::NonFinite`] or [`SimulationError::OutOfRange`]
    /// naming the first input that is NaN or infinite, or not positive;
    /// [`SimulationError::Overflow`] when `ω` or `ζ`
    /// is not representable.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_animation::{SpringDescription, SpringType};
    ///
    /// let spring = SpringDescription::try_new(1.0, 100.0, 20.0)?;
    /// assert_eq!(spring.spring_type(), SpringType::CriticallyDamped);
    /// assert!(SpringDescription::try_new(1.0, 100.0, 0.0).is_err());
    /// # Ok::<(), flui_animation::SimulationError>(())
    /// ```
    pub fn try_new(mass: f64, stiffness: f64, damping: f64) -> Result<Self, SimulationError> {
        let mass = positive(SimulationParameter::Mass, mass)?.sqrt();
        let stiffness = positive(SimulationParameter::Stiffness, stiffness)?.sqrt();
        let damping = positive(SimulationParameter::Damping, damping)?;
        Self::from_omega_zeta(stiffness / mass, damping / 2.0 / stiffness / mass)
    }

    /// A spring of `mass` and `stiffness` damped at `ratio` of critical
    /// damping: `1.0` settles fastest without overshoot, `< 1.0` bounces,
    /// `> 1.0` creeps.
    ///
    /// # Errors
    ///
    /// [`SimulationError::NonFinite`] or [`SimulationError::OutOfRange`]
    /// naming the first input that is NaN or infinite, or not positive;
    /// [`SimulationError::Overflow`] when the derived
    /// frequency or damping constants are not representable.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_animation::{SpringDescription, SpringType};
    ///
    /// let spring = SpringDescription::with_damping_ratio(1.0, 500.0, 1.0)?;
    /// assert_eq!(spring.spring_type(), SpringType::CriticallyDamped);
    /// # Ok::<(), flui_animation::SimulationError>(())
    /// ```
    pub fn with_damping_ratio(
        mass: f64,
        stiffness: f64,
        ratio: f64,
    ) -> Result<Self, SimulationError> {
        let mass = positive(SimulationParameter::Mass, mass)?;
        let stiffness = positive(SimulationParameter::Stiffness, stiffness)?;
        let ratio = positive(SimulationParameter::DampingRatio, ratio)?;
        Self::from_omega_zeta(stiffness.sqrt() / mass.sqrt(), ratio)
    }

    /// A spring that completes a perceptual `duration` with `bounce`, the
    /// parameterization of SwiftUI's `Spring(duration:bounce:)`:
    /// `ω = 2π / duration`; `ζ = 1 - bounce` for `bounce >= 0`.
    ///
    /// `bounce` is in the open range `(-1, 1)`: `0` is critically damped,
    /// positive values overshoot. For a negative bounce, `ζ = 1 / (1 + bounce)`
    /// (an overdamped spring) — a mapping that is not confirmed against
    /// Apple's documentation.
    ///
    /// # Errors
    ///
    /// [`SimulationError::OutOfRange`] for a zero `duration` or a finite
    /// `bounce` outside `(-1, 1)`, [`SimulationError::NonFinite`] for a NaN or
    /// infinite `bounce`; [`SimulationError::Overflow`] for a `duration` so
    /// short that `ω²` overflows.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_animation::{SpringDescription, SpringType};
    /// use std::time::Duration;
    ///
    /// let spring = SpringDescription::with_duration_and_bounce(Duration::from_millis(500), 0.3)?;
    /// assert_eq!(spring.spring_type(), SpringType::Underdamped);
    /// # Ok::<(), flui_animation::SimulationError>(())
    /// ```
    pub fn with_duration_and_bounce(
        duration: Duration,
        bounce: f64,
    ) -> Result<Self, SimulationError> {
        let omega = angular_frequency(duration)?;
        if bounce.is_nan() || bounce <= -1.0 || bounce >= 1.0 {
            return Err(refused(SimulationParameter::Bounce, bounce));
        }
        let zeta = if bounce >= 0.0 {
            1.0 - bounce
        } else {
            1.0 / (1.0 + bounce)
        };
        Self::from_omega_zeta(omega, zeta)
    }

    /// A spring with a natural period of `response` and a damping ratio of
    /// `damping_fraction` (`> 0`), the parameterization of SwiftUI's
    /// `spring(response:dampingFraction:)`: `ω = 2π / response`,
    /// `ζ = damping_fraction`. The `response` mapping is not confirmed
    /// against Apple's documentation.
    ///
    /// # Errors
    ///
    /// [`SimulationError::OutOfRange`] for a zero `response` or a
    /// non-positive `damping_fraction`, [`SimulationError::NonFinite`] for a
    /// NaN or infinite one;
    /// [`SimulationError::Overflow`] when `ω²` or `ζω` overflows.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_animation::SpringDescription;
    /// use std::time::Duration;
    ///
    /// let spring = SpringDescription::with_response_and_damping(Duration::from_millis(300), 0.8)?;
    /// assert!(SpringDescription::with_response_and_damping(Duration::ZERO, 0.8).is_err());
    /// # let _ = spring;
    /// # Ok::<(), flui_animation::SimulationError>(())
    /// ```
    pub fn with_response_and_damping(
        response: Duration,
        damping_fraction: f64,
    ) -> Result<Self, SimulationError> {
        let omega = angular_frequency(response)?;
        let zeta = positive(SimulationParameter::DampingFraction, damping_fraction)?;
        Self::from_omega_zeta(omega, zeta)
    }

    /// The spring's motion regime, from its damping ratio.
    #[must_use]
    pub fn spring_type(&self) -> SpringType {
        match self.zeta.total_cmp(&1.0) {
            std::cmp::Ordering::Less => SpringType::Underdamped,
            std::cmp::Ordering::Equal => SpringType::CriticallyDamped,
            std::cmp::Ordering::Greater => SpringType::Overdamped,
        }
    }

    /// The undamped angular frequency `ω = sqrt(stiffness / mass)`, in radians per second:
    /// with [`damping_ratio`](Self::damping_ratio), the whole spring, as a motion track on
    /// the raster side restates it (ADR-0439 §2).
    #[must_use]
    pub const fn natural_frequency(self) -> f64 {
        self.omega
    }

    /// The damping ratio `ζ`: below 1 the spring overshoots, at 1 it reaches rest fastest
    /// without overshoot, above 1 it creeps.
    #[must_use]
    pub const fn damping_ratio(self) -> f64 {
        self.zeta
    }

    fn from_omega_zeta(omega: f64, zeta: f64) -> Result<Self, SimulationError> {
        let admitted = |value: f64| value.is_finite() && value > 0.0;
        if admitted(omega)
            && admitted(zeta)
            && admitted(omega * omega)
            && admitted(omega * zeta)
            && (omega * omega * ((1.0 - zeta) * (1.0 + zeta))).is_finite()
        {
            Ok(Self { omega, zeta })
        } else {
            Err(SimulationError::Overflow)
        }
    }
}

/// `2π / period`, refusing a zero period.
fn angular_frequency(period: Duration) -> Result<f64, SimulationError> {
    let seconds = period.as_secs_f64();
    if seconds > 0.0 {
        Ok(TAU / seconds)
    } else {
        Err(refused(SimulationParameter::Duration, seconds))
    }
}

/// The motion regime of a spring.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SpringType {
    /// `ζ = 1`: no overshoot, the fastest approach without one.
    CriticallyDamped,
    /// `ζ < 1`: oscillates while it settles.
    Underdamped,
    /// `ζ > 1`: no overshoot, slower than critical damping.
    Overdamped,
}

// ---------------------------------------------------------------------------
// SpringSimulation
// ---------------------------------------------------------------------------

/// Below this `|q t²|`, `cos`/`sin` and `cosh`/`sinh` are summed as series so
/// the motion is continuous through `ζ = 1` and exact as `t` approaches zero.
const SERIES_LIMIT: f64 = 1e-2;

/// A spring moving from `start` toward `end`.
///
/// The motion is the closed-form solution of `x'' + 2ζω x' + ω² x = 0` in one
/// form for every damping ratio, finite for every `t`. The spring rests at a
/// time computed at construction from a conservative envelope of the motion:
/// from then on it stays within its [`Tolerance`], [`x`](Simulation::x) is
/// exactly `end` and [`dx`](Simulation::dx) is `0.0`.
#[derive(Debug, Clone, PartialEq)]
pub struct SpringSimulation {
    start: f64,
    end: f64,
    /// Initial displacement `start - end` and velocity.
    x0: f64,
    v0: f64,
    /// `a = ζω` and `q = ω²(1 - ζ²)`.
    a: f64,
    q: f64,
    /// `a*x0 + v0` and `ω²*x0 + a*v0`: the coefficients of `e^{-at}*S`.
    position_s: f64,
    velocity_s: f64,
    omega: f64,
    zeta: f64,
    roots: Roots,
    rest_secs: f64,
    tolerance: Tolerance,
}

/// The decay rates the propagator and the rest envelopes need.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Roots {
    /// `ζ < 1`: damped angular frequency `ω_d = sqrt(q)`.
    Oscillating { damped_omega: f64 },
    /// `ζ = 1`.
    Critical,
    /// `ζ > 1`: `s = sqrt(-q)` and the slow and fast roots `λs = -a + s`,
    /// `λf = -a - s`, each computed without cancellation.
    Decaying { s: f64, slow: f64, fast: f64 },
}

impl SpringSimulation {
    pub(crate) fn matches_description(&self, description: SpringDescription) -> bool {
        self.omega == description.omega && self.zeta == description.zeta
    }

    /// A spring from `start` to `end` with initial `velocity`, resting within
    /// `tolerance`.
    ///
    /// Initial `velocity` is in position units per second; rest is determined
    /// by `tolerance`. Refusal never constructs an already-resting substitute.
    ///
    /// # Errors
    ///
    /// [`SimulationError::NonFinite`] naming [`SimulationParameter::Position`]
    /// or [`SimulationParameter::Velocity`] for a non-finite input;
    /// [`SimulationError::Overflow`] when `start - end` or a product of it
    /// with the spring's rates is not finite, or the motion would not come to
    /// rest at a finite time whose oscillation phase `ω_d*t` is finite.
    ///
    /// A built spring publishes finite samples at every `t`: a position
    /// beyond the `f64` range saturates at `±f64::MAX`.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_animation::{Simulation, SpeedLimit, SpringDescription, SpringSimulation, Tolerance};
    ///
    /// let spring = SpringDescription::try_new(1.0, 100.0, 10.0)?;
    /// let sim = SpringSimulation::try_new(spring, 0.0, 100.0, 0.0, Tolerance::try_new(0.5, SpeedLimit::Derived)?)?;
    /// assert!(!sim.is_done(0.1));
    /// assert!(SpringSimulation::try_new(spring, f64::NAN, 1.0, 0.0, Tolerance::DEFAULT).is_err());
    /// # Ok::<(), flui_animation::SimulationError>(())
    /// ```
    pub fn try_new(
        spring: SpringDescription,
        start: f64,
        end: f64,
        velocity: f64,
        tolerance: Tolerance,
    ) -> Result<Self, SimulationError> {
        let start = finite(SimulationParameter::Position, start)?;
        let end = finite(SimulationParameter::Position, end)?;
        let v0 = finite(SimulationParameter::Velocity, velocity)?;
        let SpringDescription { omega, zeta } = spring;
        let x0 = representable(start - end)?;
        let a = omega * zeta;
        let q = omega * omega * ((1.0 - zeta) * (1.0 + zeta));
        let roots = match spring.spring_type() {
            SpringType::Underdamped => Roots::Oscillating {
                damped_omega: q.sqrt(),
            },
            SpringType::CriticallyDamped => Roots::Critical,
            SpringType::Overdamped => {
                // sqrt(ζ² - 1): factored near one (no cancellation), scaled
                // for a huge ζ (no overflow of ζ²).
                let root = if zeta < 1e100 {
                    ((zeta - 1.0) * (zeta + 1.0)).sqrt()
                } else {
                    zeta * (1.0 - zeta.recip().powi(2)).sqrt()
                };
                let spread = zeta + root;
                Roots::Decaying {
                    s: omega * root,
                    slow: -omega / spread,
                    fast: -omega * spread,
                }
            }
        };
        let position_s = representable(a * x0 + v0)?;
        let velocity_s = representable(omega * omega * x0 + a * v0)?;
        if let Roots::Decaying { fast, .. } = roots {
            representable(fast * x0)?;
            representable(fast * v0)?;
        }
        Self {
            start,
            end,
            x0,
            v0,
            a,
            q,
            position_s,
            velocity_s,
            omega,
            zeta,
            roots,
            rest_secs: 0.0,
            tolerance,
        }
        .with_tolerance(tolerance)
    }

    /// The same motion resting within `tolerance`: the trajectory is
    /// unchanged and only the rest time is searched again, so a run can
    /// re-plan its rest without a new start.
    pub(crate) fn with_tolerance(&self, tolerance: Tolerance) -> Result<Self, SimulationError> {
        let rest_secs = representable(self.settle_time(tolerance))?;
        // The propagator is evaluated only before rest, so a finite phase
        // there keeps `sin_cos` finite.
        if let Roots::Oscillating { damped_omega } = self.roots {
            representable(damped_omega * rest_secs)?;
        }
        Ok(Self {
            rest_secs,
            tolerance,
            ..self.clone()
        })
    }

    /// The spring's motion regime.
    #[must_use]
    pub fn spring_type(&self) -> SpringType {
        SpringDescription {
            omega: self.omega,
            zeta: self.zeta,
        }
        .spring_type()
    }

    /// `(e^{-at}*C(t), e^{-at}*S(t))`, where `C = cos(ω_d*t)`,
    /// `S = sin(ω_d*t)/ω_d` (and their hyperbolic and `ζ = 1` limits).
    fn propagator(&self, t: f64) -> (f64, f64) {
        if matches!(self.roots, Roots::Critical) {
            let decay = (-self.a * t).exp();
            return (decay, decay * t);
        }
        let qt2 = self.q * t * t;
        if qt2.abs() < SERIES_LIMIT {
            // C = Σ (-q*t²)^n/(2n)!, S = t*Σ (-q*t²)^n/(2n+1)!.
            let ratio = -qt2;
            let mut cosine = 1.0;
            let mut sine_over_t = 1.0;
            let mut cosine_term = 1.0;
            let mut sine_term = 1.0;
            for order in 1..=6_u32 {
                let order = f64::from(order);
                cosine_term *= ratio / ((2.0 * order - 1.0) * (2.0 * order));
                sine_term *= ratio / ((2.0 * order) * (2.0 * order + 1.0));
                cosine += cosine_term;
                sine_over_t += sine_term;
            }
            let decay = (-self.a * t).exp();
            return (decay * cosine, decay * sine_over_t * t);
        }
        match self.roots {
            Roots::Oscillating { damped_omega } => {
                let decay = (-self.a * t).exp();
                let (sin, cos) = (damped_omega * t).sin_cos();
                (decay * cos, decay * sin / damped_omega)
            }
            Roots::Critical => unreachable!("handled before the Taylor series"),
            Roots::Decaying { s, slow, .. } => {
                // e^{-at}cosh(st) = 0.5*e^{λs*t}(1 + e^{-2st}),
                // e^{-at}sinh(st)/s = e^{λs*t}(1 - e^{-2st})/(2s).
                let slow_decay = (slow * t).exp();
                let gap = (-2.0 * s * t).exp_m1();
                (
                    0.5 * slow_decay * (2.0 + gap),
                    slow_decay * -gap / (2.0 * s),
                )
            }
        }
    }

    /// The analytic displacement from `end` at `t >= 0`, ignoring rest.
    fn displacement(&self, t: f64) -> f64 {
        let (c, s) = self.propagator(t);
        c * self.x0 + s * self.position_s
    }

    /// The analytic trajectory used by interruptible motion, without the
    /// standalone simulation's final correction at its rest boundary.
    pub(crate) fn analytic_sample(&self, time: f64) -> (f64, f64) {
        let (c, s) = self.propagator(time);
        (
            saturate(self.end + (c * self.x0 + s * self.position_s)),
            saturate(c * self.v0 - s * self.velocity_s),
        )
    }

    /// Start and duration of interruptible motion's continuous rest transition.
    /// Keep its inherited displacement below the position tolerance even when
    /// the natural time scale is large compared with the remaining velocity.
    pub(crate) fn rest_transition(&self) -> (f64, f64) {
        (self.rest_secs, self.rest_duration_at(self.rest_secs))
    }

    /// A vector shares one rest interval while respecting every component's
    /// remaining velocity-displacement bound at its common start.
    pub(crate) fn rest_duration_at(&self, start: f64) -> f64 {
        let speed = self.velocity(start).abs();
        if speed == 0.0 {
            self.omega.recip()
        } else {
            self.omega.recip().min(self.tolerance.distance / speed)
        }
    }

    /// The analytic velocity at `t >= 0`, ignoring rest.
    fn velocity(&self, t: f64) -> f64 {
        let (c, s) = self.propagator(t);
        c * self.v0 - s * self.velocity_s
    }

    /// The first time after which the displacement stays within
    /// `tolerance.distance` and the speed within the velocity limit.
    fn settle_time(&self, tolerance: Tolerance) -> f64 {
        let distance = tolerance.distance;
        let speed = tolerance.velocity_limit(self.omega);
        let (x0, v0) = (self.x0.abs(), self.v0.abs());
        // x = C*x0 + S*(a*x0 + v0) and v = C*v0 - S*(ω²*x0 + a*v0), with
        // |C| <= e^{-rt} and |S| <= t*e^{-rt} for r = a (ζ <= 1) or -λs (ζ > 1).
        let rate = match self.roots {
            Roots::Decaying { slow, .. } => -slow,
            _ => self.a,
        };
        // A bound specific to the regime first; the polynomial bound is then
        // searched only below it.
        let (position, velocity) = match self.roots {
            Roots::Oscillating { damped_omega } => {
                // |x| <= A*e^{-at}, |v| <= B*e^{-at}.
                let amplitude_x = self.x0.hypot(self.position_s / damped_omega);
                let amplitude_v = self.v0.hypot(self.velocity_s / damped_omega);
                (
                    settle_exponential(amplitude_x, self.a, distance),
                    settle_exponential(amplitude_v, self.a, speed),
                )
            }
            Roots::Critical => (f64::INFINITY, f64::INFINITY),
            Roots::Decaying { s, slow, fast } => {
                // x = c_s*e^{λs*t} + c_f*e^{λf*t}.
                let slow_coefficient = (self.v0 - fast * self.x0) / (2.0 * s);
                let fast_coefficient = self.x0 - slow_coefficient;
                (
                    settle_two_exponentials(
                        (slow_coefficient.abs(), slow),
                        (fast_coefficient.abs(), fast),
                        distance,
                    ),
                    settle_two_exponentials(
                        ((slow_coefficient * slow).abs(), slow),
                        ((fast_coefficient * fast).abs(), fast),
                        speed,
                    ),
                )
            }
        };
        // The signed coefficients `a*x0 + v0` and `ω²*x0 + a*v0` were checked
        // finite at construction; their absolute values stay tight (and
        // finite) where the terms cancel.
        let position = settle_polynomial(x0, self.position_s.abs(), rate, distance, position);
        let velocity = settle_polynomial(v0, self.velocity_s.abs(), rate, speed, velocity);
        if matches!(self.roots, Roots::Oscillating { .. }) {
            return position.max(velocity);
        }
        // Without oscillation the bounds above lose tightness where the
        // modes cancel; the motion itself is then searched below them.
        let acceleration = |t: f64| {
            -self.omega * self.omega * self.displacement(t) - 2.0 * self.a * self.velocity(t)
        };
        let position = settle_sampled(
            position,
            distance,
            |t| self.displacement(t),
            |t| self.velocity(t),
        );
        let velocity = settle_sampled(velocity, speed, |t| self.velocity(t), acceleration);
        position.max(velocity)
    }
}

impl Simulation for SpringSimulation {
    fn x(&self, time: f64) -> f64 {
        if before_start(time) {
            self.start
        } else if time >= self.rest_secs {
            self.end
        } else {
            saturate(self.end + self.displacement(time))
        }
    }

    fn dx(&self, time: f64) -> f64 {
        if before_start(time) {
            self.v0
        } else if time >= self.rest_secs {
            0.0
        } else {
            saturate(self.velocity(time))
        }
    }

    fn is_done(&self, time: f64) -> bool {
        time >= self.rest_secs
    }
}

// ---------------------------------------------------------------------------
// Rest-time envelopes
// ---------------------------------------------------------------------------

/// The bisection budget; each envelope is monotone on the searched interval.
const BISECTION_STEPS: u32 = 128;

/// A rest time is resolved to this many seconds (rounded up, so it stays
/// conservative); a frame is millions of times longer.
const REST_RESOLUTION_SECS: f64 = 1e-7;

/// The smallest `T` with `envelope(t) <= limit` for all `t >= T`, given that
/// `envelope` (supplied as its natural logarithm) is non-increasing from
/// `from` on and already within `limit` at `known` (pass `+inf` when no
/// such time is known). Returns `from` when the limit holds there and
/// `+inf` when no representable time satisfies it.
fn settle_monotone(
    from: f64,
    scale: f64,
    ln_limit: f64,
    known: f64,
    ln_envelope: impl Fn(f64) -> f64,
) -> f64 {
    if ln_envelope(from) <= ln_limit {
        return from;
    }
    let mut low = from;
    let mut high = if known.is_finite() {
        known
    } else {
        let mut high = from + scale;
        while ln_envelope(high) > ln_limit {
            low = high;
            high = from + 2.0 * (high - from);
            if !high.is_finite() {
                return f64::INFINITY;
            }
        }
        high
    };
    for _ in 0..BISECTION_STEPS {
        if high - low <= REST_RESOLUTION_SECS.max(high * f64::EPSILON) {
            break;
        }
        let middle = low + 0.5 * (high - low);
        if ln_envelope(middle) > ln_limit {
            low = middle;
        } else {
            high = middle;
        }
    }
    high
}

/// The smallest `t` in `(low, high]` with `past(t)`, to the rest resolution,
/// given `past` is false at `low`, true at `high` and monotone between.
fn bisect(mut low: f64, mut high: f64, past: impl Fn(f64) -> bool) -> f64 {
    for _ in 0..BISECTION_STEPS {
        if high - low <= REST_RESOLUTION_SECS.max(high * f64::EPSILON) {
            break;
        }
        let middle = low + 0.5 * (high - low);
        if past(middle) {
            high = middle;
        } else {
            low = middle;
        }
    }
    high
}

/// Rest time of `|f| <= limit` for a non-oscillating spring quantity `f`
/// with derivative `df`, at most `bound` (a valid rest time). Each of `f`
/// and `df` is a sum of two decaying exponentials (or `e^{-at}(p + q*t)`),
/// so `df` changes sign at most once; past that change `f` is monotone
/// toward zero and `|f|` decreases.
fn settle_sampled(bound: f64, limit: f64, f: impl Fn(f64) -> f64, df: impl Fn(f64) -> f64) -> f64 {
    if !(bound.is_finite() && bound > 0.0) {
        return bound;
    }
    let (initial, last) = (df(0.0), df(bound));
    if last == 0.0 || !(initial.is_finite() && last.is_finite()) {
        return bound;
    }
    let monotone_from = if initial == 0.0 || initial.signum() == last.signum() {
        0.0
    } else {
        bisect(0.0, bound, |t| df(t).signum() == last.signum())
    };
    if f(monotone_from).abs() <= limit {
        return monotone_from;
    }
    bisect(monotone_from, bound, |t| f(t).abs() <= limit)
}

/// A sample past the `f64` range, held at `±f64::MAX`.
fn saturate(value: f64) -> f64 {
    value.clamp(-f64::MAX, f64::MAX)
}

/// `ln(e^x + e^y)` without overflowing; `-inf` stands for a zero term.
fn ln_sum_exp(x: f64, y: f64) -> f64 {
    let (high, low) = if x >= y { (x, y) } else { (y, x) };
    if high == f64::NEG_INFINITY {
        high
    } else {
        high + (low - high).exp().ln_1p()
    }
}

/// Rest time of `e^{-rt}(p + q*t) <= limit`, `p, q >= 0`, `r > 0`, or `known`
/// when that is earlier (another valid bound of the same motion). Evaluated
/// in log space, so `p + q*t` may exceed the `f64` range.
fn settle_polynomial(p: f64, q: f64, rate: f64, limit: f64, known: f64) -> f64 {
    if p == 0.0 && q == 0.0 {
        return 0.0;
    }
    let (ln_p, ln_q) = (p.ln(), q.ln());
    let ln_limit = limit.ln();
    let ln_envelope = |t: f64| ln_sum_exp(ln_p, ln_q + t.ln()) - rate * t;
    // The envelope peaks at 1/r - p/q and decreases after it.
    let peak = (rate.recip() - (ln_p - ln_q).exp()).max(0.0);
    if ln_envelope(peak) <= ln_limit {
        return 0.0;
    }
    // This bound rests after its peak; `known` is earlier unless it is past
    // the peak and the envelope is already within the limit there.
    if known <= peak || ln_envelope(known) > ln_limit {
        return known;
    }
    settle_monotone(peak, rate.recip(), ln_limit, known, ln_envelope)
}

/// Rest time of `amplitude*e^{-rt} <= limit`.
fn settle_exponential(amplitude: f64, rate: f64, limit: f64) -> f64 {
    if amplitude <= limit {
        0.0
    } else {
        // A non-finite amplitude leaves the polynomial bound in charge.
        let time = (amplitude.ln() - limit.ln()) / rate;
        if time.is_nan() { f64::INFINITY } else { time }
    }
}

/// Rest time of `c_s*e^{λs*t} + c_f*e^{λf*t} <= limit`, each term given as
/// `(coefficient >= 0, exponent < 0)`.
fn settle_two_exponentials(slow: (f64, f64), fast: (f64, f64), limit: f64) -> f64 {
    let ((slow_amplitude, slow_rate), (fast_amplitude, fast_rate)) = (slow, fast);
    if !(slow_amplitude.is_finite() && fast_amplitude.is_finite()) {
        return f64::INFINITY;
    }
    if slow_amplitude == 0.0 && fast_amplitude == 0.0 {
        return 0.0;
    }
    let ln_envelope = |t: f64| {
        let first = slow_amplitude.ln() + slow_rate * t;
        let second = fast_amplitude.ln() + fast_rate * t;
        ln_sum_exp(first, second)
    };
    settle_monotone(
        0.0,
        (-slow_rate).recip(),
        limit.ln(),
        f64::INFINITY,
        ln_envelope,
    )
}

// ---------------------------------------------------------------------------
// Friction
// ---------------------------------------------------------------------------

/// Motion decelerating by drag: velocity `v0*drag^t`, coasting toward
/// its resting position, available through [`Simulation::x`] at infinite time.
///
/// It rests once the remaining glide is within the tolerance's distance (and
/// the speed under its velocity limit); from then on `x` is exactly
/// the resting position and `dx` is `0.0`.
#[derive(Debug, Clone, PartialEq)]
pub struct FrictionSimulation {
    drag: f64,
    drag_log: f64,
    position: f64,
    velocity: f64,
    final_x: f64,
    rest_secs: f64,
}

impl FrictionSimulation {
    /// Motion from `position` at `velocity` (units per second), losing all
    /// but `drag` (in the open range `(0, 1)`) of its velocity each second.
    ///
    /// # Errors
    ///
    /// [`SimulationError::OutOfRange`] for a finite `drag` outside `(0, 1)`,
    /// [`SimulationError::NonFinite`] for a NaN or infinite `drag`, `position`
    /// or `velocity`; [`SimulationError::Overflow`]
    /// when the resting position is not finite.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_animation::{FrictionSimulation, Simulation, SpeedLimit, Tolerance};
    ///
    /// let sim = FrictionSimulation::try_new(0.135, 0.0, 1000.0, Tolerance::try_new(0.5, SpeedLimit::Derived)?)?;
    /// let resting = sim.x(f64::INFINITY);
    /// assert!(resting > 0.0);
    /// assert!(sim.is_done(10.0));
    /// assert_eq!(sim.x(10.0), resting);
    /// assert!(FrictionSimulation::try_new(1.0, 0.0, 1.0, Tolerance::DEFAULT).is_err());
    /// # Ok::<(), flui_animation::SimulationError>(())
    /// ```
    pub fn try_new(
        drag: f64,
        position: f64,
        velocity: f64,
        tolerance: Tolerance,
    ) -> Result<Self, SimulationError> {
        if drag.is_nan() || drag <= 0.0 || drag >= 1.0 {
            return Err(refused(SimulationParameter::Drag, drag));
        }
        let position = finite(SimulationParameter::Position, position)?;
        let velocity = finite(SimulationParameter::Velocity, velocity)?;
        let drag_log = drag.ln();
        let final_x = representable(position - velocity / drag_log)?;
        // Remaining glide |v(t)/ln d| <= distance, and |v(t)| <= a fixed
        // limit. Compare in log space: distance * rate can underflow even
        // when the corresponding time to rest is finite and representable.
        let log_glide_limit = tolerance.distance.ln() + (-drag_log).ln();
        let log_speed_limit = match tolerance.speed {
            SpeedLimit::Derived => log_glide_limit,
            SpeedLimit::AtMost(limit) => limit.ln().min(log_glide_limit),
        };
        let log_speed = velocity.abs().ln();
        let rest_secs = if log_speed <= log_speed_limit {
            0.0
        } else {
            (log_speed_limit - log_speed) / drag_log
        };
        Ok(Self {
            drag,
            drag_log,
            position,
            velocity,
            final_x,
            rest_secs,
        })
    }

    /// The time at which the unrested motion passes `x`: `0.0` at the start,
    /// `+inf` for a position it never reaches (behind the start, at or past
    /// the resting position, or any position other than the start when
    /// the velocity is zero), NaN for a NaN `x`.
    #[must_use]
    pub fn time_at_x(&self, x: f64) -> f64 {
        if x.is_nan() {
            return f64::NAN;
        }
        if x == self.position {
            return 0.0;
        }
        // x(t) = x0 + v*(d^t - 1)/ln d, so t = ln(1 + ln d*(x - x0)/v)/ln d.
        // Scale by 0.5 when `x - self.position` overflows finite `f64` (e.g. near +-1e308).
        let delta = x - self.position;
        let ratio = if delta.is_finite() {
            self.drag_log * delta / self.velocity
        } else {
            self.drag_log * ((0.5 * x) - (0.5 * self.position)) / (0.5 * self.velocity)
        };
        let time = ratio.ln_1p() / self.drag_log;
        if time > 0.0 { time } else { f64::INFINITY }
    }

    fn glide(&self, time: f64) -> f64 {
        // exp_m1 keeps small displacements for drag near one or time near zero.
        self.position + self.velocity * (self.drag_log * time).exp_m1() / self.drag_log
    }

    fn speed(&self, time: f64) -> f64 {
        self.velocity * self.drag.powf(time)
    }
}

impl Simulation for FrictionSimulation {
    fn x(&self, time: f64) -> f64 {
        if before_start(time) {
            self.position
        } else if time >= self.rest_secs {
            self.final_x
        } else {
            self.glide(time)
        }
    }

    fn dx(&self, time: f64) -> f64 {
        if before_start(time) {
            self.velocity
        } else if time >= self.rest_secs {
            0.0
        } else {
            self.speed(time)
        }
    }

    fn is_done(&self, time: f64) -> bool {
        time >= self.rest_secs
    }
}

// ---------------------------------------------------------------------------
// Bounds
// ---------------------------------------------------------------------------

/// A finite, ordered position range `[min, max]`.
///
/// # Examples
///
/// ```
/// use flui_animation::SimulationBounds;
///
/// assert!(SimulationBounds::try_new(0.0, 100.0).is_ok());
/// assert!(SimulationBounds::try_new(100.0, 0.0).is_err());
/// assert!(SimulationBounds::try_new(0.0, f64::NAN).is_err());
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SimulationBounds {
    min: f64,
    max: f64,
}

impl SimulationBounds {
    /// The range `[min, max]`.
    ///
    /// # Errors
    ///
    /// [`SimulationError::InvalidBounds`] when either end is not finite or
    /// `min > max`.
    pub fn try_new(min: f64, max: f64) -> Result<Self, SimulationError> {
        if min.is_finite() && max.is_finite() && min <= max {
            Ok(Self { min, max })
        } else {
            Err(SimulationError::InvalidBounds { min, max })
        }
    }

    fn contains(self, x: f64) -> bool {
        self.min <= x && x <= self.max
    }
}

/// Friction confined to bounds: it stops at the bound it travels toward, or
/// where the friction rests if that comes first.
///
/// A clamping scroll uses it so a fling that would overshoot the content
/// stops at the edge.
#[derive(Debug, Clone, PartialEq)]
pub struct BoundedFrictionSimulation {
    friction: FrictionSimulation,
    bounds: SimulationBounds,
    rest_x: f64,
    rest_secs: f64,
}

impl BoundedFrictionSimulation {
    /// Friction from `position` at `velocity` with `drag`, confined to
    /// `bounds`.
    ///
    /// # Errors
    ///
    /// As [`FrictionSimulation::try_new`].
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_animation::{BoundedFrictionSimulation, Simulation, SimulationBounds, Tolerance};
    ///
    /// let bounds = SimulationBounds::try_new(0.0, 100.0)?;
    /// let sim = BoundedFrictionSimulation::try_new(0.135, 50.0, 8000.0, bounds, Tolerance::DEFAULT)?;
    /// assert!(sim.is_done(1.0));
    /// assert_eq!(sim.x(1.0), 100.0);
    /// # Ok::<(), flui_animation::SimulationError>(())
    /// ```
    pub fn try_new(
        drag: f64,
        position: f64,
        velocity: f64,
        bounds: SimulationBounds,
        tolerance: Tolerance,
    ) -> Result<Self, SimulationError> {
        let friction = FrictionSimulation::try_new(drag, position, velocity, tolerance)?;
        let bound = if velocity > 0.0 {
            bounds.max
        } else {
            bounds.min
        };
        let reach = if velocity == 0.0 {
            f64::INFINITY
        } else if (velocity > 0.0 && position >= bound) || (velocity < 0.0 && position <= bound) {
            0.0
        } else {
            friction.time_at_x(bound)
        };
        let (rest_x, rest_secs) = if reach < friction.rest_secs {
            (bound, reach)
        } else {
            (
                friction.final_x.clamp(bounds.min, bounds.max),
                friction.rest_secs,
            )
        };
        Ok(Self {
            friction,
            bounds,
            rest_x,
            rest_secs,
        })
    }
}

impl Simulation for BoundedFrictionSimulation {
    fn x(&self, time: f64) -> f64 {
        if before_start(time) {
            self.friction.position
        } else if time >= self.rest_secs {
            self.rest_x
        } else {
            self.friction
                .glide(time)
                .clamp(self.bounds.min, self.bounds.max)
        }
    }

    fn dx(&self, time: f64) -> f64 {
        if before_start(time) {
            self.friction.velocity
        } else if time >= self.rest_secs {
            0.0
        } else {
            self.friction.speed(time)
        }
    }

    fn is_done(&self, time: f64) -> bool {
        time >= self.rest_secs
    }
}

// ---------------------------------------------------------------------------
// BouncingScrollSimulation
// ---------------------------------------------------------------------------

/// A scroll fling with overscroll: friction inside the bounds; where the
/// friction would carry past an edge, a spring takes over at the edge with
/// the friction's velocity, overshoots and returns to rest exactly on the
/// edge. A start outside the bounds springs back to the nearest edge.
///
/// Position and velocity are continuous where the spring takes over.
#[derive(Debug, Clone, PartialEq)]
pub struct BouncingScrollSimulation {
    phase: BouncingPhase,
    rest_secs: f64,
}

#[derive(Debug, Clone, PartialEq)]
enum BouncingPhase {
    /// The friction rests inside the bounds.
    Friction(FrictionSimulation),
    /// The start is outside the bounds.
    Spring(SpringSimulation),
    /// Friction until `edge_secs`, then the edge spring.
    Handoff {
        friction: FrictionSimulation,
        spring: SpringSimulation,
        edge_secs: f64,
    },
}

impl BouncingScrollSimulation {
    /// A fling from `position` at `velocity` with friction `drag`, bouncing
    /// off `bounds` on `spring`, resting within `tolerance`.
    ///
    /// # Errors
    ///
    /// As [`FrictionSimulation::try_new`] and [`SpringSimulation::try_new`].
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_animation::{
    ///     BouncingScrollSimulation, Simulation, SimulationBounds, SpringDescription, Tolerance,
    /// };
    ///
    /// let spring = SpringDescription::with_damping_ratio(1.0, 500.0, 0.75)?;
    /// let bounds = SimulationBounds::try_new(0.0, 100.0)?;
    /// let sim = BouncingScrollSimulation::try_new(spring, 0.135, 90.0, 2000.0, bounds, Tolerance::DEFAULT)?;
    /// let overscroll = (1..200).map(|i| sim.x(f64::from(i) * 0.01)).fold(f64::MIN, f64::max);
    /// assert!(overscroll > 100.0);
    /// assert!(sim.is_done(10.0));
    /// assert_eq!(sim.x(10.0), 100.0);
    /// # Ok::<(), flui_animation::SimulationError>(())
    /// ```
    pub fn try_new(
        spring: SpringDescription,
        drag: f64,
        position: f64,
        velocity: f64,
        bounds: SimulationBounds,
        tolerance: Tolerance,
    ) -> Result<Self, SimulationError> {
        if drag.is_nan() || drag <= 0.0 || drag >= 1.0 {
            return Err(refused(SimulationParameter::Drag, drag));
        }
        let edge_spring =
            |edge, from, v| SpringSimulation::try_new(spring, from, edge, v, tolerance);
        let position = finite(SimulationParameter::Position, position)?;
        let phase = if position < bounds.min {
            BouncingPhase::Spring(edge_spring(bounds.min, position, velocity)?)
        } else if position > bounds.max {
            BouncingPhase::Spring(edge_spring(bounds.max, position, velocity)?)
        } else {
            let friction = FrictionSimulation::try_new(drag, position, velocity, tolerance)?;
            if bounds.contains(friction.final_x) {
                BouncingPhase::Friction(friction)
            } else {
                let edge = if friction.final_x > bounds.max {
                    bounds.max
                } else {
                    bounds.min
                };
                let edge_secs = friction.time_at_x(edge);
                let edge_secs = if edge_secs.is_finite() {
                    edge_secs
                } else {
                    friction.rest_secs
                };
                let spring = edge_spring(edge, edge, friction.speed(edge_secs))?;
                BouncingPhase::Handoff {
                    friction,
                    spring,
                    edge_secs,
                }
            }
        };
        let rest_secs = match &phase {
            BouncingPhase::Friction(friction) => friction.rest_secs,
            BouncingPhase::Spring(spring) => spring.rest_secs,
            BouncingPhase::Handoff {
                spring, edge_secs, ..
            } => representable(edge_secs + spring.rest_secs)?,
        };
        Ok(Self { phase, rest_secs })
    }
}

impl Simulation for BouncingScrollSimulation {
    fn x(&self, time: f64) -> f64 {
        match &self.phase {
            BouncingPhase::Friction(friction) => friction.x(time),
            BouncingPhase::Spring(spring) => spring.x(time),
            BouncingPhase::Handoff {
                friction,
                spring,
                edge_secs,
            } => {
                if before_start(time) {
                    friction.position
                } else if time >= self.rest_secs {
                    spring.end
                } else if time < *edge_secs {
                    friction.glide(time)
                } else {
                    spring.x(time - edge_secs)
                }
            }
        }
    }

    fn dx(&self, time: f64) -> f64 {
        match &self.phase {
            BouncingPhase::Friction(friction) => friction.dx(time),
            BouncingPhase::Spring(spring) => spring.dx(time),
            BouncingPhase::Handoff {
                friction,
                spring,
                edge_secs,
            } => {
                if before_start(time) {
                    friction.velocity
                } else if time >= self.rest_secs {
                    0.0
                } else if time < *edge_secs {
                    friction.speed(time)
                } else {
                    spring.dx(time - edge_secs)
                }
            }
        }
    }

    fn is_done(&self, time: f64) -> bool {
        time >= self.rest_secs
    }
}

#[cfg(test)]
mod bouncing_handoff_tests {
    use super::*;

    #[test]
    fn bouncing_scroll_handoff_is_at_rest_at_rest_secs_and_validates_drag_out_of_bounds() {
        let spring = SpringDescription::with_damping_ratio(1.0, 500.0, 0.75).expect("spring");
        let bounds = SimulationBounds::try_new(0.0, 100.0).expect("bounds");

        assert!(
            BouncingScrollSimulation::try_new(
                spring,
                f64::NAN,
                -10.0,
                0.0,
                bounds,
                Tolerance::DEFAULT,
            )
            .is_err(),
            "BouncingScrollSimulation::try_new must validate drag even when starting out of bounds"
        );
        assert!(
            BouncingScrollSimulation::try_new(spring, 1.5, 110.0, 0.0, bounds, Tolerance::DEFAULT,)
                .is_err(),
            "out-of-range drag >= 1.0 must be rejected out of bounds too"
        );

        // Search a handoff case where IEEE-754 `(edge_secs + spring.rest_secs) - edge_secs` rounds
        // below `spring.rest_secs`, or verify directly that at `rest_secs` the simulation rests at
        // the edge with zero velocity.
        let mut found_rounding_case = false;
        for step in 1..=200 {
            let drag = 0.9 + f64::from(step) * 0.00045;
            let bounds_far = SimulationBounds::try_new(0.0, 5_000.0).expect("bounds");
            let sim = BouncingScrollSimulation::try_new(
                spring,
                drag,
                0.0,
                1_200.0,
                bounds_far,
                Tolerance::DEFAULT,
            )
            .expect("sim");
            if let BouncingPhase::Handoff {
                spring: handoff_spring,
                edge_secs,
                ..
            } = &sim.phase
                && (sim.rest_secs - *edge_secs) < handoff_spring.rest_secs
            {
                found_rounding_case = true;
            }
            assert!(sim.is_done(sim.rest_secs));
            assert_eq!(
                sim.x(sim.rest_secs),
                5_000.0,
                "at rest_secs, x(rest_secs) must equal the resting bound (step={step})"
            );
            assert_eq!(
                sim.dx(sim.rest_secs),
                0.0,
                "at rest_secs, dx(rest_secs) must be 0.0 (step={step})"
            );
        }
        assert!(
            found_rounding_case,
            "the sweep must include at least one IEEE-754 rounding handoff case"
        );
    }

    #[test]
    fn bouncing_scroll_near_boundary_handoff_is_continuous_at_t_zero() {
        let spring = SpringDescription::with_damping_ratio(1.0, 500.0, 0.75).expect("spring");
        let drag: f64 = 0.135;
        // Start at `-1_000_000.0` aiming just past `0.0`: `final_x` near `1.0` has ULP `2^-52`
        // while `edge_max - position` near `1_000_001.0` has ULP `2^-33`, so `edge_max < final_x`
        // rounds `edge_max - position` above `-velocity / ln(drag)` and makes `time_at_x` `+inf`.
        let position = -1_000_000.0;
        let mut tested = 0;
        for step in 1..=64 {
            let target_final = 1.0 + f64::from(step) * 1e-11;
            let velocity = -(target_final - position) * drag.ln();
            let friction =
                FrictionSimulation::try_new(drag, position, velocity, Tolerance::DEFAULT)
                    .expect("f");
            let edge_max = f64::from_bits(friction.final_x.to_bits() - 16);
            if !edge_max.is_finite()
                || edge_max >= friction.final_x
                || friction.time_at_x(edge_max).is_finite()
            {
                continue;
            }
            tested += 1;
            let bounds = SimulationBounds::try_new(position, edge_max).expect("bounds");
            let sim = BouncingScrollSimulation::try_new(
                spring,
                drag,
                position,
                velocity,
                bounds,
                Tolerance::DEFAULT,
            )
            .expect("sim");

            let early = sim.x(1e-6);
            assert!(
                (early - position).abs() < 10.0,
                "x(1e-6) must stay continuous near start position {position} instead of teleporting 1e6 px to edge {edge_max}: got {early}"
            );
        }
        assert!(
            tested > 0,
            "sweep must exercise at least one boundary rounding handoff where time_at_x is +inf"
        );
    }

    #[test]
    fn settle_two_exponentials_handles_neg_infinity_underflow() {
        // When both log terms underflow to `-inf`, `ln_sum_exp` must return
        // `-inf` rather than `(-inf) + ((-inf) - (-inf)).exp().ln_1p() == NaN`.
        assert_eq!(
            ln_sum_exp(f64::NEG_INFINITY, f64::NEG_INFINITY),
            f64::NEG_INFINITY
        );
        // Exercise `settle_two_exponentials` with an initial envelope above
        // `limit` so `settle_monotone` enters bisection at `t > 0` where both
        // terms underflow to `-inf`.
        let rest = settle_two_exponentials((0.0, -1e-20), (1.0, -1e300), 1e-12);
        assert!(rest.is_finite(), "rest time must be finite, got {rest}");
        assert!(rest >= 0.0, "rest time must be non-negative, got {rest}");
    }
}
