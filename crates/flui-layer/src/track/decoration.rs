//! The motion of all a box is decorated with.

use std::sync::Arc;

use flui_painting::styling::BoxDecoration;

use super::runs::{Weight, check_fade};
use super::{MotionTrack, RepeatTrack, TrackError, TrackTime};

/// A [`BoxDecoration`] that moves (ADR-0439 §2): its fill, its gradient, its border, its corners and its
/// shadows at once.
///
/// Sent to another decoration ([`Self::try_sent`]) it blends from the one it shows, so nothing jumps
/// where it is turned midway. The one it shows goes on moving under the blend, and nothing stops
/// either, where all of them [blend evenly](BoxDecoration::blends_evenly_with). Among others it is held
/// as it stands: a circle on its way to a rectangle would turn into one at half of a motion that was
/// called off. Each step of it is a [`BoxDecoration::lerp`], and so is a motion the UI thread runs: both
/// show the same between any two decorations.
///
/// It can also go from one decoration to another without end, round after round
/// ([`Self::repeating`]) or there and back ([`Self::swaying`]).
///
/// ```rust
/// use std::f64::consts::TAU;
/// use std::time::Duration;
///
/// use flui_layer::{DecorationTrack, RepeatTrack, TrackTime};
/// use flui_painting::styling::{BoxDecoration, Color, Gradient, SweepGradient};
///
/// // A ring of colors that turns once in three seconds.
/// let ring = |turned: f64| {
///     let colors = [Color::RED, Color::GREEN, Color::BLUE, Color::RED];
///     let sweep = SweepGradient::centered(colors).angles(turned, turned + TAU);
///     BoxDecoration::with_gradient(Gradient::Sweep(sweep))
/// };
/// let start = TrackTime::from_nanos(0);
/// let round = RepeatTrack::try_new(start, Duration::from_secs(3), 0.0, 1.0)?;
/// let turns = DecorationTrack::repeating(ring(0.0), ring(TAU), round);
///
/// let third = start.saturating_add(Duration::from_secs(1));
/// let shown = turns.decoration_at(third);
/// let Some(Gradient::Sweep(shown)) = shown.gradient.as_deref() else {
///     panic!("it is a sweep all the way");
/// };
/// assert!((shown.start_angle - TAU / 3.0).abs() < 1e-9);
/// # Ok::<(), flui_layer::TrackError>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct DecorationTrack(Arc<Motion>);

/// Shared, so a paint and the layers built from it copy a pointer.
#[derive(Debug, PartialEq)]
struct Motion {
    first: First,
    /// Each blends what those before it show into its own decoration.
    runs: Vec<Run>,
}

/// What a motion begins with: a decoration, which may leave for another and return without end.
#[derive(Debug, Clone, PartialEq)]
struct First {
    decoration: BoxDecoration,
    leaves: Option<Endless>,
}

#[derive(Debug, Clone, PartialEq)]
struct Endless {
    to: Box<BoxDecoration>,
    /// How much of the way it is there.
    share: Weight,
}

#[derive(Debug, Clone, PartialEq)]
struct Run {
    to: BoxDecoration,
    /// How much of what was shown before is left, from one to zero.
    fade: MotionTrack,
}

impl First {
    const fn still(decoration: BoxDecoration) -> Self {
        Self {
            decoration,
            leaves: None,
        }
    }

    /// The share of the way it is on at `at`; none where it stands still.
    fn share_at(&self, at: TrackTime) -> f64 {
        match &self.leaves {
            Some(Endless { share, .. }) if at != TrackTime::REST => share.at(at),
            _ => 0.0,
        }
    }

    fn ends(&self) -> impl Iterator<Item = &BoxDecoration> {
        let there = self.leaves.iter().map(|way| &*way.to);
        [&self.decoration].into_iter().chain(there)
    }

    fn at(&self, at: TrackTime) -> BoxDecoration {
        match &self.leaves {
            Some(Endless { to, .. }) => {
                BoxDecoration::lerp(&self.decoration, to, self.share_at(at))
            }
            None => self.decoration.clone(),
        }
    }
}

impl DecorationTrack {
    /// The most decorations it blends at once. Sent once more, it holds the first of them as they
    /// stand, of which the later ones leave little to see.
    const MOST_RUNS: usize = 6;

    /// `decoration`, at rest.
    #[must_use]
    pub fn still(decoration: BoxDecoration) -> Self {
        Self::beginning(First::still(decoration))
    }

    /// From `from` towards `to`, again and again: `rounds` holds the share of the way, from 0 to 1. A
    /// motion whose two ends look the same goes on without a jump, as a gradient does that turns once.
    #[must_use]
    pub fn repeating(from: BoxDecoration, to: BoxDecoration, rounds: RepeatTrack) -> Self {
        Self::endless(from, to, Weight::Round(rounds))
    }

    /// From `from` to `to` and back, slowest at both, once in each round of `rounds`, whose value is the
    /// share of the round that passed.
    #[must_use]
    pub fn swaying(from: BoxDecoration, to: BoxDecoration, rounds: RepeatTrack) -> Self {
        Self::endless(from, to, Weight::Sway(rounds))
    }

    fn endless(from: BoxDecoration, to: BoxDecoration, share: Weight) -> Self {
        let to = Box::new(to);
        Self::beginning(First {
            decoration: from,
            leaves: Some(Endless { to, share }),
        })
    }

    fn beginning(first: First) -> Self {
        let runs = Vec::new();
        Self(Arc::new(Motion { first, runs }))
    }

    /// The same motion under way to `decoration`, which it reaches as `fade`, a track from one to zero,
    /// ends. A motion without end ends with it too.
    ///
    /// # Errors
    /// [`TrackError::Fade`] for a `fade` that is elsewhere than at one at `at`, rests elsewhere than at
    /// zero, or never rests.
    pub fn try_sent(
        &self,
        decoration: BoxDecoration,
        at: TrackTime,
        fade: impl Into<MotionTrack>,
    ) -> Result<Self, TrackError> {
        let fade = fade.into();
        check_fade(&fade, at)?;
        let (first, under_way) = self.under_way(at);
        let goes_on = match first {
            Some(reached) => reached.blends_evenly_with(&decoration),
            None => (self.0.first.ends()).all(|end| end.blends_evenly_with(&decoration)),
        } && (under_way.iter()).all(|run| run.to.blends_evenly_with(&decoration));
        let kept = if goes_on {
            under_way.len().min(Self::MOST_RUNS - 1)
        } else {
            0
        };
        let (folded, kept) = under_way.split_at(under_way.len() - kept);
        let first = match first {
            None if goes_on && folded.is_empty() => self.0.first.clone(),
            Some(reached) if folded.is_empty() => First::still(reached.clone()),
            _ => First::still(self.blended(first, folded, at)),
        };
        let run = Run {
            to: decoration,
            fade,
        };
        let runs = kept.iter().cloned().chain([run]).collect();
        Ok(Self(Arc::new(Motion { first, runs })))
    }

    /// The decoration the last run that has settled at `at` reached, if one has, and the runs after it.
    fn under_way(&self, at: TrackTime) -> (Option<&BoxDecoration>, &[Run]) {
        let runs = &self.0.runs;
        match runs.iter().rposition(|run| run.fade.settles_at() <= at) {
            Some(settled) => (Some(&runs[settled].to), &runs[settled + 1..]),
            None => (None, runs),
        }
    }

    /// `runs` over `first`, or over what the motion begins with.
    fn blended(&self, first: Option<&BoxDecoration>, runs: &[Run], at: TrackTime) -> BoxDecoration {
        let first = first.map_or_else(|| self.0.first.at(at), BoxDecoration::clone);
        runs.iter().fold(first, |shown, run| {
            let left = Weight::Track(run.fade).at(at);
            BoxDecoration::lerp(&shown, &run.to, 1.0 - left)
        })
    }

    /// The decoration at `at`.
    #[must_use]
    pub fn decoration_at(&self, at: TrackTime) -> BoxDecoration {
        let (first, runs) = self.under_way(at);
        self.blended(first, runs, at)
    }

    /// The decoration it rests at once it has settled, or of a motion without end the one each round
    /// starts from.
    #[must_use]
    pub fn rest(&self) -> &BoxDecoration {
        let last = self.0.runs.last();
        last.map_or(&self.0.first.decoration, |run| &run.to)
    }

    /// The first time from which it holds [`Self::rest`].
    #[must_use]
    pub fn settles_at(&self) -> TrackTime {
        match (self.0.runs.last(), &self.0.first) {
            (Some(run), _) => run.fade.settles_at(),
            (None, First { leaves: None, .. }) => TrackTime::ZERO,
            (
                None,
                First {
                    leaves: Some(way), ..
                },
            ) => way.share.settles_at(),
        }
    }

    /// Whether it shows [`Self::rest`] at any time.
    #[must_use]
    pub fn is_still(&self) -> bool {
        self.settles_at() == TrackTime::ZERO
    }

    /// Whether it may show otherwise at `to` than at `from`: a comparison of the weights alone.
    #[must_use]
    pub fn moves_between(&self, from: TrackTime, to: TrackTime) -> bool {
        let weights = |at| {
            let (reached, runs) = self.under_way(at);
            let first = match reached {
                Some(_) => 0.0,
                None => self.0.first.share_at(at),
            };
            let left = runs.iter().map(move |run| Weight::Track(run.fade).at(at));
            (runs.len(), left.chain([first]))
        };
        let ((before, from), (after, to)) = (weights(from), weights(to));
        before != after || !from.eq(to)
    }

    /// Every decoration it blends: at any time it shows one of them or something between them.
    pub(crate) fn ends(&self) -> impl Iterator<Item = &BoxDecoration> {
        let sent = self.0.runs.iter().map(|run| &run.to);
        self.0.first.ends().chain(sent)
    }
}
