//! A motion that repeats without end (ADR-0439 §1).

use std::num::{NonZeroU32, NonZeroU64};
use std::time::Duration;

use super::{CubicBezier, CubicBezierTrack, TrackError, TrackSample, TrackTime};

/// A value that goes evenly from one end to the other in a period, returns at once and goes again,
/// for as long as the scene states it: a turning spinner, a band of light that sweeps.
///
/// It never settles ([`settles_at`](Self::settles_at) is [`TrackTime::REST`]). A reader that names no time
/// reads the end each round starts from. The place in the period is taken
/// from whole nanoseconds, so a motion that ran for a month is as even as one that began.
///
/// ```rust
/// use std::num::NonZeroU32;
/// use std::time::Duration;
///
/// use flui_layer::{RepeatTrack, TrackTime};
///
/// let start = TrackTime::from_nanos(0);
/// let turn = RepeatTrack::try_new(start, Duration::from_secs(1), 0.0, 1.0)?;
/// let at = |millis| start.saturating_add(Duration::from_millis(millis));
/// assert_eq!(turn.evaluate(at(250)).value, 0.25);
/// assert_eq!(turn.evaluate(at(7_250)).value, 0.25);
///
/// let ticks = turn.stepped(NonZeroU32::new(8).expect("not zero"));
/// assert_eq!(ticks.evaluate(at(249)).value, 0.125);
/// assert_eq!(ticks.evaluate(at(250)).value, 0.25);
/// # Ok::<(), flui_layer::TrackError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RepeatTrack {
    start: TrackTime,
    /// How far into a round it is at its start, in nanoseconds.
    into: u64,
    /// In nanoseconds.
    period: NonZeroU64,
    from: f64,
    to: f64,
    /// How many places it stands at in a period; `None` for an even motion.
    steps: Option<NonZeroU32>,
}

impl RepeatTrack {
    /// A value that leaves `from` at `start` and nears `to` over each `period`.
    ///
    /// # Errors
    /// [`TrackError::NonFinite`] for a value or a speed that is not finite, and
    /// [`TrackError::Duration`] for no period, or one longer than the timeline.
    pub fn try_new(
        start: TrackTime,
        period: Duration,
        from: f64,
        to: f64,
    ) -> Result<Self, TrackError> {
        let nanos = u64::try_from(period.as_nanos()).ok();
        let nanos = nanos
            .and_then(NonZeroU64::new)
            .ok_or(TrackError::Duration)?;
        let speed = (to - from) / period.as_secs_f64();
        if !(from.is_finite() && to.is_finite() && speed.is_finite()) {
            return Err(TrackError::NonFinite);
        }
        Ok(Self {
            start,
            into: 0,
            period: nanos,
            from,
            to,
            steps: None,
        })
    }

    /// The motion as if it had run for `ahead` at its start, which need not lie on the timeline: one
    /// that goes on from a place inside a round.
    #[must_use]
    pub fn advanced(mut self, ahead: Duration) -> Self {
        let whole = ahead.as_nanos() + u128::from(self.into);
        let into = whole % u128::from(self.period.get());
        self.into = u64::try_from(into).expect("BUG: a remainder is less than its period");
        self
    }

    /// The motion in `steps` places evenly apart, each held for its share of the period, in place of
    /// an even one. The first is the end it starts from; the other end is never reached, as it is
    /// the first place of the next round.
    #[must_use]
    pub const fn stepped(mut self, steps: NonZeroU32) -> Self {
        self.steps = Some(steps);
        self
    }

    /// The value and its velocity at `at`. A stepped motion stands still between its steps.
    #[must_use]
    pub fn evaluate(&self, at: TrackTime) -> TrackSample {
        if at == TrackTime::REST {
            return TrackSample::resting(self.from);
        }
        let ran = at.as_nanos().saturating_sub(self.start.as_nanos());
        let passed =
            (u128::from(ran % self.period) + u128::from(self.into)) % u128::from(self.period.get());
        let passed = u64::try_from(passed).expect("BUG: a remainder is less than its period");
        let seconds = self.period().as_secs_f64();
        let span = self.to - self.from;
        match self.steps {
            None if at < self.start => TrackSample::resting(self.place(passed)),
            None => TrackSample {
                value: self.place(passed),
                velocity: span / seconds,
            },
            Some(steps) => {
                // In whole numbers, so that a step begins on its nanosecond.
                let step =
                    u128::from(passed) * u128::from(steps.get()) / u128::from(self.period.get());
                let step = u32::try_from(step).unwrap_or(steps.get() - 1);
                TrackSample::resting(self.from + span * (f64::from(step) / f64::from(steps.get())))
            }
        }
    }

    /// Where an even motion is `passed` nanoseconds into a round.
    fn place(&self, passed: u64) -> f64 {
        let share = Duration::from_nanos(passed).as_secs_f64() / self.period().as_secs_f64();
        self.from + (self.to - self.from) * share
    }

    /// How long a round takes.
    #[must_use]
    pub const fn period(&self) -> Duration {
        Duration::from_nanos(self.period.get())
    }

    /// Never: [`TrackTime::REST`].
    #[must_use]
    pub const fn settles_at(&self) -> TrackTime {
        TrackTime::REST
    }

    /// The end the motion starts from, which stands for it where no time is named.
    #[must_use]
    pub const fn rest(&self) -> f64 {
        self.from
    }

    /// Both ends of the motion, the lesser first.
    #[must_use]
    pub const fn extent(&self) -> (f64, f64) {
        (self.from.min(self.to), self.from.max(self.to))
    }

    /// This motion with its values multiplied by `factor`.
    pub(super) fn try_scaled(&self, factor: f64) -> Result<Self, TrackError> {
        let scaled = Self::try_new(
            self.start,
            self.period(),
            self.from * factor,
            self.to * factor,
        )?;
        Ok(Self {
            into: self.into,
            steps: self.steps,
            ..scaled
        })
    }

    /// The motion that ends this one: from `from` at `start` it comes to rest at `to` a period
    /// later.
    pub(super) fn try_ending(
        &self,
        start: TrackTime,
        from: TrackSample,
        to: f64,
    ) -> Result<CubicBezierTrack, TrackError> {
        CubicBezierTrack::try_continuing_from(CubicBezier::LINEAR, start, self.period(), from, to)
    }
}
