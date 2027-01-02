//! The one sink of the tests that drive a UI runtime's frames.

use std::collections::VecDeque;
use std::num::NonZeroUsize;

use flui_foundation::{
    DebugOverlays, FrameEpoch, FrameTiming, GpuFault, GpuFrameTime, RasterCounters,
};
use flui_layer::{ScenePublication, SceneVersion, SceneVersionId, TrackCadence, TrackTime};

use crate::sink::{FrameSink, SubmitVerdict, TracksDrawn};

/// The scripted submit behavior a [`ScriptedSink`] carries: zero-based call
/// index and submitted scene in, the verdict out.
type SubmitScript = Box<dyn FnMut(u32, &ScenePublication) -> SubmitVerdict>;
type GpuTimes = Box<dyn FnMut(&[FrameEpoch], &mut Vec<GpuFrameTime>)>;
type FrameTimings = Box<dyn FnMut(&[FrameEpoch], &mut Vec<FrameTiming>)>;
type Counters = Box<dyn FnMut(&[FrameEpoch]) -> RasterCounters>;

/// Closure-configurable [`FrameSink`] double: the headless sink a UI runtime's
/// frame transaction is tested against.
///
/// It scripts [`SubmitVerdict`]s, the UI runtime-side classification every host
/// sink produces, so a test pins the UI runtime's handling of each verdict. How a
/// host maps its own backend outcomes onto verdicts is that host's test.
///
/// Construct through [`always_presents`], [`always`], [`answering`], [`single_shot`],
/// [`fails_once_then_presents`], or, for a behavior none of those name,
/// the general [`new`] with an explicit script. The surface is `(800, 600)`
/// unless overridden with [`with_size`]. A script answers every frame it is handed: the sink
/// holds any number unsettled unless [`holding`] names its depth, as a test of the in-flight
/// gate does (ADR-0305 §5).
///
/// What a raster side tells of a frame besides its verdict is scripted apart: [`with_gpu_times`],
/// [`with_frame_timings`], [`with_raster_counters`], the field `gpu_fault` and the field `tracks`.
/// Left out, each is the answer of a sink that has no raster side.
///
/// [`always_presents`]: ScriptedSink::always_presents
/// [`always`]: ScriptedSink::always
/// [`answering`]: ScriptedSink::answering
/// [`single_shot`]: ScriptedSink::single_shot
/// [`fails_once_then_presents`]: ScriptedSink::fails_once_then_presents
/// [`new`]: ScriptedSink::new
/// [`with_size`]: ScriptedSink::with_size
/// [`holding`]: ScriptedSink::holding
/// [`with_gpu_times`]: ScriptedSink::with_gpu_times
/// [`with_frame_timings`]: ScriptedSink::with_frame_timings
/// [`with_raster_counters`]: ScriptedSink::with_raster_counters
pub struct ScriptedSink {
    /// Invoked with the zero-based index of the current call (the counter's
    /// value before this call), so a script can vary by call without keeping
    /// its own state.
    script: SubmitScript,
    /// What the next submits return, ahead of the script.
    next: VecDeque<SubmitVerdict>,
    gpu_times: Option<GpuTimes>,
    frame_timings: Option<FrameTimings>,
    raster_counters: Option<Counters>,
    /// How many times `submit` ran: the "did the scene actually leave the
    /// UI runtime" oracle most tests assert on.
    pub submit_calls: u32,
    /// The epoch each submit was handed, in order.
    pub epochs: Vec<FrameEpoch>,
    /// The version of the scene each submit was handed, in order.
    pub scenes: Vec<SceneVersionId>,
    /// The cadence each submit was handed, in order.
    pub cadences: Vec<Option<TrackCadence>>,
    /// What `set_debug_overlays` was told, in order.
    pub overlays: Vec<DebugOverlays>,
    /// What `keep_frame_timings` was told, in order.
    pub keeps_timings: Vec<bool>,
    /// What the GPU refuses of each frame.
    pub gpu_fault: Option<GpuFault>,
    /// What each `draw_tracks` answers.
    pub tracks: TracksDrawn,
    /// The version the last submit was handed, where `keeping_scene` asked for it.
    pub scene: Option<SceneVersion>,
    keeps_scene: bool,
    /// What `surface_size` reports.
    pub size: (u32, u32),
    /// What `in_flight_limit` reports.
    limit: NonZeroUsize,
}

impl std::fmt::Debug for ScriptedSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScriptedSink")
            .field("submit_calls", &self.submit_calls)
            .field("epochs", &self.epochs)
            .field("size", &self.size)
            .field("limit", &self.limit)
            .finish_non_exhaustive()
    }
}

impl ScriptedSink {
    /// A sink whose `submit` runs the given script, with the call's index and
    /// the publication it was handed.
    pub fn new(script: impl FnMut(u32, &ScenePublication) -> SubmitVerdict + 'static) -> Self {
        Self {
            script: Box::new(script),
            next: VecDeque::new(),
            gpu_times: None,
            frame_timings: None,
            raster_counters: None,
            submit_calls: 0,
            epochs: Vec::new(),
            scenes: Vec::new(),
            cadences: Vec::new(),
            overlays: Vec::new(),
            keeps_timings: Vec::new(),
            gpu_fault: None,
            tracks: TracksDrawn::OnCadence,
            scene: None,
            keeps_scene: false,
            size: (800, 600),
            limit: NonZeroUsize::MAX,
        }
    }

    /// Every submit presents.
    #[must_use]
    pub fn always_presents() -> Self {
        Self::always(SubmitVerdict::Presented)
    }

    /// Every submit returns `verdict`.
    #[must_use]
    pub fn always(verdict: SubmitVerdict) -> Self {
        Self::new(move |_, _| verdict)
    }

    /// Each submit returns the next of `verdicts`, and presents once they ran out.
    #[must_use]
    pub fn answering(verdicts: impl IntoIterator<Item = SubmitVerdict>) -> Self {
        let mut sink = Self::always_presents();
        sink.answer_next(verdicts);
        sink
    }

    /// The next submits return `verdicts`, one each, and the script goes on after them.
    pub fn answer_next(&mut self, verdicts: impl IntoIterator<Item = SubmitVerdict>) {
        self.next.extend(verdicts);
    }

    /// From now on every submit returns `verdict`, in place of the script.
    pub fn answer_from_now(&mut self, verdict: SubmitVerdict) {
        self.next.clear();
        self.script = Box::new(move |_, _| verdict);
    }

    /// Exactly one submit is allowed; it returns `verdict`.
    ///
    /// A second submit panics: single-frame tests script one outcome and
    /// rely on the panic to catch a frame that unexpectedly leaves the UI runtime
    /// twice.
    #[must_use]
    pub fn single_shot(verdict: SubmitVerdict) -> Self {
        let mut verdict = Some(verdict);
        Self::new(move |_, _| {
            verdict
                .take()
                .expect("submit called more than once in a single-frame test")
        })
    }

    /// The first submit returns `verdict`; every submit after presents: the
    /// shape a transient submit failure followed by a genuine retry produces.
    #[must_use]
    pub fn fails_once_then_presents(verdict: SubmitVerdict) -> Self {
        Self::answering([verdict])
    }

    /// Override the reported surface size (default `(800, 600)`).
    #[must_use]
    pub fn with_size(mut self, width: u32, height: u32) -> Self {
        self.size = (width, height);
        self
    }

    /// Hold at most `limit` frames of a presentation unsettled, as a threaded raster side holds
    /// two: the runtime produces no frame for a presentation that has this many pending.
    #[must_use]
    pub fn holding(mut self, limit: NonZeroUsize) -> Self {
        self.limit = limit;
        self
    }

    /// Keep the last version submitted in `scene`, for a test that reads what was painted. Apart,
    /// since an owner that is not the only holder of a version copies what it would have reused.
    #[must_use]
    pub fn keeping_scene(mut self) -> Self {
        self.keeps_scene = true;
        self
    }

    /// Answer [`FrameSink::take_gpu_times`] with what `times` moves out, given the epochs
    /// submitted so far.
    #[must_use]
    pub fn with_gpu_times(
        mut self,
        times: impl FnMut(&[FrameEpoch], &mut Vec<GpuFrameTime>) + 'static,
    ) -> Self {
        self.gpu_times = Some(Box::new(times));
        self
    }

    /// Answer [`FrameSink::take_frame_timings`] with what `timings` moves out, given the epochs
    /// submitted so far.
    #[must_use]
    pub fn with_frame_timings(
        mut self,
        timings: impl FnMut(&[FrameEpoch], &mut Vec<FrameTiming>) + 'static,
    ) -> Self {
        self.frame_timings = Some(Box::new(timings));
        self
    }

    /// Count each frame's raster as `counters` says, given the epochs submitted so far.
    #[must_use]
    pub fn with_raster_counters(
        mut self,
        counters: impl FnMut(&[FrameEpoch]) -> RasterCounters + 'static,
    ) -> Self {
        self.raster_counters = Some(Box::new(counters));
        self
    }
}

impl FrameSink for ScriptedSink {
    fn surface_size(&mut self) -> (u32, u32) {
        self.size
    }

    fn in_flight_limit(&mut self) -> NonZeroUsize {
        self.limit
    }

    fn set_debug_overlays(&mut self, overlays: DebugOverlays) {
        self.overlays.push(overlays);
    }

    fn submit(&mut self, epoch: FrameEpoch, publication: ScenePublication) -> SubmitVerdict {
        let call_index = self.submit_calls;
        self.submit_calls += 1;
        self.epochs.push(epoch);
        self.scenes.push(publication.scene.id());
        self.cadences.push(publication.cadence);
        if self.keeps_scene {
            self.scene = Some(publication.scene.clone());
        }
        match self.next.pop_front() {
            Some(verdict) => verdict,
            None => (self.script)(call_index, &publication),
        }
    }

    fn draw_tracks(&mut self, _: TrackTime) -> TracksDrawn {
        self.tracks
    }

    fn take_gpu_times(&mut self, into: &mut Vec<GpuFrameTime>) {
        if let Some(times) = &mut self.gpu_times {
            times(&self.epochs, into);
        }
    }

    fn keep_frame_timings(&mut self, keep: bool) {
        self.keeps_timings.push(keep);
    }

    fn take_frame_timings(&mut self, into: &mut Vec<FrameTiming>) -> u64 {
        if let Some(timings) = &mut self.frame_timings {
            timings(&self.epochs, into);
        }
        0
    }

    fn take_raster_counters(&mut self) -> Option<RasterCounters> {
        let counters = self.raster_counters.as_mut()?;
        Some(counters(&self.epochs))
    }

    fn take_gpu_fault(&mut self) -> Option<GpuFault> {
        self.gpu_fault
    }
}
