//! What `flui check` answers: the score, and under it each thing found with the step that shows it,
//! the place in the code it points at, and what would mend it.
//!
//! The score has four parts. A failure costs the most, since it is a defect whoever uses the app
//! meets. Speed is judged by the time frames ran late for each second measured, the measure Apple's
//! `XCTOSSignpostMetric` reports as the hitch time ratio, with its bounds: under 5 ms a second nobody
//! notices, from 10 it disturbs. A screen defect is what one rule of `audit.screen` says of the
//! elements it finds, in one wording. Memory is judged by the ways there and back that leave some behind
//! each time. A part that could not be judged (no frame measured, no screen
//! audited) earns nothing and weighs nothing.

use std::fmt;
use std::time::Duration;

use flui_driver::explore::{Exploration, Growth, RepeatedLoop};
use flui_driver::spare::Spare;
use flui_protocol::check::{
    CheckPart, CheckReport, CheckVerdict, CheckedView, CheckedWork, LateStep, MAX_LISTED,
    SkippableView,
};
use flui_protocol::perf::{BuildCause, PerfReport, ViewCost, short_type_name};
use flui_protocol::timeline::WorkKind;
use serde::{Deserialize, Serialize, Serializer};

use super::against::{Against, Earlier, Now};
use crate::commands::run::{brief, failure_told, screen_defect};

/// The refresh period frames are judged against where a span names none, in milliseconds: 60 Hz.
const ASSUMED_PERIOD_MS: f64 = 1000.0 / 60.0;

/// The late time for each second measured under which the frames are smooth, in milliseconds.
const LATE_UNNOTICED: f64 = 5.0;
/// The late time for each second measured from which the hitches disturb.
const LATE_DISTURBING: f64 = 10.0;
/// The late time for each second measured at which speed scores nothing.
const LATE_WORST: f64 = 20.0;

/// What each part weighs. The score is what is earned of them, to 100.
const FAILURES_WEIGH: u8 = 40;
const SPEED_WEIGHS: u8 = 30;
const SCREEN_WEIGHS: u8 = 30;
/// Beside the hundred of the others, so that a check that could judge no memory loses nothing by it.
const MEMORY_WEIGHS: u8 = 20;
/// What one failure, one screen defect and one way that keeps memory cost of their parts.
const A_FAILURE_COSTS: u8 = 20;
const A_DEFECT_COSTS: u8 = 5;
const A_LEAK_COSTS: u8 = 10;

/// A view that built this often because its parent did, and was never skipped, is worth a line.
const BUILDS_WORTH_A_LINE: u64 = 3;

/// The lines each list shows; `--json` holds them all.
pub(super) const SHOWN: usize = MAX_LISTED;
/// The characters shown of why a rule was not checked.
const REASON_SHOWN: usize = 72;
/// The views shown by their build time.
const VIEWS_SHOWN: usize = 5;

/// A view and where it is created.
#[derive(Debug, Clone, Serialize)]
pub(super) struct ViewAt {
    /// The view's name.
    pub(super) view: String,
    /// Where it is created, in a build that keeps it.
    pub(super) created_at: Option<String>,
    /// The time its builds took, in milliseconds.
    pub(super) ms: f64,
}

/// A step whose frames ran late.
#[derive(Debug, Clone, Serialize)]
pub(super) struct SlowStep {
    /// The step's number among those of the check, from 1.
    pub(super) step: u32,
    /// What it did, as the exploration words it, after the steps before it that the app was not
    /// waited for: their frames are among these.
    pub(super) action: String,
    /// Its longest frame, in milliseconds.
    pub(super) worst_ms: f64,
    /// The time its frames ran past their refresh periods, summed, in milliseconds.
    pub(super) late_ms: f64,
    /// The frames it presented.
    pub(super) frames: u64,
    /// The frames that missed their deadline, where the window says.
    pub(super) dropped: Option<u32>,
    /// What its longest frame spent the most time of its own on.
    pub(super) longest: Option<CheckedWork>,
    /// The view whose builds took the longest in it.
    pub(super) costliest_view: Option<ViewAt>,
}

/// The frames of a run.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(super) struct Frames {
    /// The frames presented in the measured spans.
    count: u64,
    /// The frames that missed their deadline; `None` once a span did not say.
    dropped: Option<u64>,
    /// The time frames ran past their refresh periods, summed, in milliseconds.
    late_ms: f64,
    /// The longest frame, in milliseconds.
    worst_ms: f64,
    /// The time the spans were open, in seconds.
    measured_s: f64,
    /// The spans that could not be opened or closed, whose steps went unmeasured.
    pub(super) unmeasured: u32,
    /// Whether a span named no one refresh period, and its frames were judged against 60 Hz.
    assumed_period: bool,
    /// Whether a span presented more frames than it kept and every one kept ran late: the late time
    /// is then that of the longest alone, and the true one is higher.
    late_is_a_floor: bool,
    /// The times of the frames the spans kept, in milliseconds.
    #[serde(skip)]
    times: Vec<f64>,
    /// Whether a span was taken in.
    #[serde(skip)]
    any: bool,
}

impl Frames {
    /// Takes in the frames of a span open for `lasted`, and answers the time they ran late, in
    /// milliseconds.
    pub(super) fn take(&mut self, cost: &PerfReport, lasted: Duration) -> f64 {
        self.count += cost.frames;
        self.dropped = match (self.any, self.dropped, cost.dropped) {
            (false, _, said) => said.map(u64::from),
            (true, Some(had), Some(more)) => Some(had + u64::from(more)),
            (true, _, _) => None,
        };
        self.any = true;
        self.measured_s += lasted.as_secs_f64();
        if cost.frames == 0 {
            return 0.0;
        }
        self.worst_ms = self.worst_ms.max(cost.frame_time.max);
        let period = cost.refresh_period_ms.unwrap_or_else(|| {
            self.assumed_period = true;
            ASSUMED_PERIOD_MS
        });
        let late: f64 = cost
            .worst
            .iter()
            .map(|frame| (frame.ms - period).max(0.0))
            .sum();
        // The span keeps its longest frames. One it did not keep ran late only if all it kept did.
        let kept = u64::try_from(cost.worst.len()).unwrap_or(u64::MAX);
        if cost.frames > kept && cost.worst.iter().all(|frame| frame.ms > period) {
            self.late_is_a_floor = true;
        }
        self.times.extend(cost.worst.iter().map(|frame| frame.ms));
        self.late_ms += late;
        late
    }

    /// The time frames ran late for each second measured, in milliseconds; `None` where no frame was
    /// measured.
    pub(super) fn late_a_second(&self) -> Option<f64> {
        (self.count > 0 && self.measured_s > 0.0)
            .then_some(self.late_ms / self.measured_s)
            // A kept report may hold any two numbers.
            .filter(|late| late.is_finite())
    }

    /// The frame time 95 of 100 frames stayed under, where the spans kept every frame.
    fn p95_ms(&self) -> Option<f64> {
        if self.times.is_empty() || self.times.len() as u64 != self.count {
            return None;
        }
        let mut times = self.times.clone();
        times.sort_by(f64::total_cmp);
        let at = (times.len() * 95).div_ceil(100).saturating_sub(1);
        times.get(at).copied()
    }
}

/// One part of the score.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct Part {
    /// The points it earned.
    earned: u8,
    /// The points it could earn; 0 where it could not be judged.
    of: u8,
    /// What it was judged by.
    says: String,
    /// What else a reader of it should know, a line each.
    notes: Vec<String>,
}

/// How an application did, in a number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct Score {
    /// From 0 to 100, over the parts that could be judged.
    pub(super) total: u8,
    /// `good`, `needs work`, `critical`, or `failing` where a failure was found.
    #[serde(serialize_with = "in_words")]
    pub(super) verdict: CheckVerdict,
    failures: Part,
    speed: Part,
    screen: Part,
    memory: Part,
}

/// `verdict` as a person reads it.
fn words(verdict: CheckVerdict) -> &'static str {
    match verdict {
        CheckVerdict::Good => "good",
        CheckVerdict::NeedsWork => "needs work",
        CheckVerdict::Critical => "critical",
        _ => "failing",
    }
}

fn in_words<S: Serializer>(verdict: &CheckVerdict, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(words(*verdict))
}

/// The points left of `weight` after `count` findings that cost `each`.
fn left_of(weight: u8, count: usize, each: u8) -> u8 {
    let cost = u8::try_from(count).unwrap_or(u8::MAX).saturating_mul(each);
    weight.saturating_sub(cost)
}

/// The points speed earns for frames `late` milliseconds a second: all of them while nobody notices,
/// half where the hitches begin to disturb, none at twice that.
fn speed_points(late: f64) -> u8 {
    let weight = f64::from(SPEED_WEIGHS);
    let points = if late <= LATE_UNNOTICED {
        weight
    } else if late <= LATE_DISTURBING {
        let over = (late - LATE_UNNOTICED) / (LATE_DISTURBING - LATE_UNNOTICED);
        weight - over * weight / 2.0
    } else if late < LATE_WORST {
        let over = (late - LATE_DISTURBING) / (LATE_WORST - LATE_DISTURBING);
        weight / 2.0 - over * weight / 2.0
    } else {
        0.0
    };
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "between 0 and the weight, which is a u8"
    )]
    let points = points.round() as u8;
    points
}

/// `count` of a thing, with its plural where there are several.
pub(super) fn counted(count: u64, one: &str, many: &str) -> String {
    if count == 1 {
        format!("1 {one}")
    } else {
        format!("{count} {many}")
    }
}

/// The speed part of `frames`.
fn speed(frames: &Frames) -> Part {
    let mut notes = Vec::new();
    if frames.unmeasured > 0 {
        notes.push(format!(
            "{} went unmeasured: the app did not answer for them",
            counted(frames.unmeasured.into(), "span of steps", "spans of steps")
        ));
    }
    let Some(late) = frames.late_a_second() else {
        return Part {
            earned: 0,
            of: 0,
            says: "not judged: no frame was measured".to_owned(),
            notes,
        };
    };
    let at_least = if frames.late_is_a_floor {
        "at least "
    } else {
        ""
    };
    let says = format!(
        "frames ran {at_least}{late:.1} ms late a second (smooth under {LATE_UNNOTICED:.0}, \
         disturbing from {LATE_DISTURBING:.0})"
    );
    notes.insert(
        0,
        match frames.p95_ms() {
            Some(p95) => format!(
                "95 of 100 frames under {p95:.1} ms, the longest {:.1} ms",
                frames.worst_ms
            ),
            None => format!("the longest frame {:.1} ms", frames.worst_ms),
        },
    );
    if frames.late_is_a_floor {
        notes.push(
            "a step presented more late frames than a span keeps: the late time is that of its \
             longest alone"
                .to_owned(),
        );
    }
    if frames.assumed_period {
        notes.push(
            "a step's window named no one refresh period: its frames are judged against 60 Hz"
                .to_owned(),
        );
    }
    Part {
        earned: speed_points(late),
        of: SPEED_WEIGHS,
        says,
        notes,
    }
}

/// The screen part of `explored`.
fn screen(explored: &Exploration) -> Part {
    let mut notes = Vec::new();
    for (audits, at) in [
        (&explored.audits, ""),
        (&explored.audits_at_larger_text, " with larger text"),
    ] {
        if audits.unanswered > 0 {
            let why = audits.why_unanswered.as_deref().unwrap_or_default();
            notes.push(format!(
                "{}{at} went unanswered: {}",
                counted(audits.unanswered.into(), "audit", "audits"),
                in_short(why)
            ));
        }
        if audits.truncated > 0 {
            notes.push(format!(
                "an audit{at} left {} unread, more than it carries",
                counted(audits.truncated.into(), "finding", "findings")
            ));
        }
        for unchecked in &audits.not_checked {
            notes.push(format!(
                "{} was not checked in {} of {}{at}: {}",
                unchecked.rule.name(),
                unchecked.audits,
                counted(audits.answered.into(), "audit", "audits"),
                in_short(&unchecked.reason)
            ));
        }
    }
    if explored.audits.answered == 0 {
        return Part {
            earned: 0,
            of: 0,
            says: "not judged: no screen was audited".to_owned(),
            notes,
        };
    }
    let defects = &explored.defects;
    let larger = defects.iter().filter(|defect| defect.text_scale.is_some());
    let larger = match larger.count() {
        0 => String::new(),
        all if all == defects.len() => ", with larger text only".to_owned(),
        some => format!(", {some} of them with larger text only"),
    };
    Part {
        earned: left_of(SCREEN_WEIGHS, defects.len(), A_DEFECT_COSTS),
        of: SCREEN_WEIGHS,
        says: match defects.len() {
            0 => "no defect".to_owned(),
            many => format!("{}{larger}", counted(many as u64, "defect", "defects")),
        },
        notes,
    }
}

/// The beginning of `reason`, which may quote every text of the screen; `--json` holds the whole of it.
fn in_short(reason: &str) -> String {
    let mut said: String = reason.chars().take(REASON_SHOWN).collect();
    if said.len() < reason.len() {
        said.push('…');
    }
    said
}

/// The memory part of an exploration that repeated the ways that lead back.
fn memory(explored: &Exploration) -> Part {
    let unjudged = |why: &str| Part {
        earned: 0,
        of: 0,
        says: format!("not judged: {why}"),
        notes: Vec::new(),
    };
    if let Some(why) = &explored.unread_heap {
        return unjudged(why);
    }
    let count =
        |is: fn(&RepeatedLoop) -> bool| explored.repeated.iter().filter(|way| is(way)).count();
    let keep = count(|way| way.keeps().is_some());
    // Those a kept report does not count, for it was made before they were, are at least the ones it holds.
    let untold = explored.ways_back.max(explored.repeated.len());
    let told = count(|way| way.growth != Growth::Unsettled);
    let untold = untold - told;
    if told == 0 {
        return unjudged(match untold {
            0 => "no way led back to where it began",
            _ => "the ways back led elsewhere, or the time was over",
        });
    }
    let ways = counted(told as u64, "way there and back", "ways there and back");
    let mut notes = Vec::new();
    if untold > 0 {
        notes.push(format!(
            "{} not told: it led elsewhere, or the time was over",
            counted(untold as u64, "more was", "more were")
        ));
    }
    Part {
        earned: left_of(MEMORY_WEIGHS, keep, A_LEAK_COSTS),
        of: MEMORY_WEIGHS,
        says: match keep {
            0 => format!("{ways}, repeated: none left 4 KiB or more each time"),
            keep => format!("{ways}, repeated: {keep} left more on the heap each time"),
        },
        notes,
    }
}

impl Score {
    /// The score of `explored` and these `frames`.
    pub(super) fn of(explored: &Exploration, frames: &Frames) -> Self {
        let failures = explored.found.len();
        let failed = Part {
            earned: left_of(FAILURES_WEIGH, failures, A_FAILURE_COSTS),
            of: FAILURES_WEIGH,
            says: match failures {
                0 => "none found".to_owned(),
                1 => "1 found".to_owned(),
                many => format!("{many} found"),
            },
            notes: Vec::new(),
        };
        let speed = speed(frames);
        let screen = screen(explored);
        let memory = memory(explored);
        let parts = [&failed, &speed, &screen, &memory];
        let sum = |points: fn(&Part) -> u8| -> u32 {
            parts.iter().map(|part| u32::from(points(part))).sum()
        };
        let (earned, of) = (sum(|part| part.earned), sum(|part| part.of));
        // Rounded to the nearest whole; `of` is the weight of the failures at least.
        let total = u8::try_from((earned * 200 + of) / (of * 2)).unwrap_or(100);
        let verdict = match (failures, total) {
            (1.., _) => CheckVerdict::Failing,
            (0, 90..) => CheckVerdict::Good,
            (0, 50..) => CheckVerdict::NeedsWork,
            (0, _) => CheckVerdict::Critical,
        };
        Self {
            total,
            verdict,
            failures: failed,
            speed,
            screen,
            memory,
        }
    }
}

/// What the steps of a check showed beside the failures.
#[derive(Debug, Default)]
pub(super) struct StepReport {
    pub(super) frames: Frames,
    pub(super) slow: Vec<SlowStep>,
    pub(super) views: Vec<ViewCost>,
    pub(super) spares: Vec<Spare>,
}

/// A view that built again and again because its parent did, and what would let it be skipped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct CouldSkip {
    /// The view's name.
    view: String,
    /// Where it is created, in a build that keeps it.
    created_at: Option<String>,
    /// Its builds that had its parent's build for a cause.
    builds: u64,
    /// What lets it be skipped.
    how: String,
}

/// What a check found, the heaviest first in each list.
#[derive(Debug, Serialize)]
pub(super) struct Report<'a> {
    /// The package of the binary or example checked.
    package: &'a str,
    /// The binary or example checked.
    app: &'a str,
    pub(super) score: Score,
    /// The command that takes the same steps again.
    repeat: String,
    /// How long the check took, in seconds.
    seconds: f64,
    frames: Frames,
    exploration: &'a Exploration,
    slow_steps: Vec<SlowStep>,
    /// The views by the time their builds took.
    views: Vec<ViewCost>,
    /// The application's views that built because their parent did and were never skipped.
    could_skip: Vec<CouldSkip>,
    /// The places of the application whose elements another shape has fewer of.
    spares: Vec<Spare>,
    /// What is new since the report the check was held against.
    #[serde(skip_serializing_if = "Option::is_none")]
    against: Option<Against>,
}

impl<'a> Report<'a> {
    /// The report of `exploration` over `app`, the target of `package` that was checked.
    pub(super) fn new(
        app: &'a str,
        package: &'a str,
        repeat: String,
        lasted: Duration,
        exploration: &'a Exploration,
        shown: StepReport,
    ) -> Self {
        let StepReport {
            frames,
            mut slow,
            mut views,
            spares,
        } = shown;
        slow.sort_by(|left, right| right.late_ms.total_cmp(&left.late_ms));
        views.sort_by(|left, right| right.ms.total_cmp(&left.ms));
        let mut could_skip: Vec<_> = views
            .iter()
            .filter_map(|view| could_skip(view, &[package, app]))
            .collect();
        could_skip.sort_by_key(|view| std::cmp::Reverse(view.builds));
        Self {
            package,
            app,
            score: Score::of(exploration, &frames),
            repeat,
            seconds: lasted.as_secs_f64(),
            frames,
            exploration,
            slow_steps: slow,
            views,
            could_skip,
            spares,
            against: None,
        }
    }

    /// Says too what is new since `earlier`.
    pub(super) fn hold_against(&mut self, earlier: &Earlier) {
        self.against = Some(Against::of(
            earlier,
            &Now {
                repeat: &self.repeat,
                frames: &self.frames,
                exploration: self.exploration,
            },
        ));
    }

    /// What is new since the check this one was held against.
    pub(super) fn against(&self) -> Option<&Against> {
        self.against.as_ref()
    }
}

/// Whether the type `type_name` is of the application whose crates are named `own`, and not of the
/// framework: a crate named `flui` or `flui_…` is the framework's unless it is one of `own`.
fn is_the_apps(type_name: &str, own: &[&str]) -> bool {
    let krate = type_name
        .trim_start_matches(['&', '<'])
        .split("::")
        .next()
        .unwrap_or_default();
    let is_own = own.iter().any(|own| own.replace('-', "_") == krate);
    is_own || !(krate == "flui" || krate.starts_with("flui_"))
}

/// What lets `view` be skipped, where it is a view of the application that built again and again
/// because its parent did and was never skipped: a build for a cause of its own (its state, a signal
/// it read) no comparison spares, and a view of the framework is not the application's to change.
fn could_skip(view: &ViewCost, own: &[&str]) -> Option<CouldSkip> {
    let why = view.uncompared.as_deref()?;
    let for_its_parent: u64 = view
        .causes
        .iter()
        .filter(|count| count.cause == BuildCause::ParentUpdate)
        .map(|count| count.builds)
        .sum();
    (is_the_apps(&view.type_name, own) && view.skips == 0 && for_its_parent >= BUILDS_WORTH_A_LINE)
        .then(|| CouldSkip {
            view: view.view.clone(),
            created_at: view.created_at.clone(),
            builds: for_its_parent,
            how: lets_it_skip(why),
        })
}

/// What lets a view be skipped that builds whenever its parent does because of `uncompared`
/// ([`ViewCost::uncompared`]).
fn lets_it_skip(uncompared: &str) -> String {
    match uncompared {
        "hand_written" => {
            "it implements `View` by hand and compares nothing: answer in `should_skip_rebuild`"
                .to_owned()
        }
        "always_rebuild" => "it declines to be skipped (`always_rebuild`)".to_owned(),
        "enum" => "it is an enum without `PartialEq`: derive it".to_owned(),
        field => format!(
            "its field `{field}` has a type with no comparison: `#[derive(ViewValue)]` on that type"
        ),
    }
}

/// ` (place)` for a view created at `place`.
fn at(created_at: Option<&str>) -> String {
    created_at.map_or_else(String::new, |at| format!(" ({at})"))
}

/// What `work` was, in words: `layout of Row`.
fn done(work: &CheckedWork) -> String {
    let kind = work.kind.name();
    match work.kind {
        WorkKind::Phase => "work of the frame beside its build, layout and paint".to_owned(),
        WorkKind::Semantics | WorkKind::Scene => kind.to_owned(),
        // The walk itself is told as `layout pass`.
        _ if work.name.starts_with(kind) => work.name.clone(),
        _ => format!("{kind} of {}", short_type_name(&work.name)),
    }
}

/// The lines of a list that are not shown.
fn rest(f: &mut fmt::Formatter<'_>, all: usize) -> fmt::Result {
    match all.saturating_sub(SHOWN) {
        0 => Ok(()),
        more => writeln!(f, "  and {more} more, all of them with --json"),
    }
}

impl Report<'_> {
    fn slow_steps(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.slow_steps.is_empty() {
            return Ok(());
        }
        writeln!(f, "\nSLOW STEPS")?;
        for slow in self.slow_steps.iter().take(SHOWN) {
            let frames = counted(slow.frames, "frame", "frames");
            let frames = match slow.dropped {
                Some(dropped) => format!("{dropped} of {frames} late"),
                None => frames,
            };
            writeln!(
                f,
                "  step {}, {}: {:.1} ms late, the longest frame {:.1} ms, {frames}",
                slow.step, slow.action, slow.late_ms, slow.worst_ms,
            )?;
            if let Some(work) = &slow.longest {
                writeln!(
                    f,
                    "      in that frame: {}{}, {:.2} ms",
                    done(work),
                    at(work.created_at.as_deref()),
                    work.ms
                )?;
            } else if let Some(view) = &slow.costliest_view {
                writeln!(
                    f,
                    "      most build time: {}{}, {:.2} ms",
                    view.view,
                    at(view.created_at.as_deref()),
                    view.ms
                )?;
            }
        }
        rest(f, self.slow_steps.len())
    }

    fn views(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.views.is_empty() {
            writeln!(f, "\nMOST BUILD TIME")?;
        }
        for view in self.views.iter().take(VIEWS_SHOWN) {
            writeln!(
                f,
                "  {}{}: {:.2} ms in {}, skipped {}",
                view.view,
                at(view.created_at.as_deref()),
                view.ms,
                counted(view.builds, "build", "builds"),
                counted(view.skips, "time", "times")
            )?;
        }
        if self.could_skip.is_empty() {
            return Ok(());
        }
        writeln!(f, "\nVIEWS BUILT BECAUSE THEIR PARENT DID, NEVER SKIPPED")?;
        for view in self.could_skip.iter().take(SHOWN) {
            writeln!(
                f,
                "  {}{}: {}",
                view.view,
                at(view.created_at.as_deref()),
                counted(view.builds, "such build", "such builds")
            )?;
            writeln!(f, "      {}", view.how)?;
        }
        rest(f, self.could_skip.len())
    }

    fn spares(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.spares.is_empty() {
            return Ok(());
        }
        writeln!(f, "\nELEMENTS TO SPARE")?;
        for spare in self.spares.iter().take(SHOWN) {
            writeln!(
                f,
                "  {} ({}): {} on one screen, {} too many",
                spare.shape,
                spare.created_at,
                counted(spare.times as u64, "time", "times"),
                counted(spare.elements as u64, "element", "elements"),
            )?;
            writeln!(f, "      {}", spare.how)?;
        }
        rest(f, self.spares.len())
    }

    fn defects(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let defects = &self.exploration.defects;
        if defects.is_empty() {
            return Ok(());
        }
        writeln!(f, "\nSCREEN DEFECTS")?;
        for defect in defects.iter().take(SHOWN) {
            writeln!(f, "  {defect}")?;
        }
        rest(f, defects.len())
    }
}

impl fmt::Display for Report<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Score {
            total,
            verdict,
            failures,
            speed,
            screen,
            memory,
        } = &self.score;
        let explored = self.exploration;
        writeln!(f, "{}: {total} of 100, {}", self.app, words(*verdict))?;
        writeln!(
            f,
            "{}, {}, {} in {:.0} s\n",
            counted(explored.steps.into(), "step", "steps"),
            counted(explored.screens as u64, "screen", "screens"),
            counted(self.frames.count, "frame", "frames"),
            self.seconds
        )?;
        for (name, part) in [
            ("Failures", failures),
            ("Speed", speed),
            ("Screen", screen),
            ("Memory", memory),
        ] {
            let points = match part.of {
                0 => "  -  ".to_owned(),
                of => format!("{:>2}/{of}", part.earned),
            };
            writeln!(f, "  {name:<9} {points}  {}", part.says)?;
            for note in &part.notes {
                writeln!(f, "  {:<9} {:<5}  {note}", "", "")?;
            }
        }
        if !explored.is_clean() {
            writeln!(f, "\nFAILURES\n{explored}")?;
        }
        // What the exploration says of itself under FAILURES holds this and what is told of a clean one below.
        if let (Some(why), true) = (&explored.cut_short, explored.is_clean()) {
            writeln!(f, "\nThe check ended early: {why}")?;
        }
        if let Some(against) = &self.against {
            against.fmt(f)?;
        }
        let keep: Vec<_> = (explored.repeated.iter())
            .filter(|way| way.keeps().is_some())
            .collect();
        if !keep.is_empty() && explored.is_clean() {
            writeln!(f, "\nMEMORY THAT STAYS")?;
            for way in keep.iter().take(SHOWN) {
                writeln!(f, "  {way}")?;
            }
            rest(f, keep.len())?;
        }
        self.slow_steps(f)?;
        self.views(f)?;
        self.spares(f)?;
        self.defects(f)?;
        if !explored.silent.is_empty() && explored.is_clean() {
            writeln!(f, "\nCONTROLS THAT DID NOTHING")?;
            for step in explored.silent.iter().take(SHOWN) {
                writeln!(f, "  {step}")?;
            }
            rest(f, explored.silent.len())?;
        }
        writeln!(f, "\nThe same steps again: {}", self.repeat)
    }
}

impl Report<'_> {
    /// The report as a client of the run reads it (`app.check`).
    pub(super) fn answer(&self) -> CheckReport {
        fn listed<T, U>(all: &[T], told: impl Fn(&T) -> U) -> Vec<U> {
            all.iter().take(MAX_LISTED).map(told).collect()
        }
        let part = |part: &Part| {
            let mut told = CheckPart::default();
            told.earned = part.earned;
            told.of = part.of;
            told.says = brief(&part.says);
            told.notes = part.notes.iter().map(brief).collect();
            told
        };
        let named = |view: &str, created_at: &Option<String>, ms: f64| {
            let mut told = CheckedView::default();
            view.clone_into(&mut told.view);
            told.created_at.clone_from(created_at);
            told.ms = ms;
            told
        };
        let explored = self.exploration;
        let mut report = CheckReport::default();
        report.score = self.score.total;
        report.verdict = self.score.verdict;
        report.failures = part(&self.score.failures);
        report.speed = part(&self.score.speed);
        report.screen = part(&self.score.screen);
        report.memory = part(&self.score.memory);
        report.steps = explored.steps;
        report.screens = u32::try_from(explored.screens).unwrap_or(u32::MAX);
        report.found = listed(&explored.found, |found| failure_told(found, self.app));
        let leaks: Vec<_> = (explored.repeated.iter())
            .filter(|way| way.keeps().is_some())
            .collect();
        report.leaks = listed(&leaks, brief);
        report.late_steps = listed(&self.slow_steps, |slow| {
            let mut told = LateStep::default();
            told.action = brief(&slow.action);
            told.late_ms = slow.late_ms;
            told.worst_ms = slow.worst_ms;
            let view = slow.costliest_view.as_ref();
            told.view = view.map(|view| named(&view.view, &view.created_at, view.ms));
            told.longest.clone_from(&slow.longest);
            told
        });
        report.costliest_views = listed(&self.views, |view| {
            named(&view.view, &view.created_at, view.ms)
        });
        report.could_skip = listed(&self.could_skip, |view| {
            let mut told = SkippableView::default();
            told.view.clone_from(&view.view);
            told.created_at.clone_from(&view.created_at);
            told.builds = view.builds;
            told.how.clone_from(&view.how);
            told
        });
        report.defects = listed(&explored.defects, screen_defect);
        report.silent = listed(&explored.silent, brief);
        // The costliest views are a choice among all there are, and leave nothing out.
        let omitted = [
            leaks.len(),
            self.slow_steps.len(),
            self.could_skip.len(),
            explored.defects.len(),
            explored.silent.len(),
        ]
        .map(|all| all.saturating_sub(MAX_LISTED));
        report.omitted = u32::try_from(omitted.iter().sum::<usize>()).unwrap_or(u32::MAX);
        report.cut_short = explored.cut_short.as_ref().map(brief);
        report.since = self.against.as_ref().map(Against::answer);
        report
    }
}

#[cfg(test)]
pub(super) mod tests {
    use flui_protocol::audit::AuditRule;
    use flui_protocol::emulation::TextScale;
    use flui_protocol::perf::{CauseCount, Distribution, FrameSample};

    use super::*;

    /// A span of `times` frames against a period of 10 ms.
    pub(in crate::commands::check) fn span(times: &[f64]) -> PerfReport {
        let longest = times.iter().copied().fold(0.0, f64::max);
        let mut cost = PerfReport::default();
        cost.frames = times.len() as u64;
        cost.frame_time = Distribution::new(longest, longest, longest, longest, longest);
        cost.refresh_period_ms = Some(10.0);
        cost.dropped = Some(0);
        cost.worst = times
            .iter()
            .enumerate()
            .map(|(frame, ms)| FrameSample::new(frame as u64, *ms))
            .collect();
        cost
    }

    fn frames(spans: &[&[f64]]) -> Frames {
        let mut frames = Frames::default();
        for times in spans {
            frames.take(&span(times), Duration::from_secs(1));
        }
        frames
    }

    /// An exploration that found `failures` failures and repeated nothing.
    fn failing(failures: usize) -> Exploration {
        let failure = serde_json::json!({
            "violation": { "broken": { "name": "a rule", "message": "it does not hold" } },
            "steps": [], "first": 1, "runs": 1, "is_minimal": true,
            "again": { "failed": 3, "runs": 3 }, "times": 1, "patience": { "secs": 0, "nanos": 0 },
        });
        serde_json::from_value(serde_json::json!({
            "seed": 7, "steps": 12, "launches": 1, "screens": 2, "places": [],
            "silent": [], "refused": [], "found": vec![failure; failures], "cut_short": null,
            "audits": { "answered": 1, "unanswered": 0 },
        }))
        .expect("an exploration")
    }

    /// `growths` as an exploration repeats ways and tells of each.
    fn repeating(growths: &[serde_json::Value]) -> Exploration {
        let mut explored = serde_json::to_value(failing(0)).expect("it is JSON");
        let ways = growths.iter().map(|growth| {
            serde_json::json!({
                "way": [], "round": [{ "act": { "press": "Escape" } }], "heap": [1, 2, 3],
                "growth": growth,
            })
        });
        explored["repeated"] = ways.collect();
        serde_json::from_value(explored).expect("an exploration")
    }

    /// Each way that keeps memory costs half of the memory part; one not told apart costs nothing and is
    /// said, and an app whose memory could not be judged scores as if there were no such part.
    #[test]
    fn a_way_that_keeps_memory_costs_and_one_not_told_does_not() {
        let settled = || serde_json::json!({ "kind": "settled" });
        let unsettled = || serde_json::json!({ "kind": "unsettled" });
        let steady = || serde_json::json!({ "kind": "steady", "bytes_per_round": 10_000 });
        let rows = [
            (
                vec![settled()],
                100,
                "1 way there and back, repeated: none left 4 KiB or more each time",
            ),
            (
                vec![settled(), steady()],
                // 110 of the 120 points there are.
                92,
                "2 ways there and back, repeated: 1 left more on the heap each time",
            ),
            (vec![steady(), steady(), steady()], 83, "3 left more"),
            (
                vec![unsettled()],
                100,
                "not judged: the ways back led elsewhere",
            ),
            (vec![], 100, "not judged: no way led back"),
        ];
        for (growths, total, says) in rows {
            let score = Score::of(&repeating(&growths), &frames(&[&[4.0]]));
            assert_eq!(score.total, total, "{growths:?}: {score:?}");
            assert!(score.memory.says.contains(says), "{growths:?}: {score:?}");
        }
        let explored = repeating(&[settled(), unsettled()]);
        let score = Score::of(&explored, &frames(&[&[4.0]]));
        assert_eq!(
            score.memory.notes,
            ["1 more was not told: it led elsewhere, or the time was over"]
        );
        // Seen by the search, and never told: the time was over, or they led elsewhere.
        let mut untold = failing(0);
        untold.ways_back = 3;
        let score = Score::of(&untold, &frames(&[&[4.0]]));
        assert_eq!(
            score.memory.says,
            "not judged: the ways back led elsewhere, or the time was over"
        );
        let mut unread = failing(0);
        unread.unread_heap = Some("it allocates by itself".to_owned());
        let score = Score::of(&unread, &frames(&[&[4.0]]));
        assert_eq!((score.total, score.memory.of), (100, 0), "{score:?}");
        assert_eq!(score.memory.says, "not judged: it allocates by itself");
    }

    /// `count` defects of one rule, each worded its own way.
    fn defects(count: usize) -> serde_json::Value {
        let defects = (1..=count).map(|at| {
            serde_json::json!({
                "rule": "unnamed", "detail": format!("the {} button has no name", "a".repeat(at)),
                "elements": 1, "steps": [], "is_seen_again": true,
            })
        });
        defects.collect()
    }

    /// An exploration that failed nowhere and found `count` defects.
    fn with_defects(count: usize) -> Exploration {
        let mut explored = failing(0);
        explored.defects = serde_json::from_value(defects(count)).expect("defects");
        explored
    }

    fn audits(told: serde_json::Value) -> flui_driver::explore::Audits {
        serde_json::from_value(told).expect("what became of the audits")
    }

    /// A view of `type_name` that built `builds` times for `cause`, not compared for `uncompared`.
    pub(in crate::commands::check) fn view(
        type_name: &str,
        cause: BuildCause,
        builds: u64,
        uncompared: Option<&str>,
    ) -> ViewCost {
        let name = type_name.rsplit("::").next().unwrap_or(type_name);
        let mut view = ViewCost::new(name, type_name);
        view.builds = builds;
        view.causes = vec![CauseCount::new(cause, builds)];
        view.uncompared = uncompared.map(str::to_owned);
        view
    }

    /// The time over the refresh period is what counts as late, frame by frame, and a second with no
    /// late frame thins it out.
    #[test]
    fn late_time_is_what_ran_past_the_period_for_each_second_measured() {
        let mut measured = Frames::default();
        let late = measured.take(&span(&[4.0, 16.0, 12.0]), Duration::from_secs(1));
        assert!((late - 8.0).abs() < 1e-9, "{late}");
        assert_eq!(measured.late_a_second(), Some(8.0));
        measured.take(&span(&[4.0]), Duration::from_secs(1));
        assert_eq!(measured.late_a_second(), Some(4.0));
        assert_eq!(measured.p95_ms(), Some(16.0));
        assert!(!measured.late_is_a_floor);
    }

    /// A span that presented more frames than it kept says the late time is a floor only where every
    /// frame it kept ran late: with one kept frame in time, none it left out was late.
    #[test]
    fn late_time_is_a_floor_only_where_a_late_frame_may_be_left_out() {
        let mut all_kept_late = span(&[16.0, 12.0]);
        all_kept_late.frames = 3;
        let mut measured = Frames::default();
        measured.take(&all_kept_late, Duration::from_secs(1));
        assert!(measured.late_is_a_floor);
        let score = Score::of(&failing(0), &measured);
        assert!(score.speed.says.contains("at least 8.0 ms"), "{score:?}");
        assert_eq!(measured.p95_ms(), None, "not every frame was kept");

        let mut one_in_time = span(&[16.0, 9.0]);
        one_in_time.frames = 3;
        let mut measured = Frames::default();
        measured.take(&one_in_time, Duration::from_secs(1));
        assert!(!measured.late_is_a_floor);
    }

    /// The dropped frames are a count only while every span gave one.
    #[test]
    fn dropped_frames_are_counted_while_every_span_says() {
        let mut dropping = span(&[4.0]);
        dropping.dropped = Some(2);
        let mut measured = Frames::default();
        measured.take(&dropping, Duration::from_secs(1));
        measured.take(&dropping, Duration::from_secs(1));
        assert_eq!(measured.dropped, Some(4));
        let mut silent = span(&[4.0]);
        silent.dropped = None;
        measured.take(&silent, Duration::from_secs(1));
        assert_eq!(measured.dropped, None);
        measured.take(&dropping, Duration::from_secs(1));
        assert_eq!(measured.dropped, None, "a count of some spans is no count");
    }

    /// A span that names no refresh period is judged against 60 Hz, and the score says so.
    #[test]
    fn a_span_with_no_period_is_judged_against_sixty_hertz() {
        let mut cost = span(&[26.0]);
        cost.refresh_period_ms = None;
        let mut measured = Frames::default();
        let late = measured.take(&cost, Duration::from_secs(1));
        assert!((late - (26.0 - ASSUMED_PERIOD_MS)).abs() < 1e-9, "{late}");
        let score = Score::of(&failing(0), &measured);
        assert!(
            score
                .speed
                .notes
                .iter()
                .any(|note| note.contains("judged against 60 Hz")),
            "{score:?}"
        );
    }

    /// Each bound of the speed part, and each cost of the other two.
    #[test]
    fn the_score_follows_its_bounds() {
        let rows: [(usize, &[f64], usize, u8, &str); 8] = [
            (0, &[4.0], 0, 100, "good"),
            // 5 ms late a second is still smooth.
            (0, &[15.0], 0, 100, "good"),
            // 10 ms late: half of the speed part.
            (0, &[20.0], 0, 85, "needs work"),
            // 20 ms late: none of it.
            (0, &[30.0], 0, 70, "needs work"),
            (0, &[4.0], 2, 90, "good"),
            (0, &[4.0], 7, 70, "needs work"),
            (1, &[4.0], 0, 80, "failing"),
            (3, &[40.0], 9, 0, "failing"),
        ];
        for (failures, times, defects, total, verdict) in rows {
            let mut explored = failing(failures);
            explored.defects = with_defects(defects).defects;
            let score = Score::of(&explored, &frames(&[times]));
            assert_eq!(
                (score.total, words(score.verdict)),
                (total, verdict),
                "{failures} failures, {times:?}, {defects} defects"
            );
        }
    }

    /// A part that could not be judged earns nothing and weighs nothing, and says why: a run that
    /// measured no frame, and one whose screens no audit answered, which is not a run with no defect.
    #[test]
    fn a_part_that_could_not_be_judged_is_left_out_of_the_score() {
        let score = Score::of(&with_defects(3), &Frames::default());
        assert_eq!(score.total, 79, "{score:?}");
        assert_eq!(score.speed.of, 0);
        assert!(score.speed.says.contains("not judged"));

        let mut unanswered = failing(0);
        unanswered.audits = audits(serde_json::json!({
            "answered": 0, "unanswered": 4, "why_unanswered": "the app is busy",
        }));
        let score = Score::of(&unanswered, &frames(&[&[20.0]]));
        assert_eq!((score.screen.earned, score.screen.of), (0, 0), "{score:?}");
        assert!(score.screen.says.contains("not judged"), "{score:?}");
        let said = ["4 audits went unanswered: the app is busy"];
        assert_eq!(score.screen.notes, said);
        // 40 of the failures and 15 of the speed, of 70.
        assert_eq!(score.total, 79, "{score:?}");

        let unmeasured = Frames {
            unmeasured: 2,
            ..Frames::default()
        };
        let mut unaudited = failing(1);
        unaudited.audits = audits(serde_json::json!({ "answered": 0, "unanswered": 0 }));
        let score = Score::of(&unaudited, &unmeasured);
        assert_eq!(
            (score.total, words(score.verdict)),
            (50, "failing"),
            "{score:?}"
        );
        assert!(score.speed.notes[0].contains("2 spans of steps went unmeasured"));
    }

    /// What an audit left out stands beside the screen part, and so does what one with larger text did.
    #[test]
    fn what_the_audits_left_out_is_said() {
        let mut explored = failing(0);
        explored.audits = audits(serde_json::json!({
            "answered": 84, "unanswered": 0, "truncated": 12,
            "not_checked": [
                { "rule": "text_contrast", "audits": 1, "reason": "no frame was drawn" },
                { "rule": "unreachable", "audits": 84, "reason": "é".repeat(80) },
            ],
        }));
        explored.audits_at_larger_text = audits(serde_json::json!({
            "answered": 3, "unanswered": 1, "why_unanswered": "it is hidden",
            "not_checked": [{ "rule": "text_cut", "audits": 2, "reason": "a text is not laid out" }],
        }));
        let score = Score::of(&explored, &Frames::default());
        assert_eq!(
            score.screen.notes,
            [
                "an audit left 12 findings unread, more than it carries".to_owned(),
                "text_contrast was not checked in 1 of 84 audits: no frame was drawn".to_owned(),
                format!(
                    "unreachable was not checked in 84 of 84 audits: {}…",
                    "é".repeat(72)
                ),
                "1 audit with larger text went unanswered: it is hidden".to_owned(),
                "text_cut was not checked in 2 of 3 audits with larger text: a text is not laid out"
                    .to_owned(),
            ]
        );
    }

    /// A defect that larger text alone shows costs as another does, and the part says how many are of those.
    #[test]
    fn a_defect_of_larger_text_is_told_as_that() {
        for (count, of_larger, says) in [
            (2, 0, "2 defects"),
            (3, 1, "3 defects, 1 of them with larger text only"),
            (1, 1, "1 defect, with larger text only"),
        ] {
            let mut explored = with_defects(count);
            for defect in explored.defects.iter_mut().take(of_larger) {
                defect.text_scale = Some(TextScale::DOUBLE);
            }
            let screen = screen(&explored);
            assert_eq!(screen.says, says);
            assert_eq!(usize::from(screen.earned), 30 - 5 * count);
        }
    }

    /// The advice follows why the view is not compared.
    #[test]
    fn what_lets_a_view_skip_follows_why_it_is_not_compared() {
        assert!(lets_it_skip("hand_written").contains("should_skip_rebuild"));
        assert!(lets_it_skip("enum").contains("PartialEq"));
        assert!(lets_it_skip("on_press").contains("field `on_press`"));
    }

    /// Only a view of the application that built for its parent's build, often and never skipped, is
    /// told how to be skipped: a comparison spares no build the view's own state asked for.
    #[test]
    fn only_builds_for_the_parents_build_are_worth_a_comparison() {
        let own = ["flui-checked", "shop"];
        let parent = BuildCause::ParentUpdate;
        let told = |view: &ViewCost| could_skip(view, &own).map(|told| told.builds);
        assert_eq!(
            told(&view("shop::Row", parent, 3, Some("on_press"))),
            Some(3)
        );
        assert_eq!(told(&view("shop::Row", parent, 2, Some("on_press"))), None);
        assert_eq!(told(&view("shop::Row", parent, 9, None)), None);
        assert_eq!(
            told(&view("shop::Row", BuildCause::StateChange, 9, Some("enum"))),
            None
        );
        let mut skipped = view("shop::Row", parent, 9, Some("enum"));
        skipped.skips = 1;
        assert_eq!(told(&skipped), None);
        // The parent's builds among others are the ones counted.
        let mut mixed = view("shop::Row", BuildCause::StateChange, 9, Some("enum"));
        mixed.causes.push(CauseCount::new(parent, 4));
        assert_eq!(told(&mixed), Some(4));
        // The framework's views are not the application's to change; a crate of the application
        // named like the framework's is.
        let framework = view("flui_widgets::basic::Padding", parent, 9, Some("enum"));
        assert_eq!(told(&framework), None);
        assert_eq!(told(&view("flui::Text", parent, 9, Some("enum"))), None);
        let own_crate = view("flui_checked::CounterView", parent, 9, Some("enum"));
        assert_eq!(told(&own_crate), Some(9));
        assert_eq!(told(&view("fluid::Wave", parent, 9, Some("enum"))), Some(9));
    }

    /// The report a person reads: every list with its heaviest line first, and the command that takes
    /// the steps again.
    #[test]
    fn the_report_names_each_thing_found() {
        let mut exploration = repeating(&[
            serde_json::json!({ "kind": "steady", "bytes_per_round": 10_000 }),
            serde_json::json!({ "kind": "settled" }),
        ]);
        exploration.defects = serde_json::from_value(serde_json::json!([
            {
                "rule": "unnamed", "detail": "this button has no accessible name", "elements": 3,
                "steps": [], "is_seen_again": true,
            },
            {
                "rule": "text_cut", "detail": "the text needs more room", "elements": 1,
                "element": { "role": "button", "name": "Buy" }, "is_seen_again": true, "text_scale": 2.0,
                "steps": [
                    { "act": { "on": [{ "role": "button", "name": "Open" }, "tap"] } },
                    { "act": { "text_scale": 2.0 } },
                ],
            },
        ]))
        .expect("defects");
        let mut measured = Frames::default();
        let mut cost = span(&[40.0, 4.0]);
        cost.dropped = None;
        measured.take(&cost, Duration::from_secs(2));
        let mut built = view("shop::Row", BuildCause::ParentUpdate, 5, Some("on_press"));
        built.created_at = Some("src/shop.rs:14:9".to_owned());
        built.ms = 3.5;
        let laid_out = CheckedWork::new(
            WorkKind::Layout,
            "flui_objects::flex::RenderFlex",
            None,
            21.5,
        );
        let step_report = StepReport {
            frames: measured,
            slow: vec![
                SlowStep {
                    step: 3,
                    action: "tap button \"Add\"".to_owned(),
                    worst_ms: 12.0,
                    late_ms: 2.0,
                    frames: 1,
                    dropped: Some(1),
                    longest: None,
                    costliest_view: None,
                },
                SlowStep {
                    step: 9,
                    action: "tap button \"Open\", then tap button \"Buy\"".to_owned(),
                    worst_ms: 40.0,
                    late_ms: 30.0,
                    frames: 2,
                    dropped: None,
                    longest: Some(laid_out),
                    costliest_view: Some(ViewAt {
                        view: "Row".to_owned(),
                        created_at: Some("src/shop.rs:14:9".to_owned()),
                        ms: 3.5,
                    }),
                },
            ],
            views: vec![built],
            spares: vec![Spare {
                shape: "SizedBox > Align".to_owned(),
                created_at: "src/shop.rs:20:9".to_owned(),
                times: 60,
                elements: 60,
                how: "one `Container` states all of it",
            }],
        };
        let report = Report::new(
            "shop",
            "shop",
            "flui check --seed 7 --steps 12 --for 45s".to_owned(),
            Duration::from_secs(9),
            &exploration,
            step_report,
        );
        let text = report.to_string();
        // 40, 8 of the speed (15 ms late a second is half-way from 10 to 20), 20 (two defects), 10 (one
        // way that keeps memory): 78 of 120.
        let wanted = "\
shop: 65 of 100, needs work
12 steps, 2 screens, 2 frames in 9 s

  Failures  40/40  none found
  Speed      8/30  frames ran 15.0 ms late a second (smooth under 5, disturbing from 10)
                   95 of 100 frames under 40.0 ms, the longest 40.0 ms
  Screen    20/30  2 defects, 1 of them with larger text only
  Memory    10/20  2 ways there and back, repeated: 1 left more on the heap each time

MEMORY THAT STAYS
  about 9.8 KiB stay each time: press Escape

SLOW STEPS
  step 9, tap button \"Open\", then tap button \"Buy\": 30.0 ms late, the longest frame 40.0 ms, 2 frames
      in that frame: layout of RenderFlex, 21.50 ms
  step 3, tap button \"Add\": 2.0 ms late, the longest frame 12.0 ms, 1 of 1 frame late

MOST BUILD TIME
  Row (src/shop.rs:14:9): 3.50 ms in 5 builds, skipped 0 times

VIEWS BUILT BECAUSE THEIR PARENT DID, NEVER SKIPPED
  Row (src/shop.rs:14:9): 5 such builds
      its field `on_press` has a type with no comparison: `#[derive(ViewValue)]` on that type

ELEMENTS TO SPARE
  SizedBox > Align (src/shop.rs:20:9): 60 times on one screen, 60 elements too many
      one `Container` states all of it

SCREEN DEFECTS
  unnamed: this button has no accessible name (3 elements)
  text_cut: button \"Buy\": the text needs more room
    1. tap button \"Open\"
    2. set the text to 2 times its size

The same steps again: flui check --seed 7 --steps 12 --for 45s
";
        assert_eq!(text, wanted, "{text}");

        // A client of the run is told the same, in fields.
        let told = report.answer();
        assert_eq!((told.score, told.verdict), (65, CheckVerdict::NeedsWork));
        assert_eq!((told.steps, told.screens), (12, 2));
        let parts = [&told.failures, &told.speed, &told.screen, &told.memory];
        assert_eq!(parts.map(|part| part.earned), [40, 8, 20, 10]);
        assert_eq!(parts.map(|part| part.of), [40, 30, 30, 20]);
        assert!(told.screen.says.starts_with("2 defects"), "{told:?}");
        assert_eq!(told.speed.notes.len(), 1, "{told:?}");
        assert_eq!(told.leaks, ["about 9.8 KiB stay each time: press Escape"]);
        let actions: Vec<_> = told.late_steps.iter().map(|step| &step.action).collect();
        assert_eq!(
            actions,
            [
                "tap button \"Open\", then tap button \"Buy\"",
                "tap button \"Add\""
            ]
        );
        let slowest = &told.late_steps[0];
        assert_eq!((slowest.late_ms, slowest.worst_ms), (30.0, 40.0));
        let longest = slowest
            .longest
            .as_ref()
            .expect("what kept its longest frame");
        assert_eq!((longest.kind, longest.ms), (WorkKind::Layout, 21.5));
        let view = slowest.view.as_ref().expect("the view it built longest");
        assert_eq!(view.created_at.as_deref(), Some("src/shop.rs:14:9"));
        assert_eq!(told.costliest_views, std::slice::from_ref(view));
        assert_eq!(
            (&*told.could_skip[0].view, told.could_skip[0].builds),
            ("Row", 5)
        );
        assert!(told.could_skip[0].how.contains("`on_press`"), "{told:?}");
        let [unnamed, cut] = told.defects.as_slice() else {
            panic!("two defects: {told:?}");
        };
        assert_eq!((unnamed.rule, unnamed.elements), (AuditRule::Unnamed, 3));
        assert_eq!(
            (unnamed.text_scale, unnamed.steps.as_deref()),
            (None, Some(&[][..]))
        );
        assert_eq!(cut.element.as_deref(), Some("button \"Buy\""));
        assert_eq!(cut.text_scale, Some(TextScale::DOUBLE));
        assert_eq!(cut.steps.as_ref().map(Vec::len), Some(2));
        assert!(told.found.is_empty() && told.since.is_none(), "{told:?}");
    }

    /// The endpoint closes a client it owes more than a megabyte, and the text in an answer is the application's.
    #[test]
    fn the_longest_answer_is_one_the_endpoint_keeps() {
        let named = "ж".repeat(20_000);
        let tap =
            serde_json::json!({ "act": { "on": [{ "role": "button", "name": named }, "tap"] } });
        let failure = serde_json::json!({
            "violation": { "broken": { "name": "a rule", "message": named } },
            "steps": vec![tap.clone(); 90], "first": 1, "runs": 1, "is_minimal": false,
            "again": { "failed": 3, "runs": 3 }, "times": 1, "patience": { "secs": 0, "nanos": 0 },
        });
        let mut explored = serde_json::to_value(failing(0)).expect("it is JSON");
        explored["found"] = vec![failure; 5].into();
        explored["silent"] = vec![tap.clone(); 90].into();
        let defect = serde_json::json!({
            "rule": "text_cut", "detail": named, "elements": 1, "steps": vec![tap; 90], "is_seen_again": false,
            "element": { "role": "button", "name": named },
        });
        explored["defects"] = vec![defect; 20].into();
        let explored: Exploration = serde_json::from_value(explored).expect("an exploration");
        let step_report = StepReport::default();
        let told = Report::new(
            "shop",
            "shop",
            String::new(),
            Duration::ZERO,
            &explored,
            step_report,
        );
        let told = told.answer();
        let steps = &told.found[0].steps;
        assert_eq!((steps.len(), told.found[0].more_steps), (50, 40));
        assert!(
            steps[0].starts_with("tap") && steps[0].ends_with('…'),
            "{}",
            steps[0]
        );
        assert_eq!(told.found[0].test, None);
        assert_eq!(told.omitted, 94, "82 taps and 12 defects");
        let line = serde_json::to_string(&told).expect("an answer");
        assert!(line.len() < 1 << 20, "{}", line.len());
    }

    /// A check the run made is what its next one is held against, unless it was cut short. A list too long
    /// for the answer ends in how many it leaves out.
    #[test]
    fn the_next_check_of_a_run_is_told_what_is_new_since_the_last() {
        let of = |explored| {
            let lasted = Duration::from_secs(1);
            Report::new(
                "shop",
                "shop",
                String::new(),
                lasted,
                explored,
                StepReport::default(),
            )
        };
        let explored = with_defects(1);
        let first = of(&explored);
        let last = Earlier::of(&first, &explored).expect("it is held against");

        let eleven = with_defects(11);
        let mut worse = of(&eleven);
        worse.hold_against(&last);
        let told = worse.answer();
        assert_eq!(told.defects.len(), MAX_LISTED);
        assert_eq!(told.omitted, 3);
        assert_eq!(told.screen.says, "11 defects");
        let since = told.since.expect("there was one before");
        assert_eq!(since.score, first.score.total);
        assert!(since.is_worse, "{since:?}");
        assert_eq!(since.says.len(), MAX_LISTED + 1, "{since:?}");
        assert!(
            since.says[0].starts_with("new defect: unnamed: the "),
            "{since:?}"
        );
        assert_eq!(since.says[MAX_LISTED], "and 2 more");

        let mut same = of(&explored);
        same.hold_against(&last);
        let since = same.answer().since.expect("there was one before");
        assert!(!since.is_worse, "{since:?}");

        let mut cut_short = failing(0);
        cut_short.cut_short = Some("the app did not start again".to_owned());
        assert!(Earlier::of(&of(&cut_short), &cut_short).is_none());
    }
}
