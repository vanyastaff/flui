//! `perf.start` and `perf.stop` as the agent serves them (ADR-0238 §10): the frames a window
//! presents between the two, counted and judged against its display's refresh period, each
//! caller's span its own, and the answer to each call out of order.

use std::time::Duration;

use flui_foundation::trail::Trail;
use flui_foundation::{CreationSite, FrameEpoch, PresentationAddress};
use flui_platform::{DisplayKey, DisplayRegistry, RefreshPeriod, WindowDisplay};
use flui_protocol::error::{ErrorCode, ErrorObject};
use flui_protocol::method;
use flui_protocol::perf::{BuildCause, CauseCount, FramePhase, PerfReport, PerfStartParams};
use flui_protocol::session::ClientRole;
use flui_protocol::session::WindowParams;
use flui_protocol::timeline::{TimelineJournal, TimelineParams};
use flui_protocol::wire::ActionName;
use flui_scheduler::{FramePhaseDurations, FrameTimes, PresentOutcome};
use flui_view::dev_agent::{AgentWindow, WindowLease};

use super::agent_semantics::{act_params, answer, counter, find, frame, read};
use super::*;
use crate::ui_runtime::agent_perf::{
    MAX_AWAITING_SHOWN, MAX_LATENCIES, MAX_SAMPLES, MAX_WORST, PerfSpan, SlowFrame, percentile,
};

/// A runtime showing a counter, one frame in, and its window.
fn shown() -> (UiRuntime, AgentWindow, ScriptedSink) {
    let ui_runtime = UiRuntime::for_test();
    let _presses = counter(&ui_runtime, None);
    let window = ui_runtime
        .dev_agent_window(ui_runtime.presentation_id(), &Trail::new())
        .expect("the ui_runtime hosts its primary presentation");
    let mut sink = ScriptedSink::always_presents();
    frame(&ui_runtime, &mut sink);
    (ui_runtime, window, sink)
}

/// Puts the primary window on a display refreshing every `period`, as the host delivers it.
pub(super) fn on_display(ui_runtime: &UiRuntime, period: Duration) {
    let display = WindowDisplay::new(
        DisplayRegistry::new()
            .mint(&DisplayKey::Injected(1))
            .expect("id"),
        Some(RefreshPeriod::try_from(period).expect("period")),
    );
    ui_runtime.apply_window_display(ui_runtime.presentation_id(), Some(display));
}

/// One frame that repaints the whole tree, so the window presents it.
fn presented_frame(ui_runtime: &UiRuntime, sink: &mut ScriptedSink) {
    ui_runtime.probe().pipeline().with_mut(|pipeline| {
        if let Some(root) = pipeline.root_id() {
            pipeline.mark_needs_paint(root);
        }
    });
    ui_runtime.request_redraw();
    frame(ui_runtime, sink);
}

/// Records on the primary window's frame clock a presented frame whose segment took `segment`
/// and whose submit returned `submit` after it, as a sink's settlement does, without running a
/// frame: no span takes it until the next frame or `perf.stop`.
fn record_presented(ui_runtime: &UiRuntime, segment: Duration, submit: Duration) {
    let state = ui_runtime
        .presentations
        .get(ui_runtime.presentation_id())
        .expect("the primary presentation is hosted");
    let clock = state.clock();
    let start = flui_scheduler::Instant::now();
    let times = FrameTimes {
        clock_timestamp: start,
        segment_start: start,
        segment_end: start + segment,
        submit_at: start + segment + submit,
        phases: FramePhaseDurations::new(segment / 4, segment / 4, segment / 2),
    };
    let address = PresentationAddress {
        ui_runtime_id: ui_runtime.id(),
        presentation_id: ui_runtime.presentation_id(),
    };
    let _snapshot = clock.record_frame(
        clock.telemetry_cut(),
        address,
        FrameEpoch::ZERO,
        times,
        PresentOutcome::Presented,
        None,
    );
}

fn start(ui_runtime: &UiRuntime, lease: &WindowLease) -> Result<(), ErrorObject> {
    start_with(ui_runtime, lease, PerfStartParams::new(lease.window()))
}

/// `perf.start` asked with `params` through `lease`.
fn start_with(
    ui_runtime: &UiRuntime,
    lease: &WindowLease,
    params: PerfStartParams,
) -> Result<(), ErrorObject> {
    let reply = lease
        .call::<method::PerfStart>(params)
        .expect("the inbox has room");
    answer(ui_runtime, reply).map(|_| ())
}

fn stop(ui_runtime: &UiRuntime, lease: &WindowLease) -> Result<PerfReport, ErrorObject> {
    let reply = lease
        .call::<method::PerfStop>(WindowParams::new(lease.window()))
        .expect("the inbox has room");
    answer(ui_runtime, reply)
}

/// A lease on `window` for a caller of its own: an observer's, since perf only reads.
fn lease_on(ui_runtime: &UiRuntime, window: &AgentWindow) -> WindowLease {
    let asked = window
        .lease(ClientRole::Observer)
        .expect("the inbox has room");
    answer(ui_runtime, asked).expect("the window admits an observer's lease")
}

/// How many spans the primary window's leases keep.
fn running(ui_runtime: &UiRuntime) -> usize {
    let state = ui_runtime
        .presentations
        .get(ui_runtime.presentation_id())
        .expect("the primary presentation is hosted");
    UiRuntime::with_leases(state, |leases| {
        leases
            .each_observed()
            .filter(|(holds, _)| holds.span.is_some())
            .count()
    })
    .expect("the agent's slot outlives its handles")
}

/// Asserts `refused` is `code` and its reason names `names`, so the caller knows what to do.
fn assert_refused(refused: &ErrorObject, code: ErrorCode, names: &str) {
    assert_eq!(refused.code, code, "{refused:?}");
    assert!(
        refused.message.contains(names),
        "the reason names {names}: {refused:?}"
    );
}

/// The ticks of motion tracks are the host's to count: a span reports those between its start and
/// its stop, apart from the frames, and none where the host says nothing.
///
/// Red-check: report the host's count at the stop alone.
/// ```diff
/// src/ui_runtime/agent_perf.rs
/// -        let ticks = now?.since(self.ticks);
/// +        let ticks = now?;
/// ```
/// Red-check: put the ticks among the frames.
/// ```diff
/// src/ui_runtime/agent_perf.rs
/// -        report.track_ticks = span.ticks(ctx.runtime.track_ticks(ctx.state));
/// +        report.track_ticks = span.ticks(ctx.runtime.track_ticks(ctx.state));
/// +        report.frames += report.track_ticks.as_ref().map_or(0, |ticks| ticks.shown);
/// ```
#[test]
fn a_perf_span_counts_the_ticks_of_motion_tracks_apart() {
    let (mut ui_runtime, window, mut sink) = shown();
    let lease = lease_on(&ui_runtime, &window);
    start(&ui_runtime, &lease).expect("the span starts");
    let report = stop(&ui_runtime, &lease).expect("the span reports");
    assert_eq!(report.track_ticks, None, "no host counts them");

    let counted = Rc::new(Cell::new(flui_layer::TrackTicks::new(40, 2)));
    let (host, own) = (Rc::clone(&counted), ui_runtime.presentation_id());
    ui_runtime.track_ticks = Some(Rc::new(move |address| {
        (address.presentation_id == own).then(|| host.get())
    }));
    start(&ui_runtime, &lease).expect("the span starts");
    presented_frame(&ui_runtime, &mut sink);
    counted.set(flui_layer::TrackTicks::new(47, 3));
    let report = stop(&ui_runtime, &lease).expect("the span reports");
    let ticks = report.track_ticks.expect("the host counts them");
    assert_eq!((report.frames, ticks.shown, ticks.passed_over), (1, 7, 1));
}

/// A span over a known number of presented frames counts exactly them, its worst frames are
/// the slowest first, and dropped and janky frames are judged against a known refresh period
/// and left unjudged without one.
#[test]
fn a_perf_span_counts_the_frames_presented_between_start_and_stop() {
    for (name, period) in [
        ("a known period", Some(Duration::from_secs(1))),
        ("an unknown period", None),
    ] {
        let (ui_runtime, window, mut sink) = shown();
        let lease = lease_on(&ui_runtime, &window);
        if let Some(period) = period {
            on_display(&ui_runtime, period);
        }
        presented_frame(&ui_runtime, &mut sink);
        start(&ui_runtime, &lease).expect("the span starts");
        for _ in 0..7 {
            presented_frame(&ui_runtime, &mut sink);
        }
        // A frame whose submit fails is recorded, and is not a presented frame.
        let mut failing = ScriptedSink::new(|_, _| crate::sink::SubmitVerdict::Retry);
        presented_frame(&ui_runtime, &mut failing);
        let report = stop(&ui_runtime, &lease).expect("the span reports");
        assert_eq!(report.frames, 7, "{name}: {report:#?}");
        assert_eq!(
            report.worst.len(),
            5,
            "{name}: the default five: {report:#?}"
        );
        assert!(
            report.worst.windows(2).all(|pair| pair[0].ms >= pair[1].ms),
            "{name}: slowest first: {report:#?}"
        );
        assert!(
            report.frame_time.max >= report.frame_time.p50 && report.frame_time.p50 > 0.0,
            "{name}: {report:#?}"
        );
        // A one-second period: no frame of the span comes near it.
        let judged = period.map_or((None, None, None), |_| (Some(1000.0), Some(0), Some(0)));
        assert_eq!(
            (report.refresh_period_ms, report.dropped, report.janky),
            judged,
            "{name}: {report:#?}"
        );
        assert!(report.input_to_present.is_none(), "{name}");
    }
}

/// A frame's time is its segment's work, without the submit: a 4 ms frame whose submit returns
/// 30 ms later, waiting for the next vsync as a blocking present does, reads 4 ms and makes its
/// 60 Hz deadline, while its `submit` phase shows the wait. `perf.stop` takes the frames
/// recorded since the last frame before it answers, and a pull that takes several frames
/// resumes after the last of them.
#[test]
fn a_frame_time_is_its_work_without_the_wait_for_the_next_vsync() {
    let (ui_runtime, window, mut sink) = shown();
    let lease = lease_on(&ui_runtime, &window);
    on_display(&ui_runtime, Duration::from_micros(16_667));
    start(&ui_runtime, &lease).expect("the span starts");
    record_presented(
        &ui_runtime,
        Duration::from_millis(4),
        Duration::from_millis(30),
    );
    let report = stop(&ui_runtime, &lease).expect("the span reports");
    assert_eq!(report.frames, 1, "stop took the frame: {report:#?}");
    assert_eq!(report.frame_time.max, 4.0, "{report:#?}");
    assert_eq!(
        (report.dropped, report.janky),
        (Some(0), Some(0)),
        "{report:#?}"
    );
    let submit = report.worst[0]
        .phases
        .iter()
        .find(|phase| phase.phase == FramePhase::Submit)
        .expect("the submit phase is reported");
    assert_eq!(submit.ms, 30.0, "{report:#?}");

    // Two frames recorded between pulls, then a frame: the pull after it takes all three, and
    // the stop finds nothing new. A frame first, so the span starts after a frame the clock
    // counted (a recorded frame shares the id of the last one the clock produced).
    presented_frame(&ui_runtime, &mut sink);
    start(&ui_runtime, &lease).expect("a new span starts");
    for _ in 0..2 {
        record_presented(&ui_runtime, Duration::from_millis(1), Duration::ZERO);
    }
    presented_frame(&ui_runtime, &mut sink);
    let report = stop(&ui_runtime, &lease).expect("the span reports");
    assert_eq!(report.frames, 3, "each frame once: {report:#?}");
}

/// Each count against a 10 ms period, as one frame of a span: on time at the period, dropped
/// past it, and janky too past `jank_multiplier` periods; the worst hitch, a 100 ms frame at
/// 60 Hz, is dropped and janky, so a budget of no dropped frame holds it.
#[test]
fn each_frame_is_dropped_past_one_period_and_janky_past_the_multiplier() {
    let ten = Duration::from_millis(10);
    for (name, period, ms, multiplier, counts) in [
        ("at the period", ten, 10.0, 2.0, (0, 0)),
        ("past the period", ten, 10.5, 2.0, (1, 0)),
        ("at the multiplier", ten, 20.0, 2.0, (1, 0)),
        ("past the multiplier", ten, 20.5, 2.0, (1, 1)),
        ("a multiplier of one", ten, 10.5, 1.0, (1, 1)),
        (
            "the worst hitch at 60 Hz",
            Duration::from_micros(16_667),
            100.0,
            2.0,
            (1, 1),
        ),
    ] {
        let mut span = PerfSpan::new(None, multiplier, 5);
        span.sample(slow(1, ms), Some(period));
        let report = span.report(Some(period));
        assert_eq!(
            (report.dropped, report.janky),
            (Some(counts.0), Some(counts.1)),
            "{name}: {report:#?}"
        );
    }
}

/// `refresh_period_ms` is the period every frame was judged against: a frame judged at 10 ms
/// keeps 10 ms when the display changes before the stop; frames judged against two periods
/// report none and each count by its own; a frame with no period leaves both counts unjudged;
/// a span with no frame reports the period at the stop.
#[test]
fn a_report_names_the_period_its_frames_were_judged_against() {
    let ten = Some(Duration::from_millis(10));
    let twenty = Some(Duration::from_millis(20));
    for (name, frames, at_stop, expected) in [
        ("one period", vec![ten, ten], twenty, (Some(10.0), Some(2))),
        ("two periods", vec![ten, twenty], ten, (None, Some(1))),
        ("an unknown period", vec![ten, None], ten, (None, None)),
        ("unknown, then known", vec![None, ten], ten, (None, None)),
        ("no frame", vec![], twenty, (Some(20.0), Some(0))),
        ("no frame and no period", vec![], None, (None, None)),
    ] {
        let mut span = PerfSpan::new(None, 2.0, 5);
        for (frame, period) in (1..).zip(frames) {
            // 15 ms: dropped at 10 ms, on time at 20 ms.
            span.sample(slow(frame, 15.0), period);
        }
        let report = span.report(at_stop);
        assert_eq!(
            (report.refresh_period_ms, report.dropped),
            expected,
            "{name}: {report:#?}"
        );
        assert_eq!(
            report.janky,
            report.dropped.map(|_| 0),
            "{name}: {report:#?}"
        );
    }

    // Through the window: a frame taken on a 10 ms display, the display moved to a one-second
    // one before the stop. The frame that makes the span take it is not presented, so only
    // the recorded frame is counted.
    let (ui_runtime, window, _sink) = shown();
    let lease = lease_on(&ui_runtime, &window);
    on_display(&ui_runtime, Duration::from_millis(10));
    start(&ui_runtime, &lease).expect("the span starts");
    record_presented(&ui_runtime, Duration::from_millis(15), Duration::ZERO);
    let mut failing = ScriptedSink::new(|_, _| crate::sink::SubmitVerdict::Retry);
    presented_frame(&ui_runtime, &mut failing);
    on_display(&ui_runtime, Duration::from_secs(1));
    let report = stop(&ui_runtime, &lease).expect("the span reports");
    assert_eq!(report.refresh_period_ms, Some(10.0), "{report:#?}");
    assert_eq!(report.dropped, Some(1), "the 15 ms frame: {report:#?}");
}

/// A read of the time line tells the period of the display the window is on, so its reader knows what a
/// frame may take while the span runs.
#[test]
fn a_read_of_the_time_line_tells_the_display_of_the_moment() {
    let (ui_runtime, window, _sink) = shown();
    let lease = lease_on(&ui_runtime, &window);
    let mut asked = PerfStartParams::new(lease.window());
    asked.timeline = Some(true);
    start_with(&ui_runtime, &lease, asked).expect("the span starts");
    let period = || {
        let asked = TimelineParams::new(lease.window(), TimelineJournal::Frames);
        let reply = lease.call::<method::PerfRead>(asked);
        let told = answer(&ui_runtime, reply.expect("the inbox has room"));
        told.expect("the span has a time line").period_us
    };
    assert_eq!(period(), None, "no display is known");
    for ms in [10, 20] {
        on_display(&ui_runtime, Duration::from_millis(ms));
        assert_eq!(period(), Some(ms * 1000));
    }
}

/// Each call out of order has its answer: a stop with no span and a second start through the
/// same lease are refused `invalid_argument`, and a stop after the window closed answers `gone`,
/// whether it was asked before the close or after.
#[test]
fn each_perf_call_out_of_order_has_a_defined_answer() {
    let (mut ui_runtime, window, mut sink) = shown();
    let lease = lease_on(&ui_runtime, &window);

    let refused = stop(&ui_runtime, &lease).expect_err("no span runs");
    assert_refused(&refused, ErrorCode::InvalidArgument, "perf.start");
    start(&ui_runtime, &lease).expect("the span starts");
    let again = start(&ui_runtime, &lease).expect_err("the caller's span already runs");
    assert_refused(&again, ErrorCode::InvalidArgument, "perf.stop");
    presented_frame(&ui_runtime, &mut sink);
    let report = stop(&ui_runtime, &lease).expect("the first span still runs");
    assert_eq!(
        report.frames, 1,
        "the refused start left the span as it was"
    );

    // A window that closes between the two.
    let second = ui_runtime.install_second_presentation_for_test();
    let other = ui_runtime
        .dev_agent_window(second, &Trail::new())
        .expect("the ui_runtime hosts the second presentation");
    let other_lease = lease_on(&ui_runtime, &other);
    frame(&ui_runtime, &mut sink);
    start(&ui_runtime, &other_lease).expect("the span starts");
    // Asked before the close, answered after it.
    let queued = other_lease
        .call::<method::PerfStop>(WindowParams::new(other.id()))
        .expect("the inbox has room");
    assert!(
        ui_runtime.close_presentation_entered(second),
        "the window closes"
    );
    let gone = answer(&ui_runtime, queued).expect_err("the window closed");
    assert_eq!(gone.code, ErrorCode::Gone, "{gone:?}");
    // Asked after it: the closed window refuses the call itself, or its owner answers it gone.
    let gone = match other_lease.call::<method::PerfStop>(WindowParams::new(other.id())) {
        Err(refused) => refused,
        Ok(reply) => answer(&ui_runtime, reply).expect_err("the window closed"),
    };
    assert_eq!(gone.code, ErrorCode::Gone, "{gone:?}");
}

/// A presented frame `ms` long.
fn slow(frame: u64, ms: f64) -> SlowFrame {
    SlowFrame {
        frame,
        ms,
        build_ms: ms / 4.0,
        layout_ms: ms / 4.0,
        paint_ms: ms / 4.0,
        submit_ms: ms / 4.0,
    }
}

/// Frames against a 10 ms period at a 2× jank threshold: on time, dropped past one period,
/// janky past two and dropped too; the percentiles by nearest rank; the worst frames slowest
/// first and capped, the earliest kept among equal times.
#[test]
fn a_span_judges_each_frame_against_the_period_and_keeps_its_slowest() {
    let period = Some(Duration::from_millis(10));
    let mut span = PerfSpan::new(None, 2.0, 3);
    for (frame, ms) in [
        (1, 5.0),
        (2, 10.0),
        (3, 15.0),
        (4, 20.0),
        (5, 25.0),
        (6, 1.0),
    ] {
        span.sample(slow(frame, ms), period);
    }
    let report = span.report(period);
    assert_eq!(report.frames, 6);
    assert_eq!(
        report.dropped,
        Some(3),
        "15, 20 and 25 ms miss one period: {report:#?}"
    );
    assert_eq!(
        report.janky,
        Some(1),
        "25 ms is past two periods: {report:#?}"
    );
    let worst: Vec<u64> = report.worst.iter().map(|sample| sample.frame).collect();
    assert_eq!(
        worst,
        vec![5, 4, 3],
        "slowest first, three kept: {report:#?}"
    );
    assert_eq!(report.worst[0].phases.len(), 4, "{report:#?}");
    assert_eq!(report.frame_time.p50, 10.0, "{report:#?}");
    assert_eq!(report.frame_time.p90, 25.0, "{report:#?}");
    assert_eq!(report.frame_time.max, 25.0, "{report:#?}");

    // Three frames of one time, two kept: the earliest two, in order.
    let mut span = PerfSpan::new(None, 2.0, 2);
    for frame in 1..=3 {
        span.sample(slow(frame, 10.0), period);
    }
    let worst: Vec<u64> = span
        .report(period)
        .worst
        .iter()
        .map(|sample| sample.frame)
        .collect();
    assert_eq!(worst, vec![1, 2], "the earliest of equal times");
}

/// Past the cap the oldest times give way: the percentiles describe the last frames, the count
/// and the largest time the whole span. An empty span reports zeros.
#[test]
fn a_span_keeps_a_bounded_window_of_times() {
    let mut span = PerfSpan::new(None, 2.0, MAX_WORST);
    let slow_frames = 50;
    for frame in 1..=slow_frames {
        span.sample(slow(frame, 500.0), None);
    }
    let samples = u64::try_from(MAX_SAMPLES).expect("fits");
    for frame in slow_frames + 1..=slow_frames + samples {
        span.sample(slow(frame, 1.0), None);
    }
    let report = span.report(None);
    assert_eq!(report.frames, slow_frames + samples);
    assert_eq!(
        report.frame_time.p99, 1.0,
        "the 500 ms frames left the window"
    );
    assert_eq!(
        report.frame_time.max, 500.0,
        "but the largest covers the span"
    );
    assert_eq!(report.worst[0].frame, 1);

    let empty = PerfSpan::new(None, 2.0, 5).report(None);
    assert_eq!(empty.frames, 0);
    assert_eq!(empty.frame_time.p50, 0.0);
    assert_eq!(percentile(&[], 0.5), 0.0);
    assert_eq!(percentile(&[1.0, 2.0, 3.0, 4.0], 0.5), 2.0);
    assert_eq!(percentile(&[1.0, 2.0, 3.0, 4.0], 0.99), 4.0);
    assert_eq!(
        percentile(&[1.0, 2.0, 3.0, 4.0], 0.0),
        1.0,
        "rank 0 is the first"
    );
}

/// `perf.start`'s parameters are checked before a span starts: a jank multiplier that is not
/// finite and at least 1 is refused `invalid_argument` and starts nothing; `worst` reports at
/// most 64 frames whatever it asks, and as many as it asks below that.
#[test]
fn perf_start_checks_its_parameters() {
    let (ui_runtime, window, mut sink) = shown();
    let lease = lease_on(&ui_runtime, &window);
    for refused in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 0.5, 0.999] {
        let mut params = PerfStartParams::new(window.id());
        params.jank_multiplier = Some(refused);
        let error = start_with(&ui_runtime, &lease, params).expect_err("refused");
        assert_refused(&error, ErrorCode::InvalidArgument, "jank_multiplier");
        let stopped = stop(&ui_runtime, &lease).expect_err("the refusal started no span");
        assert_eq!(
            stopped.code,
            ErrorCode::InvalidArgument,
            "{refused}: {stopped:?}"
        );
    }
    let mut at_one = PerfStartParams::new(window.id());
    at_one.jank_multiplier = Some(1.0);
    start_with(&ui_runtime, &lease, at_one).expect("one period is a threshold");
    stop(&ui_runtime, &lease).expect("the span reports");

    for (name, worst, kept) in [
        ("past the cap", Some(1000), MAX_WORST),
        ("the largest u32", Some(u32::MAX), MAX_WORST),
        ("one asked", Some(1), 1),
        ("none asked", Some(0), 0),
    ] {
        let mut params = PerfStartParams::new(window.id());
        params.worst = worst;
        start_with(&ui_runtime, &lease, params).expect("the span starts");
        for _ in 0..MAX_WORST + 6 {
            presented_frame(&ui_runtime, &mut sink);
        }
        let report = stop(&ui_runtime, &lease).expect("the span reports");
        assert_eq!(report.worst.len(), kept, "{name}: {report:#?}");
    }
}

/// The percentiles are by nearest rank over the span's frames, each in its own slot: over the
/// times 1 to 100 ms the 50th, 90th, 95th and 99th percentiles are 50, 90, 95 and 99 ms.
#[test]
fn a_report_names_each_percentile_by_nearest_rank() {
    let mut span = PerfSpan::new(None, 2.0, 5);
    // Out of order: the report sorts them.
    for ms in (1..=100).rev() {
        span.sample(slow(ms, f64::from(u32::try_from(ms).expect("fits"))), None);
    }
    let report = span.report(None);
    let time = report.frame_time;
    assert_eq!(
        (time.p50, time.p90, time.p95, time.p99, time.max),
        (50.0, 90.0, 95.0, 99.0, 100.0),
        "{report:#?}"
    );
}

/// Each caller keeps its own span: a second lease starts beside the first, and either stops
/// only its own, counted from its own start; a lease released without `perf.stop` takes only
/// its own span.
#[test]
fn each_caller_keeps_its_own_span_until_it_stops_or_goes() {
    let (ui_runtime, window, mut sink) = shown();
    let first = lease_on(&ui_runtime, &window);
    let second = lease_on(&ui_runtime, &window);

    start(&ui_runtime, &first).expect("the first caller's span starts");
    presented_frame(&ui_runtime, &mut sink);
    start(&ui_runtime, &second).expect("the second caller's span starts beside it");
    presented_frame(&ui_runtime, &mut sink);
    let report = stop(&ui_runtime, &second).expect("the second caller stops its own");
    assert_eq!(report.frames, 1, "from its own start: {report:#?}");
    let refused = stop(&ui_runtime, &second).expect_err("its span has ended");
    assert_eq!(refused.code, ErrorCode::InvalidArgument, "{refused:?}");
    presented_frame(&ui_runtime, &mut sink);
    let report = stop(&ui_runtime, &first).expect("the first span ran on");
    assert_eq!(report.frames, 3, "the other's stop left it: {report:#?}");

    // The second caller goes without stopping: its lease's end, served at the next drain,
    // releases its span alone.
    start(&ui_runtime, &first).expect("a new span starts");
    start(&ui_runtime, &second).expect("a new span starts");
    presented_frame(&ui_runtime, &mut sink);
    drop(second);
    let _report = ui_runtime.drain_commands();
    assert_eq!(running(&ui_runtime), 1, "the released caller's span went");
    presented_frame(&ui_runtime, &mut sink);
    let report = stop(&ui_runtime, &first).expect("the first span ran on");
    assert_eq!(report.frames, 2, "{report:#?}");
}

/// `read` of the primary window's frame clock.
fn with_clock<R>(ui_runtime: &UiRuntime, read: impl FnOnce(&flui_scheduler::FrameClock) -> R) -> R {
    read(
        ui_runtime
            .presentations
            .get(ui_runtime.presentation_id())
            .expect("the primary presentation is hosted")
            .clock(),
    )
}

/// The primary window's recorded frames, oldest first.
fn recorded(ui_runtime: &UiRuntime) -> Vec<flui_scheduler::FrameSnapshot> {
    with_clock(ui_runtime, |clock| clock.frames_since(None))
}

/// The last frame the primary window recorded.
fn last_frame(ui_runtime: &UiRuntime) -> flui_scheduler::FrameSnapshot {
    recorded(ui_runtime)
        .last()
        .copied()
        .expect("a frame was recorded")
}

/// The platform reports the primary window's frame `epoch` shown at `at`, as a frame request
/// carries the report: the clock keeps it, and a frame the span already took counts then.
fn report_shown(ui_runtime: &UiRuntime, epoch: FrameEpoch, at: flui_scheduler::Instant) {
    if let Some(shown) = with_clock(ui_runtime, |clock| clock.record_shown(epoch, at)) {
        ui_runtime.sample_agent_shown(ui_runtime.presentation_id(), &shown);
    }
}

/// One input routed now, and the frame `sink` takes that carries it.
fn frame_with_input(ui_runtime: &UiRuntime, sink: &mut ScriptedSink) -> flui_scheduler::Instant {
    let arrival = flui_scheduler::Instant::now();
    let _input = with_clock(ui_runtime, |clock| clock.stamp_input_epoch(arrival));
    presented_frame(ui_runtime, sink);
    arrival
}

/// `duration` in milliseconds.
fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

/// An input counts once its frame is reported shown, from its routing to the showing, split
/// into its phases, whether the report reached the frame before the span took it (a report
/// that came before the frame recorded) or after (the usual order, the report riding a later
/// frame's request); a shown frame that carried no input adds nothing.
#[test]
fn an_input_counts_once_its_frame_is_reported_shown() {
    for (name, report_first) in [
        ("the report before the span took the frame", true),
        ("the report after the span took the frame", false),
    ] {
        let (ui_runtime, window, mut sink) = shown();
        let lease = lease_on(&ui_runtime, &window);
        start(&ui_runtime, &lease).expect("the span starts");
        let next = last_frame(&ui_runtime).epoch.next();
        let at = flui_scheduler::Instant::now() + Duration::from_millis(10);
        if report_first {
            report_shown(&ui_runtime, next, at);
        }
        let routed = frame_with_input(&ui_runtime, &mut sink);
        let carrier = last_frame(&ui_runtime);
        assert_eq!(carrier.epoch, next, "{name}");
        assert_eq!(carrier.input_epochs.len(), 1, "{name}");
        if !report_first {
            report_shown(&ui_runtime, next, at);
        }
        // A second report of the same frame, and a shown frame with no input, add nothing.
        report_shown(&ui_runtime, next, at + Duration::from_millis(5));
        presented_frame(&ui_runtime, &mut sink);
        report_shown(&ui_runtime, last_frame(&ui_runtime).epoch, at);
        let report = stop(&ui_runtime, &lease).expect("the span reports");
        let latency = report.input_to_present.expect("an input was shown");
        let total = ms(at - routed);
        assert_eq!(
            (latency.total.p50, latency.total.max),
            (total, total),
            "{name}: one input, counted once: {latency:#?}"
        );
        assert_eq!(
            (
                latency.input_delay.max,
                latency.processing.max,
                latency.presentation_delay.max
            ),
            (
                ms(carrier.segment_start - routed),
                ms(carrier.segment_span()),
                ms(at - carrier.submit_at)
            ),
            "{name}: {latency:#?}"
        );
    }
}

/// A frame the span did not take counts no input: one recorded before `perf.start`, though
/// shown after it, and one whose submit failed, though reported shown.
#[test]
fn only_the_spans_presented_frames_count_their_inputs() {
    let (ui_runtime, window, mut sink) = shown();
    let lease = lease_on(&ui_runtime, &window);
    let _routed = frame_with_input(&ui_runtime, &mut sink);
    let before = last_frame(&ui_runtime);
    start(&ui_runtime, &lease).expect("the span starts");
    let at = flui_scheduler::Instant::now() + Duration::from_secs(1);
    report_shown(&ui_runtime, before.epoch, at);
    let _input = with_clock(&ui_runtime, |clock| clock.stamp_input_epoch(at));
    let mut failing = ScriptedSink::new(|_, _| crate::sink::SubmitVerdict::Retry);
    presented_frame(&ui_runtime, &mut failing);
    let unpresented = last_frame(&ui_runtime);
    assert_ne!(unpresented.present_outcome, PresentOutcome::Presented);
    assert!(
        !unpresented.input_epochs.is_empty(),
        "the failed frame carried the input"
    );
    report_shown(&ui_runtime, unpresented.epoch, at);
    let report = stop(&ui_runtime, &lease).expect("the span reports");
    assert!(report.input_to_present.is_none(), "{report:#?}");
}

/// A span waits on the showing of its last [`MAX_AWAITING_SHOWN`] frames with input: a report
/// of an older one counts nothing, and one of the newest counts its input.
#[test]
fn a_span_waits_on_the_showing_of_its_newest_frames_only() {
    let (ui_runtime, window, mut sink) = shown();
    let lease = lease_on(&ui_runtime, &window);
    start(&ui_runtime, &lease).expect("the span starts");
    let mut carriers = Vec::with_capacity(MAX_AWAITING_SHOWN + 1);
    for _ in 0..=MAX_AWAITING_SHOWN {
        let _routed = frame_with_input(&ui_runtime, &mut sink);
        carriers.push(last_frame(&ui_runtime));
    }
    let at = flui_scheduler::Instant::now() + Duration::from_secs(1);
    let oldest = carriers[0];
    report_shown(&ui_runtime, oldest.epoch, at);
    let report = stop(&ui_runtime, &lease).expect("the span reports");
    assert!(report.input_to_present.is_none(), "{report:#?}");

    start(&ui_runtime, &lease).expect("a new span starts");
    for _ in 0..MAX_AWAITING_SHOWN {
        let _routed = frame_with_input(&ui_runtime, &mut sink);
    }
    let first = recorded(&ui_runtime)[recorded(&ui_runtime).len() - MAX_AWAITING_SHOWN];
    report_shown(&ui_runtime, first.epoch, at);
    let report = stop(&ui_runtime, &lease).expect("the span reports");
    let latency = report
        .input_to_present
        .expect("the oldest awaited frame counts");
    assert_eq!(
        latency.total.max,
        ms(at - first.input_epochs.iter().next().expect("an input").arrival)
    );
}

/// What a span waits on is only its frames with input not yet shown: frames that carried no
/// input, and a frame whose showing was counted, leave the oldest frame with input waiting.
#[test]
fn a_span_waits_only_on_frames_with_input_not_yet_shown() {
    let (ui_runtime, window, mut sink) = shown();
    let lease = lease_on(&ui_runtime, &window);
    start(&ui_runtime, &lease).expect("the span starts");
    let routed = frame_with_input(&ui_runtime, &mut sink);
    let oldest = last_frame(&ui_runtime);
    for _ in 0..MAX_AWAITING_SHOWN {
        presented_frame(&ui_runtime, &mut sink);
    }
    let at = flui_scheduler::Instant::now() + Duration::from_secs(1);
    for _ in 1..MAX_AWAITING_SHOWN {
        let _routed = frame_with_input(&ui_runtime, &mut sink);
    }
    // The newest is shown and counted, then one more frame with input waits beside the oldest.
    report_shown(&ui_runtime, last_frame(&ui_runtime).epoch, at);
    let _routed = frame_with_input(&ui_runtime, &mut sink);
    report_shown(&ui_runtime, oldest.epoch, at);
    let report = stop(&ui_runtime, &lease).expect("the span reports");
    let latency = report.input_to_present.expect("both shown frames count");
    assert_eq!(latency.total.max, ms(at - routed), "{latency:#?}");
}

/// A showing before the submit the frame recorded (a raster thread's frame, whose submit is
/// stamped when the owner drains its settlement) counts its input to the showing, with no wait
/// from the submit to it.
#[test]
fn a_showing_before_the_recorded_submit_counts_to_the_showing() {
    let (ui_runtime, window, mut sink) = shown();
    let lease = lease_on(&ui_runtime, &window);
    start(&ui_runtime, &lease).expect("the span starts");
    let routed = frame_with_input(&ui_runtime, &mut sink);
    let carrier = last_frame(&ui_runtime);
    let at = carrier.segment_start;
    assert!(
        at < carrier.submit_at,
        "the showing precedes the recorded submit"
    );
    report_shown(&ui_runtime, carrier.epoch, at);
    let report = stop(&ui_runtime, &lease).expect("the span reports");
    let latency = report.input_to_present.expect("the frame was shown");
    assert_eq!(latency.total.max, ms(at - routed), "{latency:#?}");
    assert_eq!(latency.presentation_delay.max, 0.0, "{latency:#?}");
}

/// Past [`MAX_LATENCIES`] inputs the oldest give way: a slow first input leaves the percentiles
/// once that many inputs followed it.
#[test]
fn a_span_keeps_the_latencies_of_its_last_inputs() {
    let (ui_runtime, window, mut sink) = shown();
    let lease = lease_on(&ui_runtime, &window);
    start(&ui_runtime, &lease).expect("the span starts");
    let _routed = frame_with_input(&ui_runtime, &mut sink);
    let slow = last_frame(&ui_runtime);
    report_shown(
        &ui_runtime,
        slow.epoch,
        slow.submit_at + Duration::from_secs(1),
    );
    for _ in 0..MAX_LATENCIES - 1 {
        let _routed = frame_with_input(&ui_runtime, &mut sink);
        let carrier = last_frame(&ui_runtime);
        report_shown(&ui_runtime, carrier.epoch, carrier.submit_at);
    }
    let kept = stop(&ui_runtime, &lease).expect("the span reports");
    let kept = kept.input_to_present.expect("inputs were shown").total.max;
    assert!(
        kept >= 1000.0,
        "the slow input is among the last {MAX_LATENCIES}: {kept}"
    );

    start(&ui_runtime, &lease).expect("a new span starts");
    let _routed = frame_with_input(&ui_runtime, &mut sink);
    let slow = last_frame(&ui_runtime);
    report_shown(
        &ui_runtime,
        slow.epoch,
        slow.submit_at + Duration::from_secs(1),
    );
    for _ in 0..MAX_LATENCIES {
        let _routed = frame_with_input(&ui_runtime, &mut sink);
        let carrier = last_frame(&ui_runtime);
        report_shown(&ui_runtime, carrier.epoch, carrier.submit_at);
    }
    let report = stop(&ui_runtime, &lease).expect("the span reports");
    let latency = report.input_to_present.expect("inputs were shown");
    assert!(
        latency.total.max < 1000.0,
        "the slow input gave way: {latency:#?}"
    );
}

/// Each phase's percentiles are taken by nearest rank over the inputs counted: a hundred inputs
/// shown 1 to 100 ms after their submits.
#[test]
fn an_input_latency_reports_each_percentile_by_nearest_rank() {
    let (ui_runtime, window, mut sink) = shown();
    let lease = lease_on(&ui_runtime, &window);
    start(&ui_runtime, &lease).expect("the span starts");
    let mut waits = Vec::with_capacity(100);
    for wait in 1..=100 {
        let _routed = frame_with_input(&ui_runtime, &mut sink);
        let carrier = last_frame(&ui_runtime);
        report_shown(
            &ui_runtime,
            carrier.epoch,
            carrier.submit_at + Duration::from_millis(wait),
        );
        waits.push(ms(Duration::from_millis(wait)));
    }
    let report = stop(&ui_runtime, &lease).expect("the span reports");
    let latency = report.input_to_present.expect("inputs were shown");
    assert_eq!(
        latency.presentation_delay,
        flui_protocol::perf::Distribution::new(
            percentile(&waits, 0.50),
            percentile(&waits, 0.90),
            percentile(&waits, 0.95),
            percentile(&waits, 0.99),
            ms(Duration::from_millis(100)),
        ),
        "{latency:#?}"
    );
    assert_ne!(
        latency.presentation_delay.p50,
        latency.presentation_delay.p90
    );
}

/// A frame recorded with no stamp names no showing a report could carry, so it does not wait:
/// many of them leave a stamped frame with input waiting on its showing.
#[test]
fn a_frame_with_no_stamp_does_not_wait_on_its_showing() {
    let (ui_runtime, window, mut sink) = shown();
    let lease = lease_on(&ui_runtime, &window);
    start(&ui_runtime, &lease).expect("the span starts");
    let routed = frame_with_input(&ui_runtime, &mut sink);
    let stamped = last_frame(&ui_runtime);
    for _ in 0..MAX_AWAITING_SHOWN {
        let _input = with_clock(&ui_runtime, |clock| {
            clock.stamp_input_epoch(flui_scheduler::Instant::now())
        });
        record_presented(&ui_runtime, Duration::from_millis(1), Duration::ZERO);
    }
    presented_frame(&ui_runtime, &mut sink);
    let at = flui_scheduler::Instant::now() + Duration::from_secs(1);
    report_shown(&ui_runtime, stamped.epoch, at);
    let report = stop(&ui_runtime, &lease).expect("the span reports");
    let latency = report
        .input_to_present
        .expect("the stamped frame still waited");
    assert_eq!(latency.total.max, ms(at - routed), "{latency:#?}");
}

/// The report names what each view built over the span and what asked for it: a press that
/// writes a signal rebuilds the view that reads it, and that view's rebuild hands its children
/// new ones. A view keeps no more than the span: what it built before `perf.start` is left out.
#[test]
fn a_report_names_what_each_view_built_and_what_asked_for_it() {
    let ui_runtime = UiRuntime::for_test();
    let _presses = counter(&ui_runtime, None);
    let window = ui_runtime
        .leased_window(ui_runtime.presentation_id())
        .expect("the ui_runtime hosts its primary presentation");
    let mut sink = ScriptedSink::always_presents();
    frame(&ui_runtime, &mut sink);

    start(&ui_runtime, &window).expect("the span starts");
    for _ in 0..2 {
        let button = find(&read(&ui_runtime, &window), "Increment").id;
        let press = window
            .call::<method::ElementPerformAction>(act_params(&window, button, ActionName::Invoke))
            .expect("the inbox has room");
        answer(&ui_runtime, press).expect("the button takes a press");
        frame(&ui_runtime, &mut sink);
    }
    let report = stop(&ui_runtime, &window).expect("the span reports");

    let built = |view: &str| {
        report
            .views
            .iter()
            .find(|cost| cost.view == view)
            .unwrap_or_else(|| panic!("no `{view}` in {:#?}", report.views))
    };
    let counter = built("Counter");
    assert_eq!(counter.builds, 2, "{counter:#?}");
    assert_eq!(
        counter.causes,
        [CauseCount::new(BuildCause::SignalChange, 2)],
        "{counter:#?}"
    );
    assert!(counter.type_name.ends_with("::Counter"), "{counter:#?}");
    let button = built("RawButton");
    assert_eq!(
        button.causes,
        [CauseCount::new(BuildCause::ParentUpdate, 2)],
        "{button:#?}"
    );
    assert!(
        report.views.is_sorted_by(|one, next| one.ms >= next.ms),
        "the costliest first: {:#?}",
        report.views
    );
    assert!(counter.ms > 0.0, "{counter:#?}");
    assert!(
        report.views.iter().all(|cost| cost.builds > 0),
        "a view that was only skipped cost no build: {:#?}",
        report.views
    );
    // Where a program keeps them: the place that made the view, and the field that keeps it from
    // being compared.
    let label = built("Text");
    let place = label.created_at.as_deref();
    assert_eq!(
        place.is_some_and(|place| place.contains("agent_semantics.rs:")),
        CreationSite::KEPT,
        "{label:#?}"
    );
    assert_eq!(
        button.uncompared.is_some(),
        CreationSite::KEPT,
        "{button:#?}"
    );
}

/// A span reports no more views than `views` asks for, the costliest of them, and none when it
/// asks for none: four spans over the same frame, each asked for another number.
#[test]
fn a_span_reports_as_many_views_as_it_was_asked_for() {
    let ui_runtime = UiRuntime::for_test();
    let window = ui_runtime
        .dev_agent_window(ui_runtime.presentation_id(), &Trail::new())
        .expect("the ui_runtime hosts its primary presentation");
    let spans = [64, 2, 1, 0].map(|asked| {
        let lease = lease_on(&ui_runtime, &window);
        let mut params = PerfStartParams::new(lease.window());
        params.views = Some(asked);
        start_with(&ui_runtime, &lease, params).expect("the span starts");
        lease
    });
    let _presses = counter(&ui_runtime, None);
    frame(&ui_runtime, &mut ScriptedSink::always_presents());
    let [all, two, one, none] = spans.map(|lease| {
        let report = stop(&ui_runtime, &lease).expect("the span reports");
        report.views
    });
    assert!(all.len() > 2, "{all:#?}");
    assert_eq!(two, all[..2]);
    assert_eq!(one, all[..1]);
    assert!(none.is_empty(), "{none:#?}");
}

/// A view that a parent handed on equal is counted as skipped beside its builds: the button's label
/// builds once, and a press builds the button and not the label.
#[test]
fn a_report_counts_what_a_view_skipped() {
    let ui_runtime = UiRuntime::for_test();
    let window = ui_runtime
        .leased_window(ui_runtime.presentation_id())
        .expect("the ui_runtime hosts its primary presentation");
    start(&ui_runtime, &window).expect("the span starts");
    let _presses = counter(&ui_runtime, None);
    let mut sink = ScriptedSink::always_presents();
    frame(&ui_runtime, &mut sink);
    let button = find(&read(&ui_runtime, &window), "Increment").id;
    let press = window
        .call::<method::ElementPerformAction>(act_params(&window, button, ActionName::Invoke))
        .expect("the inbox has room");
    answer(&ui_runtime, press).expect("the button takes a press");
    frame(&ui_runtime, &mut sink);
    let report = stop(&ui_runtime, &window).expect("the span reports");

    // The count's text is another one, whose string changes: apart where the program keeps places.
    let texts = report.views.iter().filter(|cost| cost.view == "Text");
    let counted: Vec<(u64, u64)> = texts.map(|cost| (cost.builds, cost.skips)).collect();
    if CreationSite::KEPT {
        assert_eq!(counted.len(), 2, "{:#?}", report.views);
        assert!(counted.contains(&(1, 1)), "the label: {:#?}", report.views);
        assert!(counted.contains(&(2, 0)), "the count: {:#?}", report.views);
    } else {
        assert_eq!(counted, [(3, 1)], "{:#?}", report.views);
    }
}

/// Out-of-frame `time_line_sink` drains ready frame timings and engine-inbox overflow drops on
/// `perf.read { journal: frames }` without waiting for another submit, keeps timing enabled while
/// another lease still holds a timeline span, and disables it immediately when the last span stops.
#[test]
fn time_line_sink_drains_tail_frames_reports_overflow_and_disables_on_last_stop() {
    use std::cell::RefCell;

    use flui_foundation::{FrameTiming, RasterStep, RasterSteps, StepSpan};

    let (mut ui_runtime, window, mut sink) = shown();
    let keep_log: Rc<RefCell<Vec<bool>>> = Rc::default();
    let pending: Rc<RefCell<(Vec<FrameTiming>, u64)>> = Rc::default();
    {
        let keep_log = Rc::clone(&keep_log);
        let pending = Rc::clone(&pending);
        ui_runtime.time_line_sink = Some(Rc::new(move |_, keep, into| {
            keep_log.borrow_mut().push(keep);
            let mut state = pending.borrow_mut();
            into.append(&mut state.0);
            std::mem::take(&mut state.1)
        }));
    }

    let first = answer(
        &ui_runtime,
        window.lease(ClientRole::Driver).expect("driver lease"),
    )
    .expect("admitted");
    let second = answer(
        &ui_runtime,
        window.lease(ClientRole::Observer).expect("observer lease"),
    )
    .expect("admitted");

    let mut params = PerfStartParams::new(first.window());
    params.timeline = Some(true);
    start_with(&ui_runtime, &first, params).expect("first timeline span starts");
    assert_eq!(*keep_log.borrow(), [true]);
    start_with(&ui_runtime, &second, params).expect("second timeline span joins");
    assert_eq!(*keep_log.borrow(), [true, true]);

    presented_frame(&ui_runtime, &mut sink);
    let epoch = *sink.epochs.last().expect("submitted epoch");

    // Stage a tail timing + 3 dropped engine timings AFTER the last submit, with no further frame.
    pending
        .borrow_mut()
        .0
        .push(FrameTiming::Steps(RasterSteps::new(
            epoch,
            vec![StepSpan::new(
                RasterStep::Record,
                web_time::Instant::now(),
                Duration::from_micros(420),
            )],
        )));
    pending.borrow_mut().1 = 3;

    let read_call = first
        .call::<method::PerfRead>(TimelineParams::new(first.window(), TimelineJournal::Frames))
        .expect("the inbox has room");
    let timeline = answer(&ui_runtime, read_call).expect("frames journal reads");
    assert_eq!(
        timeline.dropped, 3,
        "engine-inbox overflow is reported in Timeline::dropped"
    );
    assert!(
        timeline.frames.iter().any(|fact| fact.kind
            == flui_protocol::timeline::FrameFactKind::Steps
            && fact.epoch == epoch.get()),
        "tail frame steps arrived on perf.read without waiting for another submit: {:#?}",
        timeline.frames
    );

    // Stopping one span while the second still holds the timeline keeps timing enabled (`true`).
    let _ = stop(&ui_runtime, &first).expect("first span stops");
    assert_eq!(keep_log.borrow().last().copied(), Some(true));

    // Stopping the last timeline span immediately tells the host `keep = false`.
    let _ = stop(&ui_runtime, &second).expect("second span stops");
    assert_eq!(keep_log.borrow().last().copied(), Some(false));

    // Dropping the last lease holding a timeline span without calling `perf.stop` also disables
    // engine timing immediately on lease retirement.
    let third = answer(
        &ui_runtime,
        window.lease(ClientRole::Observer).expect("observer lease"),
    )
    .expect("admitted");
    let mut params = PerfStartParams::new(third.window());
    params.timeline = Some(true);
    start_with(&ui_runtime, &third, params).expect("third timeline span starts");
    assert_eq!(keep_log.borrow().last().copied(), Some(true));
    drop(third);
    let _ = ui_runtime.drain_commands();
    assert_eq!(
        keep_log.borrow().last().copied(),
        Some(false),
        "dropping the last timeline lease must disable engine timing"
    );
}

/// `PerfReport` reports `raster_time` (summing `RasterPhases` excluding `present` vsync wait)
/// and `gpu_time` (from late-arriving GPU timestamp readbacks, ADR-0388), and leaves both `None`
/// when a sink reports neither.
#[test]
fn perf_report_collects_raster_work_excluding_present_and_late_gpu_times() {
    use flui_foundation::{GpuFrameTime, PhaseTime, RasterCounters};

    // Without raster phases or GPU times, both distributions stay None.
    let (ui_runtime, window, mut sink) = shown();
    let lease = answer(
        &ui_runtime,
        window.lease(ClientRole::Driver).expect("driver lease"),
    )
    .expect("admitted");
    start(&ui_runtime, &lease).expect("span starts");
    presented_frame(&ui_runtime, &mut sink);
    let bare = stop(&ui_runtime, &lease).expect("span stops");
    assert_eq!(bare.raster_time, None);
    assert_eq!(bare.gpu_time, None);

    // With raster phases (including a large `present` vsync wait) and late GPU times:
    let mut counters = RasterCounters::default();
    counters.phases.record = PhaseTime::Micros(2_000);
    counters.phases.submit = PhaseTime::Micros(500);
    counters.phases.present = PhaseTime::Micros(14_000);
    let gpu_sent = std::cell::Cell::new(false);
    let mut timed_sink = ScriptedSink::always_presents()
        .with_raster_counters(move |_| counters)
        .with_gpu_times(move |epochs, into| {
            // Deliver the first frame's GPU time on the second frame's submit (late readback).
            if epochs.len() >= 2 && !gpu_sent.replace(true) {
                into.push(GpuFrameTime::new(
                    epochs[epochs.len() - 2],
                    Duration::from_micros(3_250),
                ));
            }
        });

    start(&ui_runtime, &lease).expect("second span starts");
    presented_frame(&ui_runtime, &mut timed_sink);
    presented_frame(&ui_runtime, &mut timed_sink);
    let report = stop(&ui_runtime, &lease).expect("second span stops");

    let raster = report.raster_time.expect("raster_time reported");
    assert!(
        (raster.max - 2.5).abs() < 1e-6,
        "raster_time must sum work phases (2.0 + 0.5 = 2.5 ms) and exclude 14 ms present wait: {raster:?}"
    );
    let gpu = report.gpu_time.expect("late gpu_time reported");
    assert!(
        (gpu.max - 3.25).abs() < 1e-6,
        "late-arriving GPU time (3.25 ms) must land in PerfReport::gpu_time: {gpu:?}"
    );

    // Eager same-frame GPU time (reported before `after_frame` calls `PerfSpan::pull`):
    let mut eager_sink = ScriptedSink::always_presents().with_gpu_times(|epochs, into| {
        if let Some(&epoch) = epochs.last() {
            into.push(GpuFrameTime::new(epoch, Duration::from_micros(1_500)));
        }
    });
    start(&ui_runtime, &lease).expect("third span starts");
    presented_frame(&ui_runtime, &mut eager_sink);
    let eager_report = stop(&ui_runtime, &lease).expect("third span stops");
    let eager_gpu = eager_report.gpu_time.expect("eager gpu_time reported");
    assert!(
        (eager_gpu.max - 1.5).abs() < 1e-6,
        "eager same-frame GPU time (1.5 ms) must land in PerfReport::gpu_time: {eager_gpu:?}"
    );
}
