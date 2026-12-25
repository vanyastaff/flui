//! The hand-over from a run under way to the one that takes its place, by one rule whoever
//! draws either: an [`AnimatedValue`](crate::AnimatedValue) or the raster side, from a motion track (ADR-0439 §2).

use std::time::Duration;

use crate::MotionSpec;
use crate::motion_value::AnimationVector;
use crate::retarget::{CurveLength, Reversal, eased_progress};

/// A run at one moment of it.
#[derive(Debug, Clone, Copy)]
pub struct Underway<'a, V> {
    /// The value shown.
    pub value: V,
    /// Its rate of change per second.
    pub velocity: V,
    /// Where the run goes.
    pub target: V,
    /// How it goes there.
    pub motion: &'a MotionSpec,
    /// What a run that turns it back shortens by.
    pub reversal: Reversal<V>,
    /// How long the whole run takes, where it follows a curve.
    pub deadline: Option<Duration>,
    /// How long it has run.
    pub elapsed: Duration,
    /// Whether it is over.
    pub settled: bool,
}

/// Where and how the next run starts.
#[derive(Debug, Clone, Copy)]
pub struct Turn<V> {
    /// The value it starts from.
    pub value: V,
    /// The velocity it starts with, per second.
    pub velocity: V,
    /// What a run that turns it back shortens by.
    pub reversal: Reversal<V>,
    /// What is left of the last run's deadline, which this one keeps.
    pub(crate) remaining: Option<Duration>,
}

impl<V: AnimationVector> Underway<'_, V> {
    /// The run to `goal` by `motion` that takes this one's place; `None` where this one is
    /// already that run, or over at that place.
    ///
    /// It starts from the value and the velocity shown. One that turns back to where this one
    /// came from is shortened ([`Reversal::interrupt`]), and one that changes the curve alone
    /// arrives when this one would have. May call the curve of this run, which is user code.
    pub fn turn(&self, goal: V, motion: &MotionSpec) -> Option<Turn<V>> {
        let stays = goal.as_ref() == self.target.as_ref();
        if stays && (self.settled || motion == self.motion) {
            return None;
        }
        if self.settled {
            return Some(Turn::resting(self.value));
        }
        let mut turn = Turn {
            velocity: self.velocity,
            ..Turn::resting(self.value)
        };
        if stays {
            // However little is left: flooring it would end a moving run with a jump.
            if let (
                MotionSpec::Curve { duration: new, .. },
                MotionSpec::Curve { duration: old, .. },
            ) = (motion, self.motion)
                && new == old
            {
                turn.remaining = self
                    .deadline
                    .map(|deadline| deadline.saturating_sub(self.elapsed));
            }
        } else if let MotionSpec::Curve { curve, .. } = self.motion {
            let whole = self.deadline.unwrap_or(Duration::ZERO).as_secs_f64();
            turn.reversal = self.reversal.interrupt(self.value, goal, motion, || {
                eased_progress(curve, self.elapsed.as_secs_f64(), whole)
                    .map(|eased| (self.target, eased))
            });
        }
        Some(turn)
    }
}

impl<V: AnimationVector> Turn<V> {
    /// A run from rest at `value`.
    #[must_use]
    pub fn resting(value: V) -> Self {
        Self {
            value,
            velocity: V::ZERO,
            reversal: Reversal::from_start(value),
            remaining: None,
        }
    }

    /// How long a run along a curve of `duration` takes from here; `None` where it jumps to
    /// its target ([`MotionSpec::is_immediate`]).
    #[must_use]
    pub fn length(&self, duration: Duration) -> Option<Duration> {
        match self.remaining {
            Some(remaining) => Some(remaining),
            None => self.reversal.run_length(duration),
        }
    }

    pub(crate) fn curve_length(&self) -> CurveLength {
        self.remaining.map_or(
            CurveLength::Scaled(self.reversal.shortening()),
            CurveLength::Remaining,
        )
    }
}
