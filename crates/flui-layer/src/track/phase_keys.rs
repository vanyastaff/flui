//! `PhaseKeys`: a value that goes from key to key over the phase of a round.

use std::sync::Arc;

use super::TrackError;
use super::bezier::{CubicBezier, cubic_through};

/// Refuses a value that is not finite.
fn finite(values: impl IntoIterator<Item = f64>) -> Result<(), TrackError> {
    let mut values = values.into_iter();
    values
        .all(f64::is_finite)
        .then_some(())
        .ok_or(TrackError::NonFinite)
}

/// The most legs a round may have.
const MOST_LEGS: usize = 16;

/// A value over the phase of a round, from key to key (ADR-0605 §1).
///
/// The phase goes from 0 to 1 once a round and comes from elsewhere, so several values may be read by
/// one. A leg eases to its value by a curve, [rests](PhaseLeg::rest) or, where it ends as it starts,
/// jumps; at a jump the value is the one after it. Past its last leg the value stays.
///
/// ```rust
/// use flui_layer::{CubicBezier, PhaseKeys, PhaseLeg};
///
/// // A quarter of the way in a fifth of the round, then a rest, and all the while evenly once round.
/// let turn = PhaseKeys::try_new(0.0, [PhaseLeg::to(0.2, 0.25, CubicBezier::LINEAR), PhaseLeg::rest(1.0)])?
///     .try_with_even(1.0)?;
/// assert!((turn.value_at(0.2) - 0.45).abs() < 1e-12);
/// assert!((turn.value_at(0.6) - 0.85).abs() < 1e-12);
/// assert_eq!(turn.value_at(1.0), 1.25);
/// # Ok::<(), flui_layer::TrackError>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct PhaseKeys(Arc<Keys>);

#[derive(Debug, PartialEq)]
struct Keys {
    start: f64,
    legs: Vec<Leg>,
}

/// A leg of [`PhaseKeys`] to be: where it ends and how it goes there.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PhaseLeg {
    until: f64,
    /// The value it ends with; `None` for the one it starts with.
    to: Option<f64>,
    curve: CubicBezier,
}

impl PhaseLeg {
    /// Eases to `value` by `curve` until the phase `until`.
    #[must_use]
    pub const fn to(until: f64, value: f64, curve: CubicBezier) -> Self {
        Self {
            until,
            to: Some(value),
            curve,
        }
    }

    /// Stays until the phase `until`.
    #[must_use]
    pub const fn rest(until: f64) -> Self {
        Self {
            until,
            to: None,
            curve: CubicBezier::LINEAR,
        }
    }
}

/// A leg as a curve whose value controls are in the unit of the value, so that an even motion is added
/// to it by moving them, whatever the leg goes through.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Leg {
    until: f64,
    times: CubicBezier,
    /// Its value at the four controls.
    values: [f64; 4],
}

impl PhaseKeys {
    /// Starts a round at `start` and goes by `legs`, in order.
    ///
    /// # Errors
    /// [`TrackError::Keys`] for a leg that ends before the one before it, before 0 or past 1, or for
    /// more than 16 legs, and [`TrackError::NonFinite`] for a value that is not finite.
    pub fn try_new(
        start: f64,
        legs: impl IntoIterator<Item = PhaseLeg>,
    ) -> Result<Self, TrackError> {
        finite([start])?;
        let (mut from, mut value) = (0.0, start);
        let mut placed = Vec::new();
        for leg in legs {
            // A phase that is not a number is in no range.
            if placed.len() == MOST_LEGS || !(from..=1.0).contains(&leg.until) {
                return Err(TrackError::Keys);
            }
            let to = leg.to.unwrap_or(value);
            let values = leg.curve.values_between(value, to);
            finite(values)?;
            placed.push(Leg {
                until: leg.until,
                times: leg.curve,
                values,
            });
            (from, value) = (leg.until, to);
        }
        Ok(Self(Arc::new(Keys {
            start,
            legs: placed,
        })))
    }

    /// A value that stands.
    ///
    /// # Errors
    /// [`TrackError::NonFinite`] for a value that is not finite.
    pub fn try_constant(value: f64) -> Result<Self, TrackError> {
        Self::try_new(value, [])
    }

    /// These with an even motion of `total` over the round added.
    ///
    /// # Errors
    /// [`TrackError::NonFinite`] for a sum that is not finite.
    pub fn try_with_even(&self, total: f64) -> Result<Self, TrackError> {
        let mut from = 0.0;
        let mut legs = self.0.legs.clone();
        let last = legs
            .last()
            .map_or((0.0, self.0.start), |leg| (leg.until, leg.values[3]));
        if last.0 < 1.0 {
            // The even motion goes on after the last key.
            legs.push(Leg {
                until: 1.0,
                times: CubicBezier::LINEAR,
                values: [last.1; 4],
            });
        }
        for leg in &mut legs {
            // The controls lie at these phases, so an even motion moves each by its share: the sum of the
            // two is this curve and no approximation of it.
            for (value, time) in leg.values.iter_mut().zip(leg.times.times()) {
                *value += total * (from + (leg.until - from) * time);
            }
            finite(leg.values)?;
            from = leg.until;
        }
        Ok(Self(Arc::new(Keys {
            start: self.0.start,
            legs,
        })))
    }

    /// The value at `phase`, which is held to `0.0..=1.0`; one that is not a number is the start.
    #[must_use]
    pub fn value_at(&self, phase: f64) -> f64 {
        let phase = phase.clamp(0.0, 1.0);
        if phase.is_nan() {
            return self.0.start;
        }
        let mut from = 0.0;
        for leg in &self.0.legs {
            if phase < leg.until {
                let share = (phase - from) / (leg.until - from);
                return cubic_through(leg.values, leg.times.parameter_at(share));
            }
            from = leg.until;
        }
        self.0.legs.last().map_or(self.0.start, |leg| leg.values[3])
    }
}
