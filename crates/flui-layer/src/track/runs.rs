//! A motion as a sum of runs, the rule of a hand-over between them in one place.

use std::f64::consts::TAU;
use std::fmt::Debug;
use std::iter::zip;
use std::sync::Arc;
use std::time::Duration;

use super::{
    CubicBezier, CubicBezierTrack, MotionTrack, RepeatTrack, TrackError, TrackSample, TrackTime,
};

/// How far a weight of one moves one element of a value.
pub(super) trait RunWay: Copy + Debug + PartialEq {
    /// No way at all.
    const NONE: Self;

    /// With `share` of `other` added.
    #[must_use]
    fn plus(self, other: &Self, share: f64) -> Self;
}

/// What moves a value away from where it rests: runs, each of which moves every element its own way
/// by one weight. They add up.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Runs<W>(Vec<Run<W>>);

#[derive(Debug, Clone, PartialEq)]
struct Run<W> {
    ways: Arc<[W]>,
    weight: Weight,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Weight {
    Track(MotionTrack),
    /// Evenly from the one end to the other, and again.
    Round(RepeatTrack),
    /// There and back once a round, slowest at both ends.
    Sway(RepeatTrack),
}

impl Weight {
    pub(super) fn at(&self, at: TrackTime) -> f64 {
        match self {
            Self::Track(track) => sample(track, at).value,
            Self::Round(rounds) => rounds.evaluate(at).value,
            Self::Sway(rounds) => {
                let share = rounds.evaluate(at).value.rem_euclid(1.0);
                0.5 - 0.5 * (TAU * share).cos()
            }
        }
    }

    pub(super) fn settles_at(&self) -> TrackTime {
        match self {
            Self::Track(track) => track.settles_at(),
            Self::Round(rounds) | Self::Sway(rounds) => rounds.settles_at(),
        }
    }
}

/// `track` at `at`, within what a value can be moved by: a curve may have controls so far
/// out that its value is past what a number holds.
fn sample(track: &MotionTrack, at: TrackTime) -> TrackSample {
    let held = |number: f64| {
        if number.is_nan() {
            0.0
        } else {
            number.clamp(-1e9, 1e9)
        }
    };
    let TrackSample { value, velocity } = track.evaluate(at);
    TrackSample {
        value: held(value),
        velocity: held(velocity),
    }
}

/// Whether `fade` can take one value out as another is sent for at `at`: it goes from one to zero.
///
/// # Errors
/// [`TrackError::Fade`] where it is elsewhere than at one at `at`, rests elsewhere than at zero, or
/// never rests.
pub(super) fn check_fade(fade: &MotionTrack, at: TrackTime) -> Result<(), TrackError> {
    let first = fade.evaluate(at).value;
    // The closed form of a spring rounds, at its start too.
    let begins = (first - 1.0).abs() <= 1e-9;
    if !begins || fade.rest() != 0.0 || fade.settles_at() == TrackTime::REST {
        return Err(TrackError::Fade);
    }
    Ok(())
}

impl<W: RunWay> Runs<W> {
    pub(super) const NONE: Self = Self(Vec::new());

    /// The most runs a value is sent on at once, sways aside.
    const MOST_SENT: usize = 8;

    /// With a run from `ways` off its new rest to none by `fade`, beside what is left of those before
    /// at `at`; no run for no ways.
    ///
    /// # Errors
    /// [`TrackError::Fade`] for a `fade` that is elsewhere than at one at `at`, rests elsewhere than at
    /// zero, or never rests.
    pub(super) fn sent(
        &self,
        ways: Option<Arc<[W]>>,
        at: TrackTime,
        fade: MotionTrack,
    ) -> Result<Self, TrackError> {
        check_fade(&fade, at)?;
        let mut runs = self.left_at(at, fade.settles_at());
        runs.extend(ways.map(|ways| Run {
            ways,
            weight: Weight::Track(fade),
        }));
        Ok(Self(runs))
    }

    /// With one more run, there and back by `rounds`.
    pub(super) fn swaying(&self, ways: Arc<[W]>, rounds: RepeatTrack) -> Self {
        let mut runs = self.0.clone();
        runs.push(Run {
            ways,
            weight: Weight::Sway(rounds),
        });
        Self(runs)
    }

    pub(super) fn is_still(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn settles_at(&self) -> TrackTime {
        (self.0.iter())
            .map(|run| run.weight.settles_at())
            .fold(TrackTime::ZERO, TrackTime::max)
    }

    /// Whether they move the value otherwise at `to` than at `from`: a comparison of the weights alone.
    pub(super) fn moves_between(&self, from: TrackTime, to: TrackTime) -> bool {
        let shown = |run: &Run<W>, at| {
            if at == TrackTime::REST {
                0.0
            } else {
                run.weight.at(at)
            }
        };
        (self.0.iter()).any(|run| shown(run, from) != shown(run, to))
    }

    /// How far each element is from where it rests at `at`; `None` where all are there.
    pub(super) fn sum_at(&self, at: TrackTime) -> Option<Vec<W>> {
        if at == TrackTime::REST {
            return None;
        }
        let weights = (self.0.iter())
            .map(|run| (run.weight.at(at), &run.ways))
            .filter(|(weight, _)| *weight != 0.0)
            .collect::<Vec<_>>();
        let (_, first) = weights.first()?;
        let sum = |index| {
            (weights.iter()).fold(W::NONE, |sum, (weight, ways)| {
                sum.plus(&ways[index], *weight)
            })
        };
        Some((0..first.len()).map(sum).collect())
    }

    /// The runs under way at `at` beside one that ends at `by`: each as it is, but those that would
    /// end later, or all it was sent on where they are [`Self::MOST_SENT`], fold into two.
    ///
    /// The two go on from the place and at the speed the folded had, and end by `by`. They take no
    /// longer than keeps the way from swinging far past its end, which a cubic does where it is given
    /// more time than its speed asks for.
    fn left_at(&self, at: TrackTime, by: TrackTime) -> Vec<Run<W>> {
        let (sways, sent): (Vec<_>, Vec<_>) = (self.0.iter())
            .filter(|run| run.weight.settles_at() > at)
            .partition(|run| !matches!(run.weight, Weight::Track(_)));
        let folds_all = sent.len() >= Self::MOST_SENT;
        let (sent, kept): (Vec<_>, Vec<_>) =
            (sent.into_iter()).partition(|run| folds_all || run.weight.settles_at() > by);
        let mut runs: Vec<Run<W>> = sways.into_iter().chain(kept).cloned().collect();
        let samples: Vec<TrackSample> = (sent.iter())
            .map(|run| match &run.weight {
                Weight::Track(track) => sample(track, at),
                Weight::Round(_) | Weight::Sway(_) => TrackSample::default(),
            })
            .collect();
        let ends = (sent.iter())
            .map(|run| run.weight.settles_at())
            .fold(TrackTime::ZERO, TrackTime::max)
            .min(by);
        let mut length = ends.saturating_duration_since(at);
        if length.is_zero() {
            return runs;
        }
        for TrackSample { value, velocity } in &samples {
            // A cubic that leaves `value` at `velocity` for zero does not pass it within three times
            // the quotient, and passes it by 4/27 of `velocity` times its length at most.
            let calm = (3.0 * value.abs()).max(0.5) / velocity.abs();
            if calm < length.as_secs_f64() {
                length = Duration::from_secs_f64(calm).max(Duration::from_nanos(1));
            }
        }
        // `slow` leaves at rest and `even` at the speed of its mean, so `slow` of a way less `even` of
        // it leaves at that speed from no place.
        let fade = |y1| {
            let curve = CubicBezier::try_new(1.0 / 3.0, y1, 2.0 / 3.0, 1.0)?;
            CubicBezierTrack::try_new(curve, at, length, 1.0, 0.0)
        };
        let [slow, even] = [0.0, 1.0 / 3.0]
            .map(|y1| fade(y1).expect("BUG: a curve from one to zero in some time"));
        let seconds = length.as_secs_f64();
        let sum = |share: fn(&TrackSample, f64) -> f64| -> Arc<[W]> {
            let shares: Vec<f64> = samples
                .iter()
                .map(|sample| share(sample, seconds))
                .collect();
            (0..sent[0].ways.len())
                .map(|index| {
                    zip(&sent, &shares).fold(W::NONE, |sum, (run, share)| {
                        sum.plus(&run.ways[index], *share)
                    })
                })
                .collect()
        };
        runs.push(Run {
            ways: sum(|sample, seconds| sample.velocity.mul_add(seconds, sample.value)),
            weight: Weight::Track(slow.into()),
        });
        runs.push(Run {
            ways: sum(|sample, seconds| -sample.velocity * seconds),
            weight: Weight::Track(even.into()),
        });
        runs
    }
}
