//! The owner half of `perf.start` and `perf.stop` (ADR-0238 §10): a window's agent keeps the
//! frames the window presents between the two and answers a [`PerfReport`] over them.
//!
//! The frames are the window's own telemetry: the [`FrameSnapshot`]s its frame clock records
//! when a sink settles a frame. After each frame the runtime's drive reaches the agent through
//! [`AgentSide::after_frame`](super::AgentSide::after_frame), and each running span takes the
//! snapshots recorded since its cursor; `perf.stop` takes the last ones before it answers. A
//! window an agent serves pays, with no span running, one borrow of its lease table per frame and one
//! of its agent slot at each fact the frame path tells a time line ([`FrameFact`]).
//!
//! # What a span counts
//!
//! A frame is one the window presented. Its frame time is the owner thread's work on it: its
//! segment, from the start of build to the end of paint (freezing the scene
//! included). The submit is not part of it: the instant the telemetry takes after the submit
//! includes the wait for the next vsync where the present blocks (a full `Fifo` swap chain whose
//! host did not wait for room), and no instant separates that wait from the encoding and raster before
//! it. So a frame time is comparable across backends and holds no vsync wait, and raster work,
//! on the owner thread inside the submit or on a raster thread after the hand-off, is not
//! counted; the `submit` phase of a worst frame reports the submit's span, vsync wait included.
//!
//! A window whose motion tracks move while nothing else in it changes draws the scene it shows
//! again at each tick of theirs (ADR-0439 §3), on a raster thread or, with an inline executor,
//! on this one. That is no frame of the owner's: it builds, lays out and paints nothing, so there
//! is no segment to time and nothing here judges it. The report counts these ticks apart, those
//! shown and those passed over, where the host counts them
//! ([`RuntimeHostServices::with_track_ticks`](crate::ui_runtime::RuntimeHostServices::with_track_ticks)).
//!
//! Each frame is judged against the time to the window's next one as the frame is taken, right
//! after it is presented: the refresh period of the display the window is on, or several of them
//! where the host shows a frame for more than one (ADR-0518). A frame whose work exceeds one period missed
//! its present deadline and is dropped; a dropped frame whose work also exceeds
//! `jank_multiplier` periods is janky too, so `janky` counts the hitches among the dropped
//! frames and a budget on `dropped` holds them. A frame taken while the period was unknown
//! leaves both counts unjudged (`None`) for the span. The report's `refresh_period_ms` is the
//! period every frame was judged against, or `None` once frames were judged against different
//! ones (the window moved to another display, the machine began to save energy) or one had none; a
//! span with no frame reports
//! the period at its stop.
//!
//! A span keeps the frame times of its last [`MAX_SAMPLES`] frames, the slowest
//! [`MAX_WORST`] frames at most, and counts every frame: past the cap the oldest time gives way,
//! so the percentiles describe the last [`MAX_SAMPLES`] frames while `frames`, the largest
//! time, `dropped`, `janky` and `worst` cover the whole span. Among frames of equal time the
//! earliest is kept and reported first. A span with no frame reports zero for every percentile.
//!
//! # Input latency
//!
//! Each input a presented frame of the span carried counts once its frame is reported shown
//! (ADR-0347): from its routing to the showing, split into the wait for the frame's start, the
//! frame's build, layout and paint, and the submit to the showing. The report usually comes with
//! a later frame's request: a frame taken before it counts when it arrives
//! ([`UiRuntime::sample_agent_shown`]), and one already shown when taken counts then, so each counts once.
//! A frame shown after `perf.stop` is not counted, nor one no host reports, so a host whose
//! windows report no presentation reports `input_to_present` as `None`. A window whose
//! `WindowCapabilities::reports_presentation` is `Emulated` (X11 under a compositing manager)
//! names the frame's copy for the compositor, one pass before the showing. The last
//! [`MAX_LATENCIES`] inputs are kept, and a span waits on the showing of its last
//! [`MAX_AWAITING_SHOWN`] frames with input.
//!
//! # What a view cost
//!
//! A span also counts what each view built, why and for how long, unless it was asked for no
//! views ([`view_costs`]). It counts from `perf.start` to `perf.stop`, in the frames the window
//! presented and in those it did not: a build is work whether or not a frame shows it.
//!
//! # Whose a span is
//!
//! A span is a hold of the lease the call was asked through (ADR-0421 §1): the lease's
//! [`ObserverHolds`](super::agent_lease::ObserverHolds) keep at most one, so a window keeps at
//! most one span per lease, eight at most with its driver and seven observers. Measuring only
//! reads: one lease's span never refuses another's start, and a development tool that measures
//! beside the driver leaves the driver's span alone. A span goes with its lease, in the owner
//! turn that ends it, so a connection that ends without `perf.stop` leaves nothing behind.
//!
//! # Edges
//!
//! - `perf.start` while the lease's own span runs is refused `invalid_argument`, and the span
//!   keeps its frames.
//! - `perf.stop` through a lease with no span running is refused `invalid_argument`; the other
//!   leases' spans run on.
//! - A window that closes between the two drops its spans with it; `perf.stop` answers `gone`,
//!   as every call on a closed window does.

use flui_foundation::ShortSort as _;
use std::collections::VecDeque;
use std::rc::Rc;

use flui_foundation::{FrameEpoch, PresentationAddress, PresentationId};
use flui_layer::TrackTicks;
use flui_protocol::method;
use flui_protocol::perf::{
    Distribution, FramePhase, FrameSample, Latency, PerfReport, PerfStartParams, PhaseTime,
    TickCount,
};
use flui_protocol::session::{Empty, WindowParams};
use flui_protocol::timeline::{Timeline, TimelineParams};
use flui_scheduler::{FrameId, FrameSnapshot, PresentOutcome};
use web_time::Duration;

mod time_line;
mod view_costs;

use super::UiRuntime;
use super::agent::AgentError;
use super::agent_lease::hold;
use super::agent_serve::{Answer, Serve, ServeContext};
use crate::presentation::PresentationState;
pub(crate) use time_line::FrameFact;
pub(super) use time_line::WindowTimeLine;
use view_costs::ViewCosts;

/// How many frame times a span keeps for its percentiles: a minute at 60 Hz.
pub(super) const MAX_SAMPLES: usize = 3600;

/// The most slowest frames a span reports, whatever `worst` asks for.
pub(super) const MAX_WORST: usize = 64;

/// How many inputs' latencies a span keeps for its percentiles, each four times of eight bytes:
/// 32 KiB.
pub(super) const MAX_LATENCIES: usize = 1024;

/// How many taken frames with input a span waits on for their showing: a report rides a later
/// frame's request, a frame or three behind (ADR-0347), and the oldest gives way to a frame no
/// report will name.
pub(super) const MAX_AWAITING_SHOWN: usize = 16;

/// How many taken frames a span waits on for their GPU timestamp readback (ADR-0388).
const MAX_AWAITING_GPU: usize = 16;

/// How many slowest frames a span reports when `worst` is absent.
const DEFAULT_WORST: usize = 5;

/// The refresh periods of work that make a dropped frame janky when `jank_multiplier` is
/// absent: JankStats' default.
const DEFAULT_JANK_MULTIPLIER: f64 = 2.0;

/// One slow frame, as the report names it.
#[derive(Debug, Clone, Copy)]
pub(super) struct SlowFrame {
    pub(super) frame: u64,
    /// The frame time: the segment's span.
    pub(super) ms: f64,
    pub(super) build_ms: f64,
    pub(super) layout_ms: f64,
    pub(super) paint_ms: f64,
    /// The submit's span, the vsync wait included where the backend's present blocks.
    pub(super) submit_ms: f64,
}

/// The refresh periods a span's frames were judged against so far.
#[derive(Debug, Clone, Copy, PartialEq)]
enum PeriodsSeen {
    /// No frame was taken yet.
    NoFrame,
    /// Every frame was judged against this period.
    Steady(Duration),
    /// Frames were judged against different periods.
    Changed,
    /// A frame was taken while the period was unknown: neither count can be judged.
    Unknown,
}

impl PeriodsSeen {
    /// What is seen once a frame judged against `period` is taken too.
    fn with(self, period: Option<Duration>) -> Self {
        match (self, period) {
            (Self::Unknown, _) | (_, None) => Self::Unknown,
            (Self::NoFrame, Some(period)) => Self::Steady(period),
            (Self::Steady(seen), Some(period)) if seen == period => self,
            (Self::Steady(_) | Self::Changed, Some(_)) => Self::Changed,
        }
    }
}

/// The frames of one lease's span between `perf.start` and `perf.stop`.
#[derive(Debug)]
pub(super) struct PerfSpan {
    /// The last snapshot taken; the next pull starts after it.
    cursor: Option<FrameId>,
    jank_multiplier: f64,
    worst_kept: usize,
    frames: u64,
    /// The frame times of the last [`MAX_SAMPLES`] frames, oldest first, in milliseconds.
    times: VecDeque<f64>,
    largest_ms: f64,
    /// Raster CPU work times (excluding `present`) of the last [`MAX_SAMPLES`] timed frames, in milliseconds.
    raster_times: VecDeque<f64>,
    largest_raster_ms: f64,
    /// GPU execution times (ADR-0388) of the last [`MAX_SAMPLES`] timed frames, in milliseconds.
    gpu_times: VecDeque<f64>,
    largest_gpu_ms: f64,
    /// Presented frames whose GPU timestamp has not landed yet, oldest first, at most [`MAX_AWAITING_GPU`].
    awaiting_gpu: VecDeque<FrameEpoch>,
    /// The slowest frames so far, slowest first and the earliest first among equal times, at
    /// most `worst_kept`.
    slowest: Vec<SlowFrame>,
    dropped: u32,
    janky: u32,
    periods: PeriodsSeen,
    /// The presented frames this span took that carried input, not yet reported shown, oldest
    /// first, at most [`MAX_AWAITING_SHOWN`]: a report names its frame by its epoch.
    awaiting_shown: VecDeque<FrameEpoch>,
    /// The latencies of the last [`MAX_LATENCIES`] inputs counted, oldest first.
    inputs: VecDeque<InputLatency>,
    /// What each view built since the span began; `None` for a span that reports none.
    pub(super) views: Option<ViewCosts>,
    /// The window's time line, for a span that asked for it: the span is one of its holders.
    pub(super) time_line: Option<Rc<WindowTimeLine>>,
    /// The host's count of the ticks of the window's motion tracks as the span began: none for a
    /// window that had no slot yet.
    ticks: TrackTicks,
}

/// One input's latency and its phases, in milliseconds.
#[derive(Debug, Clone, Copy)]
struct InputLatency {
    total: f64,
    input_delay: f64,
    processing: f64,
    presentation_delay: f64,
}

/// The latency of each input `snapshot` carried, once the platform reported it shown. A frame a
/// raster thread presented has its submit stamped when the owner drains its settlement, which can
/// follow the showing: the latency still runs to the showing, and the wait from the submit to it
/// is then 0.
fn input_latencies(snapshot: &FrameSnapshot) -> impl Iterator<Item = InputLatency> + '_ {
    snapshot.shown_at.into_iter().flat_map(move |shown| {
        snapshot.input_epochs.iter().map(move |epoch| InputLatency {
            total: ms(shown.saturating_duration_since(epoch.arrival)),
            input_delay: ms(snapshot
                .segment_start
                .saturating_duration_since(epoch.arrival)),
            processing: ms(snapshot.segment_span()),
            presentation_delay: ms(shown.saturating_duration_since(snapshot.submit_at)),
        })
    })
}

/// `duration` in milliseconds.
fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

impl PerfSpan {
    /// A span keeping `worst_kept` slowest frames, judging jank at `jank_multiplier`
    /// periods, taking the frames recorded after `cursor`.
    pub(super) fn new(cursor: Option<FrameId>, jank_multiplier: f64, worst_kept: usize) -> Self {
        Self {
            cursor,
            jank_multiplier,
            worst_kept,
            frames: 0,
            times: VecDeque::with_capacity(MAX_SAMPLES),
            largest_ms: 0.0,
            raster_times: VecDeque::new(),
            largest_raster_ms: 0.0,
            gpu_times: VecDeque::new(),
            largest_gpu_ms: 0.0,
            awaiting_gpu: VecDeque::new(),
            slowest: Vec::with_capacity(worst_kept),
            dropped: 0,
            janky: 0,
            periods: PeriodsSeen::NoFrame,
            awaiting_shown: VecDeque::new(),
            inputs: VecDeque::with_capacity(MAX_LATENCIES),
            views: None,
            time_line: None,
            ticks: TrackTicks::default(),
        }
    }

    /// Takes the frames `presentation` presented since the cursor, judged against the interval of
    /// its frames now.
    pub(super) fn pull(&mut self, presentation: &PresentationState) {
        let snapshots = presentation.clock().frames_since(self.cursor);
        let Some(last) = snapshots.last() else {
            return;
        };
        self.cursor = Some(last.frame_id);
        let period = presentation.pace.interval();
        for snapshot in snapshots
            .iter()
            .filter(|snapshot| snapshot.present_outcome == PresentOutcome::Presented)
        {
            self.sample(slow_frame(snapshot), period);
            if let Some(raster_us) = snapshot.raster.and_then(|r| r.phases.work_micros()) {
                #[allow(clippy::cast_precision_loss, reason = "microseconds to milliseconds")]
                self.record_raster_ms(raster_us as f64 / 1000.0);
            }
            if let Some(gpu) = snapshot.gpu_time {
                self.record_gpu_ms(ms(gpu));
            } else if snapshot.epoch != FrameEpoch::ZERO {
                if self.awaiting_gpu.len() == MAX_AWAITING_GPU {
                    self.awaiting_gpu.pop_front();
                }
                self.awaiting_gpu.push_back(snapshot.epoch);
            }
            if snapshot.shown_at.is_some() {
                self.count_inputs(snapshot);
            } else if !snapshot.input_epochs.is_empty() && snapshot.epoch != FrameEpoch::ZERO {
                if self.awaiting_shown.len() == MAX_AWAITING_SHOWN {
                    self.awaiting_shown.pop_front();
                }
                self.awaiting_shown.push_back(snapshot.epoch);
            }
        }
    }

    fn record_raster_ms(&mut self, raster_ms: f64) {
        if self.raster_times.len() == MAX_SAMPLES {
            self.raster_times.pop_front();
        }
        self.raster_times.push_back(raster_ms);
        self.largest_raster_ms = self.largest_raster_ms.max(raster_ms);
    }

    fn record_gpu_ms(&mut self, gpu_ms: f64) {
        if self.gpu_times.len() == MAX_SAMPLES {
            self.gpu_times.pop_front();
        }
        self.gpu_times.push_back(gpu_ms);
        self.largest_gpu_ms = self.largest_gpu_ms.max(gpu_ms);
    }

    /// Records the GPU time of `epoch` if this span took its frame before its GPU timestamp landed.
    pub(super) fn gpu_timed(&mut self, epoch: FrameEpoch, took: Duration) {
        if let Some(at) = self
            .awaiting_gpu
            .iter()
            .position(|pending| *pending == epoch)
        {
            self.awaiting_gpu.remove(at);
            self.record_gpu_ms(ms(took));
        }
    }

    /// Counts the inputs of `snapshot`, reported shown after this span took it unshown.
    fn shown(&mut self, snapshot: &FrameSnapshot) {
        if let Some(at) = self
            .awaiting_shown
            .iter()
            .position(|epoch| *epoch == snapshot.epoch)
        {
            self.awaiting_shown.remove(at);
            self.count_inputs(snapshot);
        }
    }

    /// Keeps the latency of each input `snapshot` carried, once it is shown.
    fn count_inputs(&mut self, snapshot: &FrameSnapshot) {
        for latency in input_latencies(snapshot) {
            if self.inputs.len() == MAX_LATENCIES {
                self.inputs.pop_front();
            }
            self.inputs.push_back(latency);
        }
    }

    /// Counts one presented frame, judged against `period` when it is known.
    pub(super) fn sample(&mut self, frame: SlowFrame, period: Option<Duration>) {
        self.frames = self.frames.saturating_add(1);
        if self.times.len() == MAX_SAMPLES {
            self.times.pop_front();
        }
        self.times.push_back(frame.ms);
        self.largest_ms = self.largest_ms.max(frame.ms);
        self.periods = self.periods.with(period);
        if let Some(period) = period.map(ms)
            && frame.ms > period
        {
            self.dropped = self.dropped.saturating_add(1);
            if frame.ms > period * self.jank_multiplier {
                self.janky = self.janky.saturating_add(1);
            }
        }
        // After every kept frame at least as slow, so the earliest of equal times stays.
        let at = self.slowest.partition_point(|kept| kept.ms >= frame.ms);
        if at < self.worst_kept {
            if self.slowest.len() == self.worst_kept {
                self.slowest.pop();
            }
            self.slowest.insert(at, frame);
        }
    }

    /// Whether this span holds a window time line.
    pub(super) fn has_time_line(&self) -> bool {
        self.time_line.is_some()
    }

    /// The report over the span, with `period_now` the interval of the window's frames at the stop.
    pub(super) fn report(&self, period_now: Option<Duration>) -> PerfReport {
        let mut sorted: Vec<f64> = self.times.iter().copied().collect();
        sorted.sort_short_by(f64::total_cmp);
        let mut report = PerfReport::default();
        report.frames = self.frames;
        report.frame_time = Distribution::new(
            percentile(&sorted, 0.50),
            percentile(&sorted, 0.90),
            percentile(&sorted, 0.95),
            percentile(&sorted, 0.99),
            self.largest_ms,
        );
        if !self.raster_times.is_empty() {
            let mut sorted_raster: Vec<f64> = self.raster_times.iter().copied().collect();
            sorted_raster.sort_short_by(f64::total_cmp);
            report.raster_time = Some(Distribution::new(
                percentile(&sorted_raster, 0.50),
                percentile(&sorted_raster, 0.90),
                percentile(&sorted_raster, 0.95),
                percentile(&sorted_raster, 0.99),
                self.largest_raster_ms,
            ));
        }
        if !self.gpu_times.is_empty() {
            let mut sorted_gpu: Vec<f64> = self.gpu_times.iter().copied().collect();
            sorted_gpu.sort_short_by(f64::total_cmp);
            report.gpu_time = Some(Distribution::new(
                percentile(&sorted_gpu, 0.50),
                percentile(&sorted_gpu, 0.90),
                percentile(&sorted_gpu, 0.95),
                percentile(&sorted_gpu, 0.99),
                self.largest_gpu_ms,
            ));
        }
        let (period, judged) = match self.periods {
            PeriodsSeen::NoFrame => (period_now, period_now.is_some()),
            PeriodsSeen::Steady(period) => (Some(period), true),
            PeriodsSeen::Changed => (None, true),
            PeriodsSeen::Unknown => (None, false),
        };
        report.refresh_period_ms = period.map(ms);
        report.dropped = judged.then_some(self.dropped);
        report.janky = judged.then_some(self.janky);
        report.input_to_present = self.input_latency();
        report.worst = self
            .slowest
            .iter()
            .map(frame_sample)
            .collect::<Vec<FrameSample>>();
        if let Some(views) = &self.views {
            report.views = views.report();
        }
        report
    }

    /// The ticks of the window's motion tracks over the span, `now` being the host's count at
    /// its end.
    fn ticks(&self, now: Option<TrackTicks>) -> Option<TickCount> {
        let ticks = now?.since(self.ticks);
        Some(TickCount::new(ticks.shown, ticks.passed_over))
    }
}

impl PerfSpan {
    /// The latency of the inputs kept, or `None` with none.
    fn input_latency(&self) -> Option<Latency> {
        if self.inputs.is_empty() {
            return None;
        }
        let of = |phase: fn(&InputLatency) -> f64| {
            let mut sorted: Vec<f64> = self.inputs.iter().map(phase).collect();
            sorted.sort_short_by(f64::total_cmp);
            Distribution::new(
                percentile(&sorted, 0.50),
                percentile(&sorted, 0.90),
                percentile(&sorted, 0.95),
                percentile(&sorted, 0.99),
                sorted.last().copied().unwrap_or_default(),
            )
        };
        Some(Latency::new(
            of(|input| input.total),
            of(|input| input.input_delay),
            of(|input| input.processing),
            of(|input| input.presentation_delay),
        ))
    }
}

/// The `quantile` of `sorted` times by nearest rank: the smallest time at least that share of
/// them do not exceed. Zero for no times.
pub(super) fn percentile(sorted: &[f64], quantile: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a rank among at most MAX_SAMPLES times, from a quantile in 0..=1"
    )]
    let rank = (quantile * sorted.len() as f64).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}

/// A presented frame's work and phases, in milliseconds.
fn slow_frame(snapshot: &FrameSnapshot) -> SlowFrame {
    SlowFrame {
        frame: snapshot.frame_id.get(),
        ms: ms(snapshot.segment_span()),
        build_ms: ms(snapshot.phase_duration(flui_scheduler::FramePhase::Build)),
        layout_ms: ms(snapshot.phase_duration(flui_scheduler::FramePhase::Layout)),
        paint_ms: ms(snapshot.phase_duration(flui_scheduler::FramePhase::Paint)),
        submit_ms: ms(snapshot.phase_duration(flui_scheduler::FramePhase::Composite)),
    }
}

/// `frame` on the wire, with the four phases the frame clock times.
fn frame_sample(frame: &SlowFrame) -> FrameSample {
    FrameSample::new(frame.frame, frame.ms).phases(vec![
        PhaseTime::new(FramePhase::Build, frame.build_ms),
        PhaseTime::new(FramePhase::Layout, frame.layout_ms),
        PhaseTime::new(FramePhase::Paint, frame.paint_ms),
        PhaseTime::new(FramePhase::Submit, frame.submit_ms),
    ])
}

/// A span from what `presentation` recorded so far, with `params`' options.
fn start_span(
    presentation: &PresentationState,
    params: &PerfStartParams,
) -> Result<PerfSpan, AgentError> {
    let jank_multiplier = params.jank_multiplier.unwrap_or(DEFAULT_JANK_MULTIPLIER);
    if !(jank_multiplier.is_finite() && jank_multiplier >= 1.0) {
        return Err(AgentError::InvalidArgument {
            reason: "jank_multiplier is a finite number of refresh periods, at least 1",
        });
    }
    let worst_kept = params
        .worst
        .map_or(DEFAULT_WORST, |worst| {
            usize::try_from(worst).unwrap_or(MAX_WORST)
        })
        .min(MAX_WORST);
    let cursor = presentation
        .clock()
        .frames_since(None)
        .last()
        .map(|snapshot| snapshot.frame_id);
    let mut span = PerfSpan::new(cursor, jank_multiplier, worst_kept);
    span.views = ViewCosts::start(presentation, params.views);
    if params.timeline == Some(true) {
        span.time_line = WindowTimeLine::join(presentation);
    }
    Ok(span)
}

impl UiRuntime {
    /// The host's count of the ticks of `presentation`'s motion tracks.
    fn track_ticks(&self, presentation: &PresentationState) -> Option<TrackTicks> {
        let address = PresentationAddress {
            ui_runtime_id: self.id(),
            presentation_id: presentation.id(),
        };
        self.track_ticks.as_ref().and_then(|ticks| ticks(address))
    }

    /// Tell the host's raster slot whether `presentation` is keeping frame timings (`keep`)
    /// and drain any ready sets into its time line right now, without waiting for another submit.
    pub(super) fn sync_time_line(&self, presentation: &PresentationState, keep: bool) {
        let Some(sync) = self.time_line_sink.as_ref() else {
            return;
        };
        let address = PresentationAddress {
            ui_runtime_id: self.id(),
            presentation_id: presentation.id(),
        };
        let mut timings = Vec::new();
        let dropped = sync(address, keep, &mut timings);
        if dropped > 0 {
            presentation.tell_time_line(FrameFact::TimingsDropped(dropped));
        }
        for timing in timings {
            presentation.tell_time_line(FrameFact::Timed(timing));
        }
    }

    /// A frame has passed: the span of every lease of every window takes the frames presented
    /// since its last pull.
    pub(super) fn sample_agent_perf(&self) {
        for presentation in self.presentations.iter() {
            Self::with_leases(presentation, |leases| {
                for span in leases.spans_mut() {
                    span.pull(presentation);
                }
            });
        }
    }

    /// A GPU timestamp for `epoch` of `presentation` landed after its frame settled: any span
    /// awaiting that epoch records its GPU time.
    pub(super) fn sample_agent_gpu_time(
        presentation: &PresentationState,
        epoch: FrameEpoch,
        took: Duration,
    ) {
        Self::with_leases(presentation, |leases| {
            for span in leases.spans_mut() {
                span.gpu_timed(epoch, took);
            }
        });
    }

    /// The platform reported `frame` of `presentation` shown: the span of each of its leases
    /// that took the frame counts its inputs.
    pub(super) fn sample_agent_shown(&self, presentation: PresentationId, frame: &FrameSnapshot) {
        let Some(presentation) = self.presentations.get(presentation) else {
            return;
        };
        Self::with_leases(presentation, |leases| {
            for span in leases.spans_mut() {
                span.shown(frame);
            }
        });
    }
}

impl Serve for method::PerfStart {
    type Hold = hold::Span;

    /// Begins keeping the window's presented frames for the call's lease (module docs, "Edges").
    fn serve(
        ctx: &mut ServeContext<'_, Empty, hold::Span>,
        params: PerfStartParams,
    ) -> Answer<Empty> {
        let ticks = ctx.runtime.track_ticks(ctx.state);
        let started = ctx.held.start(|| {
            let mut span = start_span(ctx.state, &params)?;
            span.ticks = ticks.unwrap_or_default();
            Ok(span)
        });
        if started.is_ok() && params.timeline == Some(true) {
            ctx.runtime.sync_time_line(ctx.state, true);
        }
        Answer::Now(started.map(|()| Empty::default()))
    }
}

impl Serve for method::PerfStop {
    type Hold = hold::Span;

    /// Ends the lease's span and reports its frames (module docs).
    fn serve(
        ctx: &mut ServeContext<'_, PerfReport, hold::Span>,
        _: WindowParams,
    ) -> Answer<PerfReport> {
        let mut span = match ctx.held.take() {
            Ok(span) => span,
            Err(error) => return Answer::Now(Err(error)),
        };
        span.pull(ctx.state);
        let mut report = span.report(ctx.state.pace.interval());
        report.track_ticks = span.ticks(ctx.runtime.track_ticks(ctx.state));
        let had_time_line = span.time_line.is_some();
        drop(span);
        if had_time_line {
            ctx.runtime
                .sync_time_line(ctx.state, ctx.state.times_frames());
        }
        Answer::Now(Ok(report))
    }
}

impl Serve for method::PerfRead {
    type Hold = hold::Span;

    /// Answers a journal of the time line the lease's span asked for (ADR-0603 §4). The span
    /// runs on: a read takes nothing from it, so one asked twice answers the same.
    fn serve(
        ctx: &mut ServeContext<'_, Timeline, hold::Span>,
        params: TimelineParams,
    ) -> Answer<Timeline> {
        if params.journal == flui_protocol::timeline::TimelineJournal::Frames
            && ctx.held.time_line().is_ok()
        {
            ctx.runtime.sync_time_line(ctx.state, true);
        }
        Answer::Now(
            ctx.held
                .time_line()
                .map(|time_line| time_line.read(ctx.state, &params)),
        )
    }
}
