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

use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use flui_driver::explore::{Exploration, Growth, Repeated};
use flui_protocol::perf::{BuildCause, PerfReport, ViewCost};
use serde::{Deserialize, Serialize};

use super::against::{Against, Earlier, Now};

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
pub(super) const SHOWN: usize = 8;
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
    /// The view whose builds took the longest in it.
    pub(super) costliest_view: Option<ViewAt>,
}

/// A defect of a screen: what one rule says, in one wording, of the elements it finds.
#[derive(Debug, Clone, Serialize)]
pub(super) struct Defect {
    /// The rule broken.
    pub(super) rule: String,
    /// What is wrong, and what mends it, as `audit.screen` says it.
    pub(super) detail: String,
    /// The step after which it first showed; 0 for the screen the app opens with.
    pub(super) first_step: u32,
    /// How many of the audits showed it.
    pub(super) steps: u32,
    /// The most elements one audit showed it on.
    pub(super) elements: u32,
}

/// Defects told by their rule and their wording without its measures, so that a control that moved, or
/// a counter whose text changed, is the defect it was in an earlier check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct DefectKind {
    /// The rule broken.
    pub(super) rule: String,
    /// What is wrong, as the first finding of the kind worded it.
    pub(super) detail: String,
    /// The most elements one audit showed it on.
    pub(super) elements: u32,
}

impl DefectKind {
    /// Whether `other` is of the same kind.
    pub(super) fn is_like(&self, other: &Self) -> bool {
        self.rule == other.rule && without_measures(&self.detail) == without_measures(&other.detail)
    }
}

/// `detail` without what a control's place and size change: `#` stands for each number, its sign and its
/// fraction included, and for each colour, `…` for the sides a content stands past, and that a target is
/// clipped is left out. The texts a finding quotes stay, since they say which control it is.
pub(super) fn without_measures(detail: &str) -> String {
    // The words of `audit.screen`, which nothing but the finding's text carries.
    let mut detail = detail.to_owned();
    if let Some(from) = detail.find(", clipped from its ")
        && let Some(lasts) = detail[from..].find(" bounds")
    {
        detail.replace_range(from..from + lasts + " bounds".len(), "");
    }
    const PAST: &str = " standing up to ";
    if let Some(from) = detail.find(PAST)
        && let Some(lasts) = detail[from..].find(" edge, child ")
    {
        detail.replace_range(from + PAST.len()..from + lasts, "…");
    }
    let mut plain = String::with_capacity(detail.len());
    let mut rest = detail.chars().peekable();
    while let Some(c) = rest.next() {
        if c == '#' && rest.clone().take(6).filter(char::is_ascii_hexdigit).count() == 6 {
            plain.push('#');
            rest.nth(5);
            continue;
        }
        let is_a_sign = c == '-'
            && !plain.ends_with(char::is_alphanumeric)
            && rest.peek().is_some_and(char::is_ascii_digit);
        if !c.is_ascii_digit() && !is_a_sign {
            plain.push(c);
            continue;
        }
        plain.push('#');
        loop {
            while rest.next_if(char::is_ascii_digit).is_some() {}
            // A point ends a sentence where no digit follows it.
            let mut ahead = rest.clone();
            if ahead.next() != Some('.') || !ahead.next().is_some_and(|c| c.is_ascii_digit()) {
                break;
            }
            rest.next();
        }
    }
    plain
}

/// What became of the audits of the screens.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(super) struct Audits {
    /// The audits the app answered.
    pub(super) answered: u32,
    /// Those it did not.
    pub(super) unanswered: u32,
    /// The most findings past what an audit carries that one audit counted and did not report.
    pub(super) truncated: u32,
    /// The rules that did not run in some audit.
    pub(super) not_checked: BTreeMap<String, Unchecked>,
}

impl Audits {
    /// Whether some audit ran `rule`.
    pub(super) fn ran(&self, rule: &str) -> bool {
        let skipped = self.not_checked.get(rule).map_or(0, |rule| rule.audits);
        skipped < self.answered
    }
}

/// A rule that did not run in some audit.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(super) struct Unchecked {
    /// How many of the audits did not run it.
    pub(super) audits: u32,
    /// Why the last of them did not.
    pub(super) reason: String,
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
    verdict: &'static str,
    failures: Part,
    speed: Part,
    screen: Part,
    memory: Part,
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

/// The screen part of `defects` that `audits` found.
fn screen(audits: &Audits, defects: usize) -> Part {
    let mut notes = Vec::new();
    if audits.unanswered > 0 {
        notes.push(format!(
            "{} went unanswered",
            counted(audits.unanswered.into(), "audit", "audits")
        ));
    }
    if audits.answered == 0 {
        return Part {
            earned: 0,
            of: 0,
            says: "not judged: no screen was audited".to_owned(),
            notes,
        };
    }
    if audits.truncated > 0 {
        notes.push(format!(
            "an audit left {} unread, more than it carries",
            counted(audits.truncated.into(), "finding", "findings")
        ));
    }
    for (rule, unchecked) in &audits.not_checked {
        let reason = &unchecked.reason;
        // A reason may quote every text of the screen; `--json` holds the whole of it.
        let mut said: String = reason.chars().take(REASON_SHOWN).collect();
        if said.len() < reason.len() {
            said.push('…');
        }
        notes.push(format!(
            "{rule} was not checked in {} of {}: {said}",
            unchecked.audits,
            counted(audits.answered.into(), "audit", "audits")
        ));
    }
    Part {
        earned: left_of(SCREEN_WEIGHS, defects, A_DEFECT_COSTS),
        of: SCREEN_WEIGHS,
        says: match defects {
            0 => "no defect".to_owned(),
            1 => "1 defect".to_owned(),
            many => format!("{many} defects"),
        },
        notes,
    }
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
    let count = |is: fn(&Repeated) -> bool| explored.repeated.iter().filter(|way| is(way)).count();
    let keep = count(|way| way.keeps().is_some());
    // Those a kept report does not count, for it was made before they were, are at least the ones it holds.
    let untold = explored.ways_back.max(explored.repeated.len());
    let told = count(|way| way.growth != Growth::Unsettled);
    let untold = untold - told;
    if told == 0 {
        return unjudged(match untold {
            0 => "no way led back to where it began",
            _ => "the ways back led elsewhere, or the time (--for) was over",
        });
    }
    let ways = counted(told as u64, "way there and back", "ways there and back");
    let mut notes = Vec::new();
    if untold > 0 {
        notes.push(format!(
            "{} not told: it led elsewhere, or the time (--for) was over",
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
    /// The score of `explored`, these `frames`, and `defects` screen defects
    /// that `audits` found.
    pub(super) fn of(
        explored: &Exploration,
        frames: &Frames,
        audits: &Audits,
        defects: usize,
    ) -> Self {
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
        let screen = screen(audits, defects);
        let memory = memory(explored);
        let parts = [&failed, &speed, &screen, &memory];
        let sum = |points: fn(&Part) -> u8| -> u32 {
            parts.iter().map(|part| u32::from(points(part))).sum()
        };
        let (earned, of) = (sum(|part| part.earned), sum(|part| part.of));
        // Rounded to the nearest whole; `of` is the weight of the failures at least.
        let total = u8::try_from((earned * 200 + of) / (of * 2)).unwrap_or(100);
        let verdict = match (failures, total) {
            (1.., _) => "failing",
            (0, 90..) => "good",
            (0, 50..) => "needs work",
            (0, _) => "critical",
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
pub(super) struct Shown {
    pub(super) frames: Frames,
    pub(super) slow: Vec<SlowStep>,
    pub(super) views: Vec<ViewCost>,
    pub(super) defects: Vec<Defect>,
    pub(super) defect_kinds: Vec<DefectKind>,
    pub(super) audits: Audits,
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
    audits: Audits,
    exploration: &'a Exploration,
    slow_steps: Vec<SlowStep>,
    /// The views by the time their builds took.
    views: Vec<ViewCost>,
    /// The application's views that built because their parent did and were never skipped.
    could_skip: Vec<CouldSkip>,
    defects: Vec<Defect>,
    /// The defects as a later check is held against them.
    defect_kinds: Vec<DefectKind>,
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
        shown: Shown,
    ) -> Self {
        let Shown {
            frames,
            mut slow,
            mut views,
            mut defects,
            defect_kinds,
            audits,
        } = shown;
        slow.sort_by(|left, right| right.late_ms.total_cmp(&left.late_ms));
        views.sort_by(|left, right| right.ms.total_cmp(&left.ms));
        defects.sort_by(|left, right| {
            (right.steps, &left.rule, &left.detail).cmp(&(left.steps, &right.rule, &right.detail))
        });
        let mut could_skip: Vec<_> = views
            .iter()
            .filter_map(|view| could_skip(view, &[package, app]))
            .collect();
        could_skip.sort_by_key(|view| std::cmp::Reverse(view.builds));
        Self {
            package,
            app,
            score: Score::of(exploration, &frames, &audits, defects.len()),
            repeat,
            seconds: lasted.as_secs_f64(),
            frames,
            audits,
            exploration,
            slow_steps: slow,
            views,
            could_skip,
            defects,
            defect_kinds,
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
                audits: &self.audits,
                exploration: self.exploration,
                defect_kinds: &self.defect_kinds,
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

/// The lines of a list that are not shown.
pub(super) fn rest(f: &mut fmt::Formatter<'_>, all: usize) -> fmt::Result {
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
            if let Some(view) = &slow.costliest_view {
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

    fn defects(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.defects.is_empty() {
            return Ok(());
        }
        writeln!(f, "\nSCREEN DEFECTS")?;
        for defect in self.defects.iter().take(SHOWN) {
            let first = match defect.first_step {
                0 => "on the screen the app opens with".to_owned(),
                step => format!("first after step {step}"),
            };
            let elements = match defect.elements {
                0 | 1 => String::new(),
                many => format!(", {many} elements at once"),
            };
            writeln!(f, "  {}: {}", defect.rule, defect.detail)?;
            writeln!(
                f,
                "      {first}, in {} of {}{elements}",
                defect.steps,
                counted(self.audits.answered.into(), "audit", "audits")
            )?;
        }
        rest(f, self.defects.len())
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
        writeln!(f, "{}: {total} of 100, {verdict}", self.app)?;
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

#[cfg(test)]
pub(super) mod tests {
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
            let score = Score::of(&repeating(&growths), &frames(&[&[4.0]]), &audited(), 0);
            assert_eq!(score.total, total, "{growths:?}: {score:?}");
            assert!(score.memory.says.contains(says), "{growths:?}: {score:?}");
        }
        let explored = repeating(&[settled(), unsettled()]);
        let score = Score::of(&explored, &frames(&[&[4.0]]), &audited(), 0);
        assert_eq!(
            score.memory.notes,
            ["1 more was not told: it led elsewhere, or the time (--for) was over"]
        );
        // Seen by the search, and never told: the time was over, or they led elsewhere.
        let mut untold = failing(0);
        untold.ways_back = 3;
        let score = Score::of(&untold, &frames(&[&[4.0]]), &audited(), 0);
        assert_eq!(
            score.memory.says,
            "not judged: the ways back led elsewhere, or the time (--for) was over"
        );
        let mut unread = failing(0);
        unread.unread_heap = Some("it allocates by itself".to_owned());
        let score = Score::of(&unread, &frames(&[&[4.0]]), &audited(), 0);
        assert_eq!((score.total, score.memory.of), (100, 0), "{score:?}");
        assert_eq!(score.memory.says, "not judged: it allocates by itself");
    }

    fn audited() -> Audits {
        Audits {
            answered: 1,
            ..Audits::default()
        }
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
        let score = Score::of(&failing(0), &measured, &audited(), 0);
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
        let score = Score::of(&failing(0), &measured, &audited(), 0);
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
            let score = Score::of(&failing(failures), &frames(&[times]), &audited(), defects);
            assert_eq!(
                (score.total, score.verdict),
                (total, verdict),
                "{failures} failures, {times:?}, {defects} defects"
            );
        }
    }

    /// A part that could not be judged earns nothing and weighs nothing, and says why: a run that
    /// measured no frame, and one whose screens no audit answered, which is not a run with no defect.
    #[test]
    fn a_part_that_could_not_be_judged_is_left_out_of_the_score() {
        let score = Score::of(&failing(0), &Frames::default(), &audited(), 3);
        assert_eq!(score.total, 79, "{score:?}");
        assert_eq!(score.speed.of, 0);
        assert!(score.speed.says.contains("not judged"));

        let unanswered = Audits {
            unanswered: 4,
            ..Audits::default()
        };
        let score = Score::of(&failing(0), &frames(&[&[20.0]]), &unanswered, 0);
        assert_eq!((score.screen.earned, score.screen.of), (0, 0), "{score:?}");
        assert!(score.screen.says.contains("not judged"), "{score:?}");
        assert_eq!(score.screen.notes, ["4 audits went unanswered"]);
        // 40 of the failures and 15 of the speed, of 70.
        assert_eq!(score.total, 79, "{score:?}");

        let unmeasured = Frames {
            unmeasured: 2,
            ..Frames::default()
        };
        let score = Score::of(&failing(1), &unmeasured, &Audits::default(), 0);
        assert_eq!((score.total, score.verdict), (50, "failing"), "{score:?}");
        assert!(score.speed.notes[0].contains("2 spans of steps went unmeasured"));
    }

    /// What an audit left out stands beside the screen part.
    #[test]
    fn what_the_audits_left_out_is_said() {
        let mut audits = audited();
        audits.answered = 84;
        audits.truncated = 12;
        let skipped = |audits, reason: &str| Unchecked {
            audits,
            reason: reason.to_owned(),
        };
        audits
            .not_checked
            .insert("text_contrast".to_owned(), skipped(1, "no frame was drawn"));
        audits
            .not_checked
            .insert("unreachable".to_owned(), skipped(84, &"é".repeat(80)));
        let score = Score::of(&failing(0), &Frames::default(), &audits, 0);
        assert_eq!(
            score.screen.notes,
            [
                "an audit left 12 findings unread, more than it carries".to_owned(),
                "text_contrast was not checked in 1 of 84 audits: no frame was drawn".to_owned(),
                format!(
                    "unreachable was not checked in 84 of 84 audits: {}…",
                    "é".repeat(72)
                ),
            ]
        );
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

    /// A kind of defect is told as `audit.screen` words it, whatever the control's place, size and
    /// colour; what a finding quotes tells two controls apart.
    #[test]
    fn a_kind_of_defect_is_told_without_its_measures() {
        let target = "under the platform's 24 px minimum target";
        let content = "its content does not fit: a Row of 90 × 20 px made at src/shop.rs:14 holds 3 \
                       child(ren) standing up to";
        for (one, other) in [
            (
                format!("this button's hit region is 62.92 × 16.8 logical px, {target}"),
                format!(
                    "this button's hit region is 40 × 8 logical px, clipped from its 40 × 16.8 \
                     bounds, {target}"
                ),
            ),
            (
                "the text \"Total\" shows #888888 on #ffffff, a contrast of 3.54:1".to_owned(),
                "the text \"Total\" shows #7a7a7a on #fff0ff, a contrast of 4.2:1".to_owned(),
            ),
            (
                format!("{content} 4 px past its right edge, child 1 (from 0) the first of them"),
                format!(
                    "{content} 9.5 px past its right edge and 2 px past its bottom edge, child 0 \
                     (from 0) the first of them"
                ),
            ),
            (
                "at (-5, 3), under 24.".to_owned(),
                "at (5, 3.5), under 9.".to_owned(),
            ),
        ] {
            assert_eq!(without_measures(&one), without_measures(&other), "{one}");
        }
        for (one, other) in [
            ("the text \"Total\" shows", "the text \"Name\" shows"),
            ("this button has no name", "this link has no name"),
            ("made at src/shop.rs:14", "made at src/cart.rs:14"),
        ] {
            assert_ne!(without_measures(one), without_measures(other), "{one}");
        }
    }

    /// The report a person reads: every list with its heaviest line first, and the command that takes
    /// the steps again.
    #[test]
    fn the_report_names_each_thing_found() {
        let exploration = repeating(&[
            serde_json::json!({ "kind": "steady", "bytes_per_round": 10_000 }),
            serde_json::json!({ "kind": "settled" }),
        ]);
        let mut measured = Frames::default();
        let mut cost = span(&[40.0, 4.0]);
        cost.dropped = None;
        measured.take(&cost, Duration::from_secs(2));
        let mut built = view("shop::Row", BuildCause::ParentUpdate, 5, Some("on_press"));
        built.created_at = Some("src/shop.rs:14:9".to_owned());
        built.ms = 3.5;
        let shown = Shown {
            frames: measured,
            slow: vec![
                SlowStep {
                    step: 3,
                    action: "tap button \"Add\"".to_owned(),
                    worst_ms: 12.0,
                    late_ms: 2.0,
                    frames: 1,
                    dropped: Some(1),
                    costliest_view: None,
                },
                SlowStep {
                    step: 9,
                    action: "tap button \"Open\", then tap button \"Buy\"".to_owned(),
                    worst_ms: 40.0,
                    late_ms: 30.0,
                    frames: 2,
                    dropped: None,
                    costliest_view: Some(ViewAt {
                        view: "Row".to_owned(),
                        created_at: Some("src/shop.rs:14:9".to_owned()),
                        ms: 3.5,
                    }),
                },
            ],
            views: vec![built],
            defects: vec![Defect {
                rule: "unnamed".to_owned(),
                detail: "this button has no accessible name".to_owned(),
                first_step: 0,
                steps: 4,
                elements: 3,
            }],
            defect_kinds: Vec::new(),
            audits: Audits {
                answered: 6,
                ..Audits::default()
            },
        };
        let report = Report::new(
            "shop",
            "shop",
            "flui check --seed 7 --steps 12 --for 45s".to_owned(),
            Duration::from_secs(9),
            &exploration,
            shown,
        );
        let text = report.to_string();
        // 40, 8 of the speed (15 ms late a second is half-way from 10 to 20), 25 (one defect), 10 (one way
        // that keeps memory): 83 of 120.
        let wanted = "\
shop: 69 of 100, needs work
12 steps, 2 screens, 2 frames in 9 s

  Failures  40/40  none found
  Speed      8/30  frames ran 15.0 ms late a second (smooth under 5, disturbing from 10)
                   95 of 100 frames under 40.0 ms, the longest 40.0 ms
  Screen    25/30  1 defect
  Memory    10/20  2 ways there and back, repeated: 1 left more on the heap each time

MEMORY THAT STAYS
  about 9.8 KiB stay each time: press Escape

SLOW STEPS
  step 9, tap button \"Open\", then tap button \"Buy\": 30.0 ms late, the longest frame 40.0 ms, 2 frames
      most build time: Row (src/shop.rs:14:9), 3.50 ms
  step 3, tap button \"Add\": 2.0 ms late, the longest frame 12.0 ms, 1 of 1 frame late

MOST BUILD TIME
  Row (src/shop.rs:14:9): 3.50 ms in 5 builds, skipped 0 times

VIEWS BUILT BECAUSE THEIR PARENT DID, NEVER SKIPPED
  Row (src/shop.rs:14:9): 5 such builds
      its field `on_press` has a type with no comparison: `#[derive(ViewValue)]` on that type

SCREEN DEFECTS
  unnamed: this button has no accessible name
      on the screen the app opens with, in 4 of 6 audits, 3 elements at once

The same steps again: flui check --seed 7 --steps 12 --for 45s
";
        assert_eq!(text, wanted, "{text}");
    }
}
