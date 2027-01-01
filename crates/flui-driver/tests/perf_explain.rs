//! `perf.explain`: what the frames of a span cost, summed up from its time line (ADR-0603 §7), against an app
//! that is run and against one whose journals are scripted.

use std::sync::Arc;
use std::time::{Duration, Instant};

use flui_driver::mcp::Grant;
use flui_driver::protocol::error::{ErrorCode, ErrorObject};
use flui_driver::protocol::method::{PerfExplain, PerfStart, PerfStop, Tier};
use flui_driver::protocol::perf::{
    BudgetSource, EngineStage, FrameCost, PerfExplainParams, PerfExplanation, PerfStartParams,
    StageTimes, StepCost,
};
use flui_driver::protocol::session::WindowParams;
use flui_driver::protocol::timeline::{
    FrameFact, FrameFactKind, TimedSpan, Timeline, TimelineJournal, TimelineParams, WorkEntry,
    WorkKind, WorkSubject,
};
use flui_driver::protocol::tree::WindowId;
use flui_driver::testing::{Reply, ScriptedAgent};
use flui_driver::time_line::{Breakdown, TimeLine};
use flui_driver::{Driver, Error, Launch, Locator, Role, TapParams, method};
use flui_foundation::sync::CrossThreadMutex;
use flui_view::prelude::*;
use flui_view::{Signal, StatefulView, ViewState};
use flui_widgets::{Column, RawButton, Text};
use serde_json::{Value, json};

use crate::mcp::Client;

/// One of the ten of a [`Listing`]: a line that is slow to build.
#[derive(Clone, StatelessView)]
struct SlowRow(u32);

impl StatelessView for SlowRow {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        // Long beside what the whole list takes to lay out in a build with no optimisation.
        spin(Duration::from_millis(2));
        Text::new(format!("Row {}", self.0))
    }
}

/// One that is not.
#[derive(Clone, StatelessView)]
struct QuickRow(u32);

impl StatelessView for QuickRow {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        Text::new(format!("Quick {}", self.0))
    }
}

fn spin(time: Duration) {
    let since = Instant::now();
    while since.elapsed() < time {
        std::hint::spin_loop();
    }
}

/// Rows that a press of its button makes anew.
#[derive(Clone, StatefulView)]
struct Listing;

struct ListingState {
    turn: Signal<u32>,
}

impl StatefulView for Listing {
    type State = ListingState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        ListingState {
            turn: ctx.signal(0),
        }
    }
}

impl ViewState<Listing> for ListingState {
    fn build(&self, _view: &Listing, ctx: &dyn BuildContext) -> impl IntoView {
        let turn = self.turn;
        let first = turn.get(ctx) * 10;
        let rows: Vec<BoxedView> = (first..first + 10)
            .flat_map(|row| [SlowRow(row).boxed(), QuickRow(row).boxed()])
            .collect();
        Column::new((
            RawButton::new(Text::new("Turn"))
                .on_pressed(move |ctx| turn.update(ctx, |turn| *turn += 1)),
            Column::new(rows),
        ))
    }
}

/// `told` as a model reads it.
fn as_text(told: &PerfExplanation) -> String {
    told.lines(usize::MAX)
}

/// An app is asked why it is slow, and names the type that makes it so, with the line of the app that has it.
#[test]
fn a_list_whose_row_is_slow_to_build_names_the_row_first() {
    let mut driver = Driver::launch(Launch::headless(|| Listing)).expect("the app starts");
    let window = driver.main_window().expect("a window").id();
    let mut asked = PerfStartParams::new(window);
    asked.timeline = Some(true);
    driver
        .call::<PerfStart>(asked)
        .expect("the span begins with a time line");
    for _ in 0..5 {
        let turn = Locator::role(Role::Button).name("Turn");
        let mut window = driver.window(window);
        window
            .act::<method::ElementTap>(TapParams::new(turn))
            .expect("the list turns");
    }
    let told = driver
        .call::<PerfExplain>(PerfExplainParams::new(window))
        .expect("the span is explained");
    println!("{}", as_text(&told));

    assert!(told.frames >= 5, "{told:?}");
    let first = &told.heaviest[0];
    assert_eq!(first.kind, WorkKind::Build);
    assert!(first.name.ends_with("::SlowRow"), "{}", first.name);
    let text = told
        .heaviest
        .iter()
        .find(|cost| cost.name.ends_with("::Text"));
    let place = text
        .and_then(|cost| cost.created_at.as_deref())
        .expect("a debug build has places");
    assert!(place.contains("perf_explain.rs:"), "{place}");
    assert!(
        first.times >= 50,
        "ten rows in each of five turns: {first:?}"
    );
    assert!(first.own_ms >= 100.0, "each takes 2 ms: {first:?}");
    // Not of the slowest of all: a thread that was not run for a moment makes any work long.
    let is_first = |frame: &FrameCost| frame.work[0].name == first.name;
    assert!(told.slowest.iter().any(is_first), "{:?}", told.slowest);
    assert!(
        told.parts.build_ms > told.parts.layout_ms,
        "{:?}",
        told.parts
    );
    assert!(
        told.cautions
            .iter()
            .any(|caution| caution.contains("debug build")),
        "{:?}",
        told.cautions
    );
}

/// What a scripted app holds, and what it was asked.
#[derive(Default)]
struct ScriptedPerf {
    /// Whether a span with a time line runs.
    has_span: bool,
    work: Vec<WorkEntry>,
    frames: Vec<FrameFact>,
    subjects: Vec<WorkSubject>,
    dropped: u64,
    /// Facts about frames the app let go of before a read.
    lost_facts: u64,
    /// How many reads of the work yet find one more run, which presented nothing.
    to_come: usize,
    period_us: Option<u64>,
    /// The entry each read asked to come after.
    reads: Vec<(TimelineJournal, Option<u64>)>,
}

impl ScriptedPerf {
    /// One more run of the owners, which began `at_us`, was presented as a frame where it is `presented`, and
    /// whose engine took 1.5 ms to raster and 0.5 ms on the GPU.
    fn segment(&mut self, at_us: u64, work: &[(WorkKind, u64, f64)], presented: bool) {
        let number = self.work.len() as u64 + 1;
        let mut entry = WorkEntry::new(number, number, true);
        let mut began = at_us;
        for &(kind, subject, spent) in work {
            entry.push(began, spent, kind, 1, subject);
            began += spent as u64;
        }
        entry.push(at_us, (began - at_us) as f64 + 100.0, WorkKind::Phase, 0, 1);
        self.work.push(entry);
        if !presented {
            return;
        }
        let mut submitted = self.fact(FrameFactKind::Submitted, number);
        submitted.segment = Some(number);
        self.frames.push(submitted);
        let mut settled = self.fact(FrameFactKind::Settled, number);
        settled.frame = Some(number + 100);
        self.frames.push(settled);
        let mut steps = self.fact(FrameFactKind::Steps, number);
        steps.spans = vec![TimedSpan::new("encode", began + 200, 1500)];
        self.frames.push(steps);
        let mut passes = self.fact(FrameFactKind::Passes, number);
        passes.spans = vec![TimedSpan::new("main", began + 1700, 500)];
        self.frames.push(passes);
    }

    fn fact(&self, kind: FrameFactKind, epoch: u64) -> FrameFact {
        let last = self.frames.last().map_or(0, |fact| fact.seq);
        FrameFact::new(last + 1, kind, epoch)
    }

    fn name(&mut self, name: impl Into<String>, place: Option<&str>) {
        let seq = self.subjects.len() as u64 + 1;
        let place = place.map(str::to_owned);
        self.subjects.push(WorkSubject::new(seq, name, place));
    }

    /// The answer to a read, as the app's own time line gives it.
    fn read(&mut self, asked: &TimelineParams) -> Timeline {
        self.reads.push((asked.journal, asked.since));
        let since = asked.since.unwrap_or(0) as usize;
        let most = asked.max_entries.map_or(64, |most| most as usize);
        let mut told = Timeline::new(500);
        told.period_us = self.period_us;
        match asked.journal {
            TimelineJournal::Work => {
                if self.to_come > 0 {
                    self.to_come -= 1;
                    self.segment(1000 * since as u64, &[(WorkKind::Build, 2, 100.0)], false);
                }
                told.work = self.work.iter().skip(since).take(most).cloned().collect();
                told.dropped = std::mem::take(&mut self.dropped);
                told.has_more = self.to_come > 0 || since + told.work.len() < self.work.len();
            }
            TimelineJournal::Frames => {
                let after = self.frames.iter().filter(|fact| fact.seq > since as u64);
                told.frames = after.take(most).cloned().collect();
                told.dropped = std::mem::take(&mut self.lost_facts);
                told.has_more = since + told.frames.len() < self.frames.len();
            }
            _ => {
                told.subjects = self
                    .subjects
                    .iter()
                    .skip(since)
                    .take(most)
                    .cloned()
                    .collect();
                told.has_more = since + told.subjects.len() < self.subjects.len();
            }
        }
        told
    }
}

/// An app whose journals are a [`ScriptedPerf`], and the driver of it.
struct Scripted {
    told: Arc<CrossThreadMutex<ScriptedPerf>>,
    driver: Driver,
    _agent: ScriptedAgent,
}

fn script(told: &Arc<CrossThreadMutex<ScriptedPerf>>) -> ScriptedAgent {
    let told = Arc::clone(told);
    let methods = ["window.list", "perf.start", "perf.read", "perf.stop"];
    let script = move |method: &str, params: &Value| {
        let mut told = told.lock();
        answer(&mut told, method, params)
    };
    ScriptedAgent::start(&methods, Box::new(script)).expect("it binds its endpoint")
}

fn answer(told: &mut ScriptedPerf, method: &str, params: &Value) -> Reply {
    match method {
        "window.list" => Reply::Result(json!({ "windows": ["w1"] })),
        "perf.start" if told.has_span => refuse("the client has a span on the window"),
        "perf.start" => {
            told.has_span = params["timeline"] == true;
            Reply::Result(json!({}))
        }
        "perf.read" if !told.has_span => refuse("the client has no span with a time line"),
        "perf.read" => {
            let asked = serde_json::from_value(params.clone()).expect("a read's parameters");
            Reply::Result(serde_json::to_value(told.read(&asked)).expect("an answer"))
        }
        "perf.stop" => {
            let reads = std::mem::take(&mut told.reads);
            *told = ScriptedPerf {
                reads,
                ..ScriptedPerf::default()
            };
            Reply::Error(ErrorObject::new(
                ErrorCode::NotSupported,
                "the script measures no pace",
            ))
        }
        other => panic!("the script answers no `{other}`"),
    }
}

fn refuse(why: &str) -> Reply {
    Reply::Error(ErrorObject::new(ErrorCode::InvalidArgument, why))
}

impl Scripted {
    /// An app in a span with a time line that tells `told`.
    fn telling(told: ScriptedPerf) -> Self {
        let told = Arc::new(CrossThreadMutex::new(ScriptedPerf {
            has_span: true,
            ..told
        }));
        let agent = script(&told);
        let driver = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(20))
            .expect("the driver attaches");
        Self {
            told,
            driver,
            _agent: agent,
        }
    }

    fn explain(&mut self, asked: PerfExplainParams) -> Result<PerfExplanation, Error> {
        self.driver.call::<PerfExplain>(asked)
    }

    fn explained(&mut self, asked: PerfExplainParams) -> PerfExplanation {
        self.explain(asked).expect("the span is explained")
    }

    /// What each read of the work since the last call asked to come after.
    fn reads_of_work(&self) -> Vec<Option<u64>> {
        let reads = std::mem::take(&mut self.told.lock().reads);
        let of_work = |(journal, since)| (journal == TimelineJournal::Work).then_some(since);
        reads.into_iter().filter_map(of_work).collect()
    }
}

fn window() -> WindowId {
    WindowId::nth(1).expect("a window")
}

fn asked() -> PerfExplainParams {
    PerfExplainParams::new(window())
}

/// Three frames, and a run between them that presented nothing: a list of rows, the second frame the slowest.
fn three_frames() -> ScriptedPerf {
    let mut told = ScriptedPerf::default();
    told.name("frame", None);
    told.name("app::list::Row", Some("src/list.rs:41:9"));
    told.name("app::Home", Some("src/lib.rs:12:5"));
    told.name("RenderText", None);
    told.name("semantics", None);
    told.name("scene", None);
    let (build, layout, paint) = (WorkKind::Build, WorkKind::Layout, WorkKind::Paint);
    let work = |row, text| {
        [
            (build, 2, row),
            (build, 3, 200.0),
            (layout, 4, text),
            (paint, 4, 60.0),
            (WorkKind::Semantics, 5, 30.0),
            (WorkKind::Scene, 6, 20.0),
        ]
    };
    told.segment(1000, &work(3000.0, 700.0), true);
    told.segment(17_000, &work(14_000.0, 900.0), true);
    told.segment(34_000, &work(400.0, 0.0), false);
    told.segment(51_000, &work(2000.0, 5000.0), true);
    told
}

/// Every number is the sum of what the breakdowns of the segments hold.
#[test]
fn the_sums_are_those_of_the_breakdowns() {
    let mut told = three_frames();
    let mut line = TimeLine::of(window());
    for journal in [
        TimelineJournal::Work,
        TimelineJournal::Frames,
        TimelineJournal::Subjects,
    ] {
        line.take(journal, told.read(&TimelineParams::new(window(), journal)));
    }
    let (presented, idle): (Vec<_>, Vec<_>) =
        line.segments().partition(|segment| segment.epoch.is_some());
    let presented: Vec<Breakdown> = presented
        .iter()
        .map(|segment| segment.breakdown())
        .collect();
    let sum = |of: fn(&Breakdown) -> f64| presented.iter().map(of).sum::<f64>() / 1000.0;

    let said = Scripted::telling(three_frames()).explained(asked());
    let parts = said.parts;
    let pairs = [
        (parts.build_ms, sum(|told| told.build_us)),
        (parts.layout_ms, sum(|told| told.layout_us)),
        (parts.paint_ms, sum(|told| told.paint_us)),
        (parts.semantics_ms, sum(|told| told.semantics_us)),
        (parts.scene_ms, sum(|told| told.scene_us)),
        (parts.rest_ms, sum(|told| told.rest_us)),
        (parts.raster_ms, sum(|told| told.raster_us)),
        (parts.gpu_ms, sum(|told| told.gpu_us)),
    ];
    assert_eq!(
        pairs.map(|(said, _)| said),
        [19.6, 6.6, 0.18, 0.09, 0.06, 0.3, 4.5, 1.5]
    );
    for (said, summed) in pairs {
        assert!((said - summed).abs() < 0.006, "{said} is {summed}");
    }
    for cost in &said.heaviest {
        let shares = presented.iter().flat_map(|told| &told.shares);
        let of_it = shares.filter(|share| {
            let subject = line.subject(share.subject).expect("a subject");
            share.kind == cost.kind && subject.name == cost.name
        });
        let (own, held) = of_it.fold((0.0, 0.0), |(own, held), share| {
            (own + share.own_us, held + share.spent_us)
        });
        assert!(
            (cost.own_ms - own / 1000.0).abs() < 0.006,
            "{cost:?} is {own}"
        );
        assert!(
            (cost.with_held_ms - held / 1000.0).abs() < 0.006,
            "{cost:?} is {held}"
        );
    }
    assert_eq!((said.presented_nothing, idle.len()), (1, 1));
    assert!((said.presented_nothing_ms - 0.81).abs() < 0.006, "{said:?}");
}

/// The heaviest over all the frames, each with the frame it cost most in, and the slowest frames.
#[test]
fn the_heaviest_work_and_the_slowest_frames_come_first() {
    let said = Scripted::telling(three_frames()).explained(asked());
    assert_eq!((said.frames, said.numbers), (3, Some((101, 104))));
    let costs = said.heaviest.iter().map(|cost| {
        (
            cost.kind,
            cost.name.as_str(),
            cost.times,
            cost.own_ms,
            cost.longest_frame,
        )
    });
    assert_eq!(
        costs.collect::<Vec<_>>(),
        [
            (WorkKind::Build, "app::list::Row", 3, 19.0, Some(102)),
            (WorkKind::Layout, "RenderText", 3, 6.6, Some(104)),
            (WorkKind::Build, "app::Home", 3, 0.6, Some(101)),
            (WorkKind::Paint, "RenderText", 3, 0.18, Some(101)),
            (WorkKind::Semantics, "semantics", 3, 0.09, Some(101)),
            (WorkKind::Scene, "scene", 3, 0.06, Some(101)),
        ]
    );
    assert_eq!(
        said.heaviest[0].created_at.as_deref(),
        Some("src/list.rs:41:9")
    );
    assert_eq!(said.heaviest[0].longest_ms, 14.0);
    let slowest: Vec<_> = said.slowest.iter().map(|frame| frame.frame).collect();
    assert_eq!(slowest, [Some(102), Some(104), Some(101)]);
    let of_the_slowest = &said.slowest[0];
    assert_eq!(
        (of_the_slowest.work.len(), of_the_slowest.more_work),
        (3, 3)
    );

    let one = Scripted::telling(three_frames()).explained(asked().frame(104));
    assert_eq!((one.frames, one.slowest.len()), (1, 1));
    assert_eq!(
        (one.slowest[0].work.len(), one.slowest[0].more_work),
        (6, 0)
    );
    assert_eq!(one.slowest[0].work[0].name, "RenderText");
    assert_eq!(one.presented_nothing, 0, "it is of that frame alone");

    let after = Scripted::telling(three_frames()).explained(asked().since_frame(102));
    assert_eq!((after.frames, after.presented_nothing), (1, 1), "{after:?}");
    assert_eq!(after.numbers, Some((104, 104)));

    let missing = Scripted::telling(three_frames()).explain(asked().frame(103));
    let missing = missing.expect_err("the run that presented nothing has no number");
    assert_eq!(missing.code(), Some(ErrorCode::NotFound));
    assert!(missing.to_string().contains("101 to 104"), "{missing}");
}

/// A frame that is slow in the engine is told by the steps of the engine that made it so, and one that is not
/// by its work alone.
#[test]
fn the_steps_of_the_engine_are_named_where_it_took_the_longest() {
    let step = StepCost::new;
    let (raster, gpu) = (EngineStage::Raster, EngineStage::Gpu);
    let quick = Scripted::telling(three_frames()).explained(asked());
    let of_all = [step(raster, "encode", 3, 4.5), step(gpu, "main", 3, 1.5)];
    assert_eq!(quick.steps, of_all);
    assert!(quick.slowest.iter().all(|frame| frame.steps.is_empty()));

    let mut told = three_frames();
    let mut takes = |epoch, kind, spans: &[(&str, u64)]| {
        let mut facts = told.frames.iter_mut();
        let fact = facts.find(|fact| fact.epoch == epoch && fact.kind == kind);
        fact.expect("a frame of it").spans = spans
            .iter()
            .map(|&(name, spent)| TimedSpan::new(name, 5000, spent))
            .collect();
    };
    let slow = [
        ("encode", 9000),
        ("upload", 30_000),
        ("encode", 5000),
        ("wait", 50),
        ("present", 100),
    ];
    takes(1, FrameFactKind::Steps, &slow);
    takes(4, FrameFactKind::Passes, &[("\u{1b}[31mblur", 20_000)]);
    let said = Scripted::telling(told).explained(asked());
    assert_eq!(
        (said.slowest[0].frame, said.slowest[1].frame),
        (Some(101), Some(104))
    );
    let of_the_slowest = [
        step(raster, "upload", 1, 30.0),
        step(raster, "encode", 2, 14.0),
        step(raster, "present", 1, 0.1),
    ];
    assert_eq!(said.slowest[0].steps, of_the_slowest);
    assert_eq!(
        said.slowest[1].steps,
        [step(gpu, "\u{fffd}[31mblur", 1, 20.0)]
    );
    let of_all: Vec<_> = said.steps.iter().map(|cost| cost.ms).collect();
    assert_eq!(of_all, [30.0, 20.0, 17.0, 1.0, 0.1]);
    let text = as_text(&said);
    assert!(
        text.contains("\n  raster encode: 17 ms in 4 times\n"),
        "{text}"
    );
    assert!(text.contains("\n    raster upload: 30 ms\n"), "{text}");
}

/// What a frame may take is what was asked, else the display's, else 60 a second and said to be that.
#[test]
fn the_budget_is_the_one_asked_for_or_the_displays() {
    let past = |stage: Option<StageTimes>| stage.expect("a stage").past_budget;
    let told = |period_us| ScriptedPerf {
        period_us,
        ..three_frames()
    };

    let assumed = Scripted::telling(told(None)).explained(asked());
    assert_eq!(
        (assumed.budget_ms, assumed.budget_from),
        (16.67, BudgetSource::Assumed)
    );
    assert_eq!(past(assumed.work), 0);
    let shown = Scripted::telling(told(Some(8333))).explained(asked());
    assert_eq!(
        (shown.budget_ms, shown.budget_from),
        (8.33, BudgetSource::Display)
    );
    assert_eq!(past(shown.work), 1);
    let said = Scripted::telling(told(Some(8333))).explained(asked().budget_ms(1.0));
    assert_eq!(
        (said.budget_ms, said.budget_from),
        (1.0, BudgetSource::Asked)
    );
    assert_eq!(
        (past(said.work), past(said.raster), past(said.gpu)),
        (3, 3, 0)
    );
    let work = said.work.expect("the work's times").ms;
    assert_eq!((work.p50, work.p95, work.max), (7.41, 15.31, 15.31));

    for wrong in [0.0, -1.0, 1e306] {
        let refused = Scripted::telling(told(None)).explain(asked().budget_ms(wrong));
        let refused = refused.expect_err("it is no time");
        assert_eq!(
            refused.code(),
            Some(ErrorCode::InvalidArgument),
            "{refused}"
        );
    }
}

/// Reading does not consume: a second call answers for all since the start, and reads on from where the first
/// stopped.
#[test]
fn a_second_call_answers_for_all_and_reads_what_is_new() {
    let mut app = Scripted::telling(three_frames());
    let first = app.explained(asked());
    assert_eq!(
        app.reads_of_work(),
        [None],
        "the app said that this was all"
    );
    assert_eq!(app.explained(asked()), first);
    assert_eq!(app.reads_of_work(), [Some(4)]);
    app.told
        .lock()
        .segment(68_000, &[(WorkKind::Build, 2, 100.0)], true);
    assert_eq!(app.explained(asked()).frames, 4);
    assert_eq!(app.reads_of_work(), [Some(4)]);
}

/// A span that ended takes its time line with it: the next one is told of alone, and before it there is none.
#[test]
fn a_new_span_begins_a_new_time_line() {
    let mut app = Scripted::telling(three_frames());
    assert_eq!(app.explained(asked()).frames, 3);
    let mut again = PerfStartParams::new(window());
    again.timeline = Some(true);
    app.reads_of_work();
    let refused = app.driver.call::<PerfStart>(again);
    refused.expect_err("the span runs");
    assert_eq!(app.explained(asked()).frames, 3);
    assert_eq!(
        app.reads_of_work(),
        [Some(4)],
        "a refused start ends no span"
    );

    let _ = app.driver.call::<PerfStop>(WindowParams::new(window()));
    let none = app.explain(asked()).expect_err("no span runs");
    assert_eq!(none.code(), Some(ErrorCode::InvalidArgument));
    let said = none.to_string();
    assert!(
        said.contains("`perf.start`") && said.contains("`timeline: true`"),
        "{said}"
    );

    app.driver.call::<PerfStart>(again).expect("a span begins");
    app.told
        .lock()
        .segment(100_000, &[(WorkKind::Build, 2, 100.0)], true);
    assert_eq!(app.explained(asked()).frames, 1);
}

/// What makes the numbers untrustworthy is said, each where it is so.
#[test]
fn what_the_numbers_are_not_good_for_is_said() {
    let cautions = |told| Scripted::telling(told).explained(asked()).cautions;
    let says = |cautions: &[String], what: &str| {
        assert!(
            cautions.iter().any(|caution| caution.contains(what)),
            "{what}: {cautions:?}"
        );
    };
    let quiet = cautions(three_frames());
    assert_eq!(quiet.len(), 1, "{quiet:?}");
    says(&quiet, "3 frames are few");

    says(
        &cautions(ScriptedPerf {
            dropped: 7,
            ..three_frames()
        }),
        "7 entries before they were read",
    );
    let mut lost = three_frames();
    lost.work[1].lost = 12;
    says(&cautions(lost), "The work of 1 frame is told in part");
    let mut under_way = three_frames();
    under_way.work[3].last = false;
    says(&cautions(under_way), "1 run of work not read to the end");
    let mut forgotten = three_frames();
    forgotten.work.drain(..2);
    says(&cautions(forgotten), "2 runs of work missing");
    let mut without_gpu = three_frames();
    without_gpu
        .frames
        .retain(|fact| fact.kind != FrameFactKind::Passes);
    for (at, fact) in without_gpu.frames.iter_mut().enumerate() {
        fact.seq = at as u64 + 1;
    }
    says(&cautions(without_gpu), "No GPU time was told");
    let mut without_engine = three_frames();
    without_engine
        .frames
        .retain(|fact| matches!(fact.kind, FrameFactKind::Submitted | FrameFactKind::Settled));
    for (at, fact) in without_engine.frames.iter_mut().enumerate() {
        fact.seq = at as u64 + 1;
    }
    says(&cautions(without_engine), "No raster or GPU time was told");
    let mut late = three_frames();
    late.frames.truncate(late.frames.len() - 2);
    says(&cautions(late), "No raster or no GPU time for 1 frame:");
}

/// A run whose submit the app let go of is not said to have presented nothing: it is in no number, and that
/// is said. One between two submits that were read did present nothing.
#[test]
fn a_run_whose_facts_are_lost_is_not_counted_as_idle() {
    let mut told = three_frames();
    told.frames.drain(..8);
    told.lost_facts = 8;
    let mut app = Scripted::telling(told);
    let said = app.explained(asked());
    assert_eq!((said.frames, said.presented_nothing), (1, 0), "{said:?}");
    let caution = "Whether 3 runs of work presented a frame is unknown";
    assert!(
        said.cautions.iter().any(|said| said.starts_with(caution)),
        "{:?}",
        said.cautions
    );

    // What came after the loss was all read.
    let mut told = app.told.lock();
    told.segment(68_000, &[(WorkKind::Build, 2, 100.0)], false);
    told.segment(85_000, &[(WorkKind::Build, 2, 100.0)], false);
    drop(told);
    let said = app.explained(asked().since_frame(104));
    assert_eq!((said.frames, said.presented_nothing), (0, 2), "{said:?}");

    let mut told = app.told.lock();
    told.lost_facts = 3;
    told.segment(102_000, &[(WorkKind::Build, 2, 100.0)], true);
    drop(told);
    let said = app.explained(asked().since_frame(104));
    assert_eq!((said.frames, said.presented_nothing), (1, 0), "{said:?}");

    // Nothing after the loss says which run it was of.
    let mut told = app.told.lock();
    told.lost_facts = 2;
    told.segment(119_000, &[(WorkKind::Build, 2, 100.0)], false);
    drop(told);
    let said = app.explained(asked().since_frame(107));
    assert_eq!((said.frames, said.presented_nothing), (0, 0), "{said:?}");
}

/// An app that records faster than it is read is told of as far as it was, and that there is more.
#[test]
fn what_is_left_unread_is_said() {
    let mut told = three_frames();
    told.to_come = usize::MAX;
    let mut app = Scripted::telling(told);
    let said = app.explained(asked());
    let more = "More was recorded than was read";
    let says_so =
        |said: &PerfExplanation| said.cautions.iter().any(|caution| caution.contains(more));
    assert!(says_so(&said), "{:?}", said.cautions);
    assert_eq!(said.frames, 3);
    assert_eq!(
        said.presented_nothing, 1,
        "what became of a run whose facts may be to come is not known"
    );
    let read = app.reads_of_work().len();

    app.told.lock().to_come = 0;
    let said = app.explained(asked());
    assert!(!says_so(&said), "{:?}", said.cautions);
    assert!(
        said.presented_nothing as usize >= read,
        "{read} reads: {said:?}"
    );
}

/// One call reads on where one read of the journals did not come to their end.
#[test]
fn a_long_time_line_is_read_in_one_call() {
    let mut told = three_frames();
    told.to_come = 100;
    let said = Scripted::telling(told).explained(asked());
    assert_eq!((said.frames, said.presented_nothing), (3, 101), "{said:?}");
}

/// The time line of a span goes with it also where nobody asked about the span between.
#[test]
fn a_span_begun_right_after_another_is_told_of_alone() {
    let mut app = Scripted::telling(three_frames());
    assert_eq!(app.explained(asked()).frames, 3);
    let _ = app.driver.call::<PerfStop>(WindowParams::new(window()));
    let mut again = PerfStartParams::new(window());
    again.timeline = Some(true);
    app.driver.call::<PerfStart>(again).expect("a span begins");
    app.told
        .lock()
        .segment(100_000, &[(WorkKind::Build, 2, 100.0)], true);
    let said = app.explained(asked());
    assert_eq!((said.frames, said.numbers), (1, Some((101, 101))));
}

/// Numbers no clock gives are summed to the largest there is.
#[test]
fn numbers_past_every_clock_are_explained() {
    let mut told = three_frames();
    told.dropped = u64::MAX;
    told.lost_facts = u64::MAX;
    for fact in &mut told.frames {
        if fact.kind == FrameFactKind::Steps {
            fact.spans = vec![TimedSpan::new("encode", u64::MAX, u64::MAX); 2];
        }
    }
    let said = Scripted::telling(told).explained(asked());
    assert_eq!(said.steps[0].times, 6);
    assert!(said.steps[0].ms >= 1e16, "{said:?}");
}

/// Passes that were not timed make the time of the GPU too low, which is said of the frames it is of.
#[test]
fn a_frame_whose_passes_were_not_all_timed_is_counted() {
    let mut told = three_frames();
    let passes = |fact: &&mut FrameFact| fact.kind == FrameFactKind::Passes;
    for (fact, is_complete) in told.frames.iter_mut().filter(passes).zip([false, true]) {
        fact.complete = Some(is_complete);
    }
    let said = Scripted::telling(told).explained(asked());
    let caution = "The GPU time of 1 frame is too low";
    assert!(
        said.cautions.iter().any(|said| said.starts_with(caution)),
        "{:?}",
        said.cautions
    );
}

/// A name is cut only once its modules went, which come first and can be longer than the room there is.
#[test]
fn a_type_deep_in_modules_keeps_its_own_name() {
    let mut told = three_frames();
    let modules = "a_module_of_the_application::".repeat(20);
    told.subjects[1].name = format!("{modules}Row<{modules}Item>");
    let said = Scripted::telling(told).explained(asked());
    assert_eq!(said.heaviest[0].name, "Row<Item>");
}

/// Ten seconds of a screen that is busy in each of its frames, under names as long as an app can make them.
#[test]
fn ten_busy_seconds_are_explained_in_few_bytes() {
    let mut told = ScriptedPerf::default();
    told.name("frame", None);
    for subject in 2..=60 {
        let module = format!("a_module_of_the_application_{subject}::").repeat(12);
        let place = format!("{}src/screen.rs:{subject}:9", "a/deep/folder/".repeat(20));
        told.name(format!("\u{1b}[31mRow<{module}{subject}>"), Some(&place));
    }
    for frame in 0..600_u64 {
        let work: Vec<_> = (0..400_u64)
            .map(|at| {
                let kind = [WorkKind::Build, WorkKind::Layout, WorkKind::Paint][(at % 3) as usize];
                (kind, 2 + (at + frame) % 59, 10.0 + (at % 7) as f64)
            })
            .collect();
        told.segment(frame * 16_667, &work, true);
    }
    let mut app = Scripted::telling(told);
    let said = app.explained(asked());
    assert_eq!(said.frames, 600);
    assert_eq!((said.heaviest.len(), said.slowest.len()), (10, 5));

    let text = as_text(&said);
    assert!(text.len() < 6000, "{} bytes:\n{text}", text.len());
    assert!(
        text.contains("Read with care:") || said.cautions.is_empty(),
        "{text}"
    );
    assert!(
        !text.contains('\u{1b}'),
        "no name acts on a terminal: {text}"
    );
}

/// A model finds the way there in what the server lists, and reads lines.
#[test]
fn a_model_reads_the_explanation_as_lines() {
    let told = Arc::new(CrossThreadMutex::new(three_frames()));
    let grant = Grant {
        tiers: vec![Tier::Perf],
        ..Grant::default()
    };
    let mut client = Client::start(grant, vec![script(&told)]);
    let tools = client.tools();
    let described = |name: &str| {
        let tool = tools.iter().find(|tool| tool["name"] == name);
        let tool = tool.unwrap_or_else(|| panic!("`{name}` is listed"));
        tool["description"]
            .as_str()
            .expect("a description")
            .to_owned()
    };
    let start = described("perf_start");
    assert!(
        start.contains("timeline: true") && start.contains("perf.explain"),
        "{start}"
    );
    described("perf_explain");

    let refused = client.refused("perf_explain", json!({}));
    assert_eq!(refused["code"], "invalid_argument");
    let said = refused["message"].as_str().expect("a message");
    assert!(
        said.contains("`perf.start`") && said.contains("`timeline: true`"),
        "{said}"
    );
    client.call("perf_start", json!({ "timeline": true }));
    let answer = client.call("perf_explain", json!({}));
    let text = answer["content"][0]["text"].as_str().expect("lines");
    println!("{text}");
    assert!(
        text.contains("build Row at src/list.rs:41:9: 19 ms in 3 times"),
        "{text}"
    );
}
