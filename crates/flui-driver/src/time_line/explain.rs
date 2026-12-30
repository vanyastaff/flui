//! What a time line comes to (`perf.explain`, ADR-0603 §7): the [`Breakdown`] of its frames, put in order
//! with what it is not good for.
//!
//! Where the time went is [`Breakdown::of`]'s to reckon. This reads how long each stage of a frame took
//! from what the app timed, for the percentiles, and breaks down one by one only the frames it tells of.

use std::sync::Arc;

use flui_protocol::error::Retry;
use flui_protocol::perf::{
    BudgetSource, Distribution, EngineStage, FrameCost, PerfExplainParams, PerfExplanation,
    StageTimes, StepCost, WorkCost, WorkParts, short_type_name,
};
use flui_protocol::timeline::WorkKind;

use super::{Breakdown, Lane, Reach, Segment, Share, StepShare, TimeLine};
use crate::untrusted_text::{acts_on_text, first_of, last_of};
use crate::{Error, Result};

/// What a frame may take where nobody knows the display: 60 a second.
const ASSUMED_BUDGET_US: f64 = 1e6 / 60.0;

/// Fewer frames than this have no 95th percentile to speak of.
const FEW_FRAMES: usize = 20;

/// A frame, and how long each of its stages took.
struct Frame<'a> {
    segment: &'a Segment,
    /// Its build, layout and paint, and what the thread that does them did beside.
    work_us: f64,
    /// Its raster and its GPU passes, each `None` while the engine told nothing of it.
    raster_us: Option<f64>,
    gpu_us: Option<f64>,
}

impl<'a> Frame<'a> {
    fn of(segment: &'a Segment) -> Self {
        let engine_us = |lane| {
            let steps = segment.first_steps().filter(|step| step.lane == lane);
            steps
                .map(|step| step.spent_us as f64)
                .reduce(|sum, spent| sum + spent)
        };
        Self {
            segment,
            work_us: work_us(segment),
            raster_us: engine_us(Lane::Raster),
            gpu_us: engine_us(Lane::Gpu),
        }
    }

    /// The longest of its stages, and the lane it is where the engine did it: they run beside one another,
    /// so that one says how often a frame can come.
    fn longest(&self) -> (f64, Option<Lane>) {
        let engine = [(self.raster_us, Lane::Raster), (self.gpu_us, Lane::Gpu)];
        let engine = engine.map(|(us, lane)| (us.unwrap_or(0.0), Some(lane)));
        (engine.into_iter()).fold((self.work_us, None), |longest, stage| {
            if stage.0 > longest.0 { stage } else { longest }
        })
    }
}

/// How long the owners worked on `segment`: the event of the whole run is over all the others.
fn work_us(segment: &Segment) -> f64 {
    let mut bars = segment.bars.iter().rev();
    let whole = bars.find(|bar| bar.kind == WorkKind::Phase);
    whole.map_or(0.0, |bar| bar.spent_us)
}

impl TimeLine {
    /// What the work read so far comes to, for `asked`. `is_debug` is whether the app was built with debug
    /// assertions, where it told.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] for a budget that is no time, or a frame asked for beside the ones after
    /// another; [`Error::NotFound`] for a frame that is not held.
    pub(crate) fn explain(
        &self,
        asked: &PerfExplainParams,
        is_debug: Option<bool>,
    ) -> Result<PerfExplanation> {
        let (mut told, budget_us) = self.within_budget(asked)?;
        let (ended, under_way): (Vec<&Arc<Segment>>, Vec<_>) = self
            .segments
            .iter()
            .skip(self.first_after(asked.since_frame))
            .partition(|segment| segment.is_whole);
        let mut frames = Vec::new();
        let mut idle_us = 0.0;
        let mut unknown = 0;
        for segment in ended {
            if asked
                .frame
                .is_some_and(|frame| segment.frame != Some(frame))
            {
                continue;
            }
            if segment.epoch.is_some() {
                frames.push(Frame::of(segment));
            } else if self.may_have_been_submitted(segment) {
                unknown += 1;
            } else if self.reach == Reach::Limit && segment.number > self.submitted {
                // What became of it is told by facts that are not read yet, as a caution says.
            } else {
                told.presented_nothing += 1;
                idle_us += work_us(segment);
            }
        }
        if let Some(frame) = asked.frame
            && frames.is_empty()
        {
            return Err(self.lacks(frame));
        }

        told.presented_nothing_ms = ms(idle_us);
        told.frames = count(frames.len());
        told.numbers = numbers(frames.iter().map(|frame| frame.segment));
        told.over_ms = ms(span_us(&frames));
        told.work = stage(frames.iter().map(|frame| frame.work_us), budget_us);
        told.raster = stage(frames.iter().filter_map(|frame| frame.raster_us), budget_us);
        told.gpu = stage(frames.iter().filter_map(|frame| frame.gpu_us), budget_us);
        let whole = Breakdown::of(frames.iter().map(|frame| frame.segment));
        told.parts = in_ms(&whole);
        if asked.frame.is_none() {
            (told.heaviest, told.more_work) = self.heaviest(&whole.shares, &frames);
            told.steps = step_costs(whole.steps.iter(), PerfExplanation::MAX_STEPS);
        }
        told.slowest = self.slowest(&frames, asked.frame.is_some());
        told.cautions = self.cautions(&frames, under_way.len(), unknown, is_debug);
        Ok(told)
    }

    /// An empty explanation with the budget of `asked`, once its parameters are sound, and that budget in
    /// microseconds as it was told: a display's period is no whole hundredth of a millisecond.
    fn within_budget(&self, asked: &PerfExplainParams) -> Result<(PerfExplanation, f64)> {
        if asked.frame.is_some() && asked.since_frame.is_some() {
            return Err(Error::invalid_argument(
                "`frame` asks for one frame and `since_frame` for those after one: name one of the two",
            ));
        }
        let asked_us = asked.budget_ms.map(|budget| budget * 1000.0);
        let (budget_us, from) = match (asked_us, self.period_us) {
            (Some(budget), _) if !(budget.is_finite() && budget > 0.0) => {
                return Err(Error::invalid_argument(
                    "`budget_ms` is a number of milliseconds above 0, and one a frame can take",
                ));
            }
            (Some(budget), _) => (budget, BudgetSource::Asked),
            (None, Some(period)) if period > 0 => (period as f64, BudgetSource::Display),
            (None, _) => (ASSUMED_BUDGET_US, BudgetSource::Assumed),
        };
        Ok((PerfExplanation::new(ms(budget_us), from), budget_us))
    }

    /// The place of the first segment after the last that is frame `since` or one before it.
    fn first_after(&self, since: Option<u64>) -> usize {
        let Some(since) = since else { return 0 };
        self.segments
            .iter()
            .rposition(|segment| segment.frame.is_some_and(|frame| frame <= since))
            .map_or(0, |at| at + 1)
    }

    /// The refusal of the frame `frame`, with those there are.
    fn lacks(&self, frame: u64) -> Error {
        let held = numbers(self.segments.iter().map(|segment| &**segment));
        let held = held.map_or_else(
            || "it holds none yet".to_owned(),
            |(first, last)| format!("it holds {first} to {last}"),
        );
        Error::NotFound {
            message: format!("the time line has no frame {frame}: {held}"),
            candidates: Vec::new(),
            effect: None,
            retry: Retry::Never,
        }
    }

    /// The first of `shares`, which are those of `frames` together, and how much more there was.
    fn heaviest(&self, shares: &[Share], frames: &[Frame<'_>]) -> (Vec<WorkCost>, u32) {
        let costs = shares
            .iter()
            .take(PerfExplanation::MAX_HEAVIEST)
            .map(|share| {
                let mut cost = self.cost(share);
                if frames.len() > 1 {
                    let of_it = |frame: &Frame<'_>| frame.segment.number;
                    let at = frames.binary_search_by_key(&share.longest.segment, of_it);
                    cost.longest_frame = at.ok().and_then(|at| frames[at].segment.frame);
                }
                cost
            });
        let more = shares.len().saturating_sub(PerfExplanation::MAX_HEAVIEST);
        (costs.collect(), count(more))
    }

    /// The slowest of `frames`, or the one there is where it is asked for `alone`.
    fn slowest(&self, frames: &[Frame<'_>], alone: bool) -> Vec<FrameCost> {
        let most = if alone {
            PerfExplanation::MAX_WORK_ALONE
        } else {
            PerfExplanation::MAX_WORK
        };
        let mut slowest: Vec<&Frame<'_>> = frames.iter().collect();
        // A stable sort: of frames alike the earliest comes first.
        slowest.sort_by(|one, other| other.longest().0.total_cmp(&one.longest().0));
        slowest.truncate(PerfExplanation::MAX_SLOWEST);
        let cost = |frame: &&Frame<'_>| {
            let told = frame.segment.breakdown();
            let mut cost = FrameCost::new(frame.segment.frame, in_ms(&told));
            if let (_, Some(lane)) = frame.longest() {
                let steps = told.steps.iter().filter(|step| step.lane == lane);
                cost.steps = step_costs(steps, PerfExplanation::MAX_FRAME_STEPS);
            }
            cost.work = (told.shares.iter().take(most))
                .map(|share| self.cost(share))
                .collect();
            cost.more_work = count(told.shares.len().saturating_sub(most));
            cost
        };
        slowest.iter().map(cost).collect()
    }

    /// `share` with the name of what it is about. A type's name is as long as the application makes it, and the last
    /// part of a place says where it is.
    fn cost(&self, share: &Share) -> WorkCost {
        let subject = self.subject(share.subject);
        let most = PerfExplanation::MAX_NAME;
        let name = subject.map_or_else(
            || "a type the app did not name".to_owned(),
            |subject| type_name(&subject.name),
        );
        let place = subject.and_then(|subject| subject.created_at.as_deref());
        let place = place.map(|place| last_of(&plain(place), most));
        let mut cost = WorkCost::new(share.kind, name, place);
        cost.times = u64::from(share.times);
        cost.longest_ms = ms(share.longest.spent_us);
        cost.own_ms = ms(share.own_us);
        cost.with_held_ms = ms(share.spent_us);
        cost
    }

    /// What the numbers over `frames` are not good for, each with what to do about it.
    fn cautions(
        &self,
        frames: &[Frame<'_>],
        under_way: usize,
        unknown: u64,
        is_debug: Option<bool>,
    ) -> Vec<String> {
        let mut cautions = Vec::new();
        if is_debug == Some(true) {
            cautions.push(
                "This is a debug build, many times slower than a release and not evenly: compare the parts \
                 with one another, and judge the times in an app started with `flui run --release --agent`, which names \
                 no lines."
                    .to_owned(),
            );
        }
        let newest = self.segments.back().map_or(0, |segment| segment.number);
        let missing = newest.saturating_sub(self.segments.len() as u64);
        if missing > 0 {
            cautions.push(format!(
                "{} of work missing: more came than is kept. Measure a shorter span, or ask \
                 more often while it runs.",
                counted(missing, "run")
            ));
        } else if self.dropped > 0 {
            cautions.push(format!(
                "The app let go of {} entries before they were read, so frames may lack a number, raster or \
                 GPU times. Ask more often while the span runs.",
                self.dropped
            ));
        }
        if self.reach == Reach::Limit {
            cautions.push(
                "More was recorded than was read, so the last frames are not in these numbers: ask again."
                    .to_owned(),
            );
        }
        if unknown > 0 {
            cautions.push(format!(
                "Whether {} of work presented a frame is unknown, and no number here counts them: the app \
                 let go of what would say it. Ask more often while the span runs.",
                counted(unknown, "run")
            ));
        }
        let cut = frames.iter().filter(|frame| frame.segment.lost > 0).count();
        if cut > 0 {
            cautions.push(format!(
                "The work of {} is told in part: their times are whole, and what no type is named \
                 for is counted as the rest.",
                counted(cut as u64, "frame")
            ));
        }
        if under_way > 0 {
            cautions.push(format!(
                "{} of work not read to the end, so not counted: ask again for it.",
                counted(under_way as u64, "run")
            ));
        }
        if frames.is_empty() {
            return cautions;
        }
        let raster = frames.iter().filter(|frame| frame.raster_us.is_some());
        let gpu = frames.iter().filter(|frame| frame.gpu_us.is_some());
        match (raster.count(), gpu.count()) {
            (0, 0) => cautions.push(
                "No raster or GPU time was told, so what drawing costs is unknown here: a headless window \
                 draws nothing, and another tells it with its next frame."
                    .to_owned(),
            ),
            (raster, 0) if raster > 0 => cautions.push(
                "No GPU time was told: this adapter measures none, or it comes with a later frame."
                    .to_owned(),
            ),
            (raster, gpu) if raster.min(gpu) < frames.len() => cautions.push(format!(
                "No raster or no GPU time for {}: that of the last comes once the window draws again, and a \
                 long span keeps none of its first.",
                counted((frames.len() - raster.min(gpu)) as u64, "frame")
            )),
            _ => {}
        }
        let short_gpu =
            (frames.iter()).filter(|frame| frame.gpu_us.is_some() && frame.segment.lacks_passes);
        let short_gpu = short_gpu.count();
        if short_gpu > 0 {
            cautions.push(format!(
                "The GPU time of {} is too low: some of its passes were not timed.",
                counted(short_gpu as u64, "frame")
            ));
        }
        if frames.len() > 1 && frames.len() < FEW_FRAMES {
            cautions.push(format!(
                "{} frames are few for a percentile: look at the frames themselves.",
                frames.len()
            ));
        }
        cautions
    }
}

/// The times of one stage; `None` where no frame has one.
fn stage(times: impl Iterator<Item = f64>, budget_us: f64) -> Option<StageTimes> {
    let mut times: Vec<f64> = times.collect();
    times.sort_unstable_by(f64::total_cmp);
    let largest = *times.last()?;
    // The nearest rank, as `perf.stop` has it.
    let at = |share: f64| {
        let rank = (share * times.len() as f64).ceil() as usize;
        ms(times[rank.clamp(1, times.len()) - 1])
    };
    let past = times.iter().filter(|&&time| time > budget_us).count();
    let told = Distribution::new(at(0.50), at(0.90), at(0.95), at(0.99), ms(largest));
    Some(StageTimes::new(count(times.len()), count(past), told))
}

/// The first `most` of `steps`, which come with the one that took the longest first.
fn step_costs<'a>(steps: impl Iterator<Item = &'a StepShare>, most: usize) -> Vec<StepCost> {
    let cost = |step: &StepShare| {
        let stage = match step.lane {
            Lane::Raster => EngineStage::Raster,
            Lane::Gpu => EngineStage::Gpu,
        };
        let name = first_of(&plain(&step.name), PerfExplanation::MAX_NAME);
        StepCost::new(stage, name, u64::from(step.times), ms(step.spent_us))
    };
    steps.take(most).map(cost).collect()
}

fn in_ms(told: &Breakdown) -> WorkParts {
    let mut parts = WorkParts::default();
    parts.build_ms = ms(told.build_us);
    parts.layout_ms = ms(told.layout_us);
    parts.paint_ms = ms(told.paint_us);
    parts.semantics_ms = ms(told.semantics_us);
    parts.scene_ms = ms(told.scene_us);
    parts.rest_ms = ms(told.rest_us);
    parts.raster_ms = ms(told.raster_us);
    parts.gpu_ms = ms(told.gpu_us);
    parts
}

/// From the start of the first of `frames` to the end of the last.
fn span_us(frames: &[Frame<'_>]) -> f64 {
    let ends = |frame: Option<&Frame<'_>>| frame.and_then(|frame| frame.segment.span_us());
    match (ends(frames.first()), ends(frames.last())) {
        (Some((began, _)), Some((_, ended))) => ended - began,
        _ => 0.0,
    }
}

/// The first and the last number of the frames among `segments`.
fn numbers<'a>(segments: impl Iterator<Item = &'a Segment>) -> Option<(u64, u64)> {
    let mut numbers = segments.filter_map(|segment| segment.frame);
    let first = numbers.next()?;
    Some((first, numbers.last().unwrap_or(first)))
}

/// The name of a type in at most [`PerfExplanation::MAX_NAME`] bytes: whole where it fits, else without its
/// modules, which come first and may leave no room for the type.
fn type_name(name: &str) -> String {
    let name = plain(name);
    let whole = first_of(&name, PerfExplanation::MAX_NAME);
    if whole == name {
        return whole;
    }
    first_of(&short_type_name(&name), PerfExplanation::MAX_NAME)
}

/// `text` as one line that does nothing to a terminal.
fn plain(text: &str) -> String {
    text.replace(acts_on_text, "\u{fffd}")
}

/// Microseconds as milliseconds, to a hundredth.
fn ms(us: f64) -> f64 {
    (us / 10.0).round() / 100.0
}

/// So many of `what`.
fn counted(count: u64, what: &str) -> String {
    format!("{count} {what}{}", if count == 1 { "" } else { "s" })
}

fn count(count: usize) -> u32 {
    u32::try_from(count).unwrap_or(u32::MAX)
}
