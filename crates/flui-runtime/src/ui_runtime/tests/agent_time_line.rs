//! The frame path's facts on a window's time line (ADR-0603 §3): what a sink timed of a frame,
//! and a segment whose frame was not shown.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::{
    FrameTiming, GpuPassTime, GpuPassTimes, ManualClock, RasterStep, RasterSteps, StepSpan,
};
use flui_protocol::method;
use flui_protocol::perf::PerfStartParams;
use flui_protocol::session::WindowParams;
use flui_protocol::timeline::{
    FrameFact, FrameFactKind, Timeline, TimelineJournal, TimelineParams,
};
use flui_protocol::wire::ActionName;

use super::agent_semantics::{act_params, answer, counter, find, frame, read};
use super::pump_transaction::manual_clock_ui_runtime;
use super::*;

fn shown() -> (UiRuntime, LeasedWindow) {
    let clock = ManualClock::new();
    let ui_runtime = manual_clock_ui_runtime(&clock);
    let _presses = counter(&ui_runtime, None);
    let window = ui_runtime
        .leased_window(ui_runtime.presentation_id())
        .expect("the ui_runtime hosts its primary presentation");
    frame(&ui_runtime, &mut ScriptedSink::always_presents());
    (ui_runtime, window)
}

/// Taps the counter's button, so the next frame publishes a new tree.
fn tap(ui_runtime: &UiRuntime, window: &LeasedWindow) {
    let button = find(&read(ui_runtime, window), "Increment").id;
    let tap = window
        .call::<method::ElementPerformAction>(act_params(window, button, ActionName::Invoke))
        .expect("the inbox has room");
    let _report = ui_runtime.drain_commands();
    drop(tap);
}

fn start(ui_runtime: &UiRuntime, window: &LeasedWindow) {
    let mut params = PerfStartParams::new(window.id());
    params.timeline = Some(true);
    let reply = window
        .call::<method::PerfStart>(params)
        .expect("the inbox has room");
    answer(ui_runtime, reply).expect("the span begins");
}

fn stop(ui_runtime: &UiRuntime, window: &LeasedWindow) {
    let reply = window
        .call::<method::PerfStop>(WindowParams::new(window.id()))
        .expect("the inbox has room");
    answer(ui_runtime, reply).expect("the span ends");
}

fn journal(ui_runtime: &UiRuntime, window: &LeasedWindow, journal: TimelineJournal) -> Timeline {
    let reply = window
        .call::<method::PerfRead>(TimelineParams::new(window.id(), journal).max_entries(256))
        .expect("the inbox has room");
    answer(ui_runtime, reply).expect("the span asked for the time line")
}

fn facts(ui_runtime: &UiRuntime, window: &LeasedWindow) -> Vec<FrameFact> {
    journal(ui_runtime, window, TimelineJournal::Frames).frames
}

/// A sink that answers each frame with `verdict` and, when asked, times it: the steps of a
/// frame are ready with its verdict, its GPU passes once the next frame was handed over. Beside
/// it, how often it was asked.
fn timing_sink(verdict: SubmitVerdict) -> (ScriptedSink, Rc<Cell<usize>>) {
    let submitted_at = Rc::new(RefCell::new(Vec::new()));
    let handed = Rc::clone(&submitted_at);
    let asked = Rc::new(Cell::new(0));
    let asks = Rc::clone(&asked);
    let (mut stepped, mut passed) = (0, 0);
    let sink = ScriptedSink::new(move |_, _| {
        handed.borrow_mut().push(flui_scheduler::Instant::now());
        verdict
    })
    .with_frame_timings(move |submitted, into| {
        asks.set(asks.get() + 1);
        let submitted_at = submitted_at.borrow();
        for place in stepped..submitted.len() {
            let began = submitted_at[place];
            into.push(FrameTiming::Steps(RasterSteps::new(
                submitted[place],
                vec![
                    StepSpan::new(RasterStep::Record, began, Duration::from_micros(500)),
                    StepSpan::new(
                        RasterStep::Present,
                        began + Duration::from_micros(700),
                        Duration::from_micros(300),
                    ),
                ],
            )));
        }
        stepped = submitted.len();
        let finished = submitted.len().saturating_sub(1);
        for place in passed..finished {
            into.push(FrameTiming::Passes(GpuPassTimes::new(
                submitted[place],
                submitted_at[place],
                vec![GpuPassTime::new(
                    "scene",
                    Duration::from_micros(10),
                    Duration::from_micros(260),
                )],
                true,
            )));
        }
        passed = finished;
    });
    (sink, asked)
}

fn timed_frame(ui_runtime: &UiRuntime, window: &LeasedWindow, sink: &mut ScriptedSink) {
    tap(ui_runtime, window);
    let now = flui_scheduler::Instant::now();
    let _presented = ui_runtime
        .enter(|ui_runtime| ui_runtime.drive_frame(now, || {}, || ui_runtime.render_frame(sink)));
}

/// A sink is told to time its frames only while a span holds a time line, and is asked for what
/// it timed only then. Each set it hands over is one fact under its frame's epoch: the steps
/// with the frame, the passes with a later one, placed on the time line's axis.
#[test]
fn a_frames_raster_steps_and_gpu_passes_are_facts_of_its_epoch() {
    let (ui_runtime, window) = shown();
    let (mut sink, asked) = timing_sink(SubmitVerdict::Presented);
    timed_frame(&ui_runtime, &window, &mut sink);
    assert_eq!(sink.keeps_timings, [false], "no span asked for a time line");
    assert_eq!(asked.get(), 0, "and nothing is taken for nobody");

    start(&ui_runtime, &window);
    timed_frame(&ui_runtime, &window, &mut sink);
    timed_frame(&ui_runtime, &window, &mut sink);
    assert_eq!(sink.keeps_timings, [false, true, true]);
    assert_eq!(asked.get(), 2);

    let facts = facts(&ui_runtime, &window);
    let of = |kind: FrameFactKind| -> Vec<&FrameFact> {
        facts.iter().filter(|fact| fact.kind == kind).collect()
    };
    // The sink also hands over what it kept of the frame from before the span, since nobody
    // took it: that frame is none of this time line's.
    let steps = of(FrameFactKind::Steps);
    assert_eq!(
        steps.iter().map(|fact| fact.epoch).collect::<Vec<_>>(),
        sink.epochs[1..]
            .iter()
            .map(|epoch| epoch.get())
            .collect::<Vec<_>>(),
    );
    let last = steps.last().expect("the last frame's steps");
    let names: Vec<&str> = last.spans.iter().map(|span| span.name.as_str()).collect();
    assert_eq!(names, ["record", "present"]);
    assert_eq!((last.spans[0].spent_us, last.spans[1].spent_us), (500, 300));
    assert_eq!(
        last.spans[1].began_us,
        last.spans[0].began_us + 700,
        "each step keeps its own beginning"
    );
    assert_eq!(
        last.complete, None,
        "only passes say whether they are all there"
    );

    let passes = of(FrameFactKind::Passes);
    assert_eq!(
        passes.iter().map(|fact| fact.epoch).collect::<Vec<_>>(),
        sink.epochs[1..2]
            .iter()
            .map(|epoch| epoch.get())
            .collect::<Vec<_>>(),
        "the passes of the newest frame come with the next one"
    );
    let pass = &passes[0];
    assert_eq!(pass.complete, Some(true));
    assert_eq!(pass.spans[0].name, "scene");
    assert_eq!(pass.spans[0].spent_us, 250);
    let handed = steps[0].spans[0].began_us;
    assert_eq!(
        pass.spans[0].began_us,
        handed + 10,
        "a pass is placed from the hand-over of its frame"
    );
    // The frame's own facts stand among them, in the order they were learned.
    let epoch = sink.epochs[2].get();
    let learned: Vec<FrameFactKind> = facts
        .iter()
        .filter(|fact| fact.epoch == epoch)
        .map(|fact| fact.kind)
        .collect();
    assert_eq!(
        learned,
        [
            FrameFactKind::Submitted,
            FrameFactKind::Settled,
            FrameFactKind::Steps
        ]
    );

    stop(&ui_runtime, &window);
    timed_frame(&ui_runtime, &window, &mut sink);
    assert_eq!(
        sink.keeps_timings.last(),
        Some(&false),
        "the last span went"
    );
    assert_eq!(asked.get(), 2);
}

/// A segment whose frame the sink did not show still has its entry of work, and the epoch it
/// was handed over under; no number follows, since none was counted for it.
#[test]
fn a_segment_that_presents_nothing_has_its_entry() {
    let (ui_runtime, window) = shown();
    start(&ui_runtime, &window);
    let (mut sink, _) = timing_sink(SubmitVerdict::NotShown);
    timed_frame(&ui_runtime, &window, &mut sink);

    let work = journal(&ui_runtime, &window, TimelineJournal::Work).work;
    assert_eq!(work.len(), 1, "the owners ran once");
    assert!(work[0].last);
    assert!(!work[0].kind.is_empty(), "and what they did is there");

    let facts = facts(&ui_runtime, &window);
    let submitted: Vec<&FrameFact> = facts
        .iter()
        .filter(|fact| fact.kind == FrameFactKind::Submitted)
        .collect();
    assert_eq!(submitted.len(), 1);
    assert_eq!(submitted[0].segment, Some(work[0].segment));
    assert_eq!(submitted[0].epoch, sink.epochs[0].get());
    assert!(
        facts.iter().all(|fact| fact.kind != FrameFactKind::Settled),
        "a frame that was not shown is counted under no number: {facts:?}"
    );
}
