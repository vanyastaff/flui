//! A way ahead in samples: what a run on the UI thread knows of its next moments, for the raster
//! side to go along.

use std::num::NonZeroU64;
use std::sync::Arc;
use std::time::Duration;

use super::{TrackError, TrackSample, TrackTime};

/// The refresh of a 60 Hz display, rounded up.
const FRAME: Duration = Duration::from_millis(17);

/// How far a value goes from where it stands, in samples at even steps of time (ADR-0639 §1).
///
/// Before its start and at [`TrackTime::REST`] the value has gone nowhere; after the last sample it
/// stays there. Between two samples it follows the cubic that has their values and speeds, kept
/// within the two values, so it does not leave a place where a run stops at once.
///
/// ```rust
/// use std::time::Duration;
///
/// use flui_layer::{PathTrack, TrackSample, TrackTime};
///
/// let at = |value| TrackSample { value, velocity: 1000.0 };
/// let start = TrackTime::from_nanos(0);
/// let step = Duration::from_millis(16);
/// let path = PathTrack::try_new(start, step, [at(0.0), at(16.0), at(32.0)])?;
/// let half = start.saturating_add(Duration::from_millis(24));
/// assert!((path.gone_at(half) - 24.0).abs() < 1e-9);
/// assert_eq!(path.gone_at(start.saturating_add(Duration::from_secs(1))), 32.0);
/// assert_eq!(path.gone_at(TrackTime::REST), 0.0);
/// # Ok::<(), flui_layer::TrackError>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct PathTrack {
    start: TrackTime,
    step: NonZeroU64,
    /// At least one. Shared: the layers of one frame that follow the path hold the same samples.
    samples: Arc<[TrackSample]>,
    /// What [`Self::extent`] answers: a frame asks it for each layer that follows the path.
    extent: (f64, f64),
    /// How far apart the frames of the window are.
    interval: Duration,
    /// See [`Self::with_frames_on_demand`].
    spare: Option<Duration>,
}

impl PathTrack {
    /// The way from `start` on through `samples`, `step` apart, the first of them at `start`.
    /// Samples at the end that repeat the value before them are left out, so the path settles where
    /// the value does.
    ///
    /// # Errors
    /// [`TrackError::NonFinite`] for a sample that is not finite, [`TrackError::Duration`] for no
    /// sample or a step of no time, [`TrackError::NeverRests`] for a path past the end of the
    /// timeline.
    pub fn try_new(
        start: TrackTime,
        step: Duration,
        samples: impl AsRef<[TrackSample]>,
    ) -> Result<Self, TrackError> {
        let samples = samples.as_ref();
        if !samples.iter().all(|sample| sample.is_finite()) {
            return Err(TrackError::NonFinite);
        }
        let last = samples.last().ok_or(TrackError::Duration)?.value;
        let moving =
            (samples.iter().rposition(|sample| sample.value != last)).map_or(0, |at| at + 1);
        let samples = &samples[..=moving];
        let extent = samples.iter().fold((0.0, 0.0), |(least, most), sample| {
            (sample.value.min(least), sample.value.max(most))
        });
        let step = u64::try_from(step.as_nanos())
            .ok()
            .and_then(NonZeroU64::new)
            .ok_or(TrackError::Duration)?;
        let path = Self {
            start,
            step,
            samples: Arc::from(samples),
            extent,
            interval: FRAME,
            spare: None,
        };
        if path.settles_at() == TrackTime::REST {
            return Err(TrackError::NeverRests);
        }
        Ok(path)
    }

    /// The path in a window that shows a frame every `interval`, rather than at 60 Hz.
    #[must_use]
    pub const fn with_frames_every(mut self, interval: Duration) -> Self {
        self.interval = interval;
        self
    }

    /// The path of a run that the tree makes a frame of only when the window could not go on by itself
    /// for `spare` more ([`ScrollTrack::next_frame_at`](super::ScrollTrack::next_frame_at)), rather
    /// than at each interval.
    #[must_use]
    pub const fn with_frames_on_demand(mut self, spare: Duration) -> Self {
        self.spare = Some(spare);
        self
    }

    /// How far apart the frames of the window are.
    pub(crate) const fn interval(&self) -> Duration {
        self.interval
    }

    /// See [`Self::with_frames_on_demand`].
    pub(crate) const fn spare(&self) -> Option<Duration> {
        self.spare
    }

    /// When the value begins to go.
    #[must_use]
    pub const fn start(&self) -> TrackTime {
        self.start
    }

    /// How far the value has gone at `at`.
    #[must_use]
    pub fn gone_at(&self, at: TrackTime) -> f64 {
        if at == TrackTime::REST || at < self.start {
            return 0.0;
        }
        let since = at.0 - self.start.0;
        let before = usize::try_from(since / self.step).unwrap_or(usize::MAX);
        let last = self.samples[self.samples.len() - 1].value;
        let Some([a, b]) = before
            .checked_add(2)
            .and_then(|end| self.samples.get(before..end))
        else {
            return last;
        };
        #[expect(
            clippy::cast_precision_loss,
            reason = "a part of one step, in nanoseconds, is exact in an f64"
        )]
        let (part, step) = (
            (since % self.step) as f64 / self.step.get() as f64,
            self.step.get() as f64 * 1e-9,
        );
        let rest = 1.0 - part;
        let value = a.value * rest * rest * (1.0 + 2.0 * part)
            + b.value * part * part * (3.0 - 2.0 * part)
            + step * part * rest * (a.velocity * rest - b.velocity * part);
        value.max(a.value.min(b.value)).min(a.value.max(b.value))
    }

    /// How fast the value goes at `at`, in its units a second: between two samples a part of each, and
    /// past the last one as there, since the run the samples are of may go on.
    #[must_use]
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a number of steps, not below zero; past the last sample each one is the last"
    )]
    pub fn velocity_at(&self, at: TrackTime) -> f64 {
        if at == TrackTime::REST || at < self.start {
            return 0.0;
        }
        let steps = (at.0 - self.start.0) as f64 / self.step.get() as f64;
        let last = self.samples.len() - 1;
        let before = (steps as usize).min(last);
        let part = (steps - before as f64).min(1.0);
        let [a, b] = [before, (before + 1).min(last)].map(|index| self.samples[index].velocity);
        a + (b - a) * part
    }

    /// The first time from which the value stays where it is.
    #[must_use]
    pub fn settles_at(&self) -> TrackTime {
        self.time_of(self.samples.len() - 1)
    }

    /// The last time of the path up to which the value stays between `least` and `most`, as far as its
    /// samples tell. `None` where it never leaves them.
    pub(crate) fn stays_until(&self, least: f64, most: f64) -> Option<TrackTime> {
        let left = (self.samples.iter())
            .position(|sample| sample.value < least || sample.value > most)?
            .saturating_sub(1);
        Some(self.time_of(left))
    }

    /// Whether the value stands still once the path has ended, rather than goes on where the path does
    /// not tell.
    pub(crate) fn comes_to_rest(&self) -> bool {
        (self.samples.last()).is_none_or(|last| last.velocity == 0.0)
    }

    fn time_of(&self, sample: usize) -> TrackTime {
        let steps = u64::try_from(sample).unwrap_or(u64::MAX);
        TrackTime((self.start.0).saturating_add(steps.saturating_mul(self.step.get())))
    }

    /// The least and the greatest the value is at, as far from where it stands now.
    #[must_use]
    pub const fn extent(&self) -> (f64, f64) {
        self.extent
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEP: Duration = Duration::from_millis(16);

    fn coast(seconds: f64) -> TrackSample {
        // A friction coast at 4000 px a second that keeps 0.135 of its speed each second.
        let drag = 0.135_f64;
        TrackSample {
            value: 4000.0 * (drag.powf(seconds) - 1.0) / drag.ln(),
            velocity: 4000.0 * drag.powf(seconds),
        }
    }

    fn path(samples: impl AsRef<[TrackSample]>) -> PathTrack {
        PathTrack::try_new(TrackTime::from_nanos(1_000), STEP, samples).expect("a path")
    }

    #[test]
    fn stands_within_a_thousandth_of_the_run_it_samples() {
        let samples = (0..16_u32).map(|at| coast((STEP * at).as_secs_f64()));
        let path = path(samples.collect::<Vec<_>>());
        for millis in 0..=240_u32 {
            let passed = Duration::from_millis(millis.into());
            let there = path.gone_at(path.start().saturating_add(passed));
            let run = coast(passed.as_secs_f64()).value;
            assert!(
                (there - run).abs() < 1e-3,
                "{there} for {run} at {millis} ms"
            );
        }
    }

    #[test]
    fn does_not_pass_a_place_where_the_run_stops_at_once() {
        let fast = |value| TrackSample {
            value,
            velocity: 4000.0,
        };
        let path = path([fast(0.0), fast(10.0), TrackSample::resting(10.0)]);
        for millis in 0..40 {
            let at = path.start().saturating_add(Duration::from_millis(millis));
            assert!((0.0..=10.0).contains(&path.gone_at(at)));
        }
        assert_eq!(path.settles_at(), path.start().saturating_add(STEP));
        assert_eq!(path.extent(), (0.0, 10.0));
    }

    #[test]
    fn goes_nowhere_before_its_start_and_at_rest() {
        let path = path([TrackSample::resting(0.0), TrackSample::resting(5.0)]);
        assert_eq!(path.gone_at(TrackTime::ZERO), 0.0);
        assert_eq!(path.gone_at(TrackTime::REST), 0.0);
        assert_eq!(path.gone_at(path.settles_at()), 5.0);
    }

    #[test]
    fn keeps_the_speed_of_the_run_it_samples() {
        let samples = (0..16_u32).map(|at| coast((STEP * at).as_secs_f64()));
        let path = path(samples.collect::<Vec<_>>());
        let speed =
            |millis| path.velocity_at(path.start().saturating_add(Duration::from_millis(millis)));
        for millis in [0, 7, 100, 239] {
            let run = coast(Duration::from_millis(millis).as_secs_f64()).velocity;
            assert!(
                (speed(millis) - run).abs() < 1.0,
                "{} for {run} at {millis} ms",
                speed(millis)
            );
        }
        assert_eq!(speed(900), speed(240), "the run may go on");
        assert_eq!(path.velocity_at(TrackTime::ZERO), 0.0);
        assert_eq!(path.velocity_at(TrackTime::REST), 0.0);
    }

    #[test]
    fn refuses_what_is_no_path() {
        let of = |start, step, samples: &[TrackSample]| {
            PathTrack::try_new(TrackTime::from_nanos(start), step, samples).err()
        };
        let still = TrackSample::resting(0.0);
        let far = TrackSample::resting(1.0);
        let nan = TrackSample::resting(f64::NAN);
        assert_eq!(of(0, STEP, &[]), Some(TrackError::Duration));
        assert_eq!(of(0, Duration::ZERO, &[still]), Some(TrackError::Duration));
        assert_eq!(of(0, STEP, &[still, nan]), Some(TrackError::NonFinite));
        assert_eq!(
            of(u64::MAX - 1, STEP, &[still, far]),
            Some(TrackError::NeverRests)
        );
    }
}
