//! A raster backend that answers as a test scripts it, and records every call it gets.

use std::{collections::VecDeque, sync::Arc, time::Duration};

use flui_foundation::{
    ManualClock,
    geometry::DeviceSize,
    memory::MemoryPressureLevel,
    panic::{CaughtPanic, catch},
    sync::CrossThreadMutex,
};
use flui_layer::{DamageRegion, Scene, TextureUpdates};
use flui_painting::paint::TextureId;
use flui_platform::{DisplayColor, SubpixelOrder};

use crate::{
    FrameLatency, PendingSurface,
    device::{DeviceRequestId, DeviceWaker},
    error::{DeviceRequestRefusal, Error, Result},
    executor::{
        FontReset, PresentOutcome, RasterBackend, RedrawOwed, ScopeEvent, SlotConfig,
        SlotFrameWaker, SlotId, SlotTarget,
    },
};

/// What a [`ScriptedSlots`] backend does on its next call of one kind.
#[derive(Debug)]
#[non_exhaustive]
pub enum ScriptedAnswer {
    /// Return this disposition (a render) or succeed (any other call).
    Answer(PresentOutcome),
    /// Return this error.
    Fail(Error),
    /// Panic.
    Panic,
    /// Panic after the frame's work raised this GPU fault, which the backend
    /// answers to [`RasterBackend::take_unwound_fault`] once (a render or a
    /// lent render).
    PanicAfterFault(flui_foundation::GpuFault),
}

/// The target an attach named, as a [`SlotCall`] records it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum AttachedTarget {
    /// A window's surface.
    Window,
    /// An offscreen texture of this size and format.
    Offscreen(DeviceSize, wgpu::TextureFormat),
    /// A standing image, of the size and format it was attached at.
    Standing(DeviceSize, wgpu::TextureFormat),
}

/// One call the executor made on a [`ScriptedSlots`] backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SlotCall {
    /// `attach`.
    Attach(SlotId, AttachedTarget),
    /// `resize`.
    Resize(SlotId, DeviceSize),
    /// `release`.
    Release(SlotId),
    /// `restore`.
    Restore(SlotId),
    /// `set_display_color`.
    DisplayColor(SlotId, DisplayColor),
    /// `set_subpixels`.
    Subpixels(SlotId, Option<SubpixelOrder>),
    /// `set_frame_latency`.
    FrameLatency(SlotId, FrameLatency),
    /// `set_swap_mode`.
    SwapMode(SlotId, flui_foundation::SwapMode),
    /// `set_debug_overlays`.
    DebugOverlays(SlotId, flui_foundation::DebugOverlays),
    /// `apply_textures`; [`ScriptedSlots::textures`] holds what it applied.
    Textures(SlotId),
    /// `render`, with the damage it was asked to repaint.
    Render(SlotId, DamageRegion),
    /// `render_immediate`, with its font reset policy; answered from the same script
    /// as `render`.
    Immediate(SlotId, FontReset),
    /// `frame_not_presented`: a frame settled without a present.
    NotPresented(SlotId, flui_platform::SettledFrames),
    /// `tick_not_presented`.
    TickNotPresented(SlotId),
    /// `detach`.
    Detach(SlotId),
    /// `reclaim`.
    Reclaim(MemoryPressureLevel),
    /// `reclaim_transient`.
    ReclaimTransient,
    /// `install_requested_device` of an answered request: one device
    /// rebuild.
    RebuildDevice,
    /// `adopt_device`; answered from the same script as a rebuild,
    /// where a failure is ignored, since adoption cannot fail.
    AdoptDevice,
    /// `apply_late_fault`: an asynchronous error scope answered with a GPU
    /// fault after its frame settled (ADR-0460 §1).
    LateFault(SlotId, flui_foundation::GpuFault),
    /// `keep_next_image`: the next frame must draw in full into the retained
    /// image (ADR-0472 §2).
    KeepNextImage(SlotId),
    /// `start_snapshot`: a ticketed snapshot copy was requested (ADR-0472 §1).
    Snapshot(
        SlotId,
        crate::executor::SnapshotTicket,
        Option<flui_foundation::geometry::DeviceRect>,
    ),
}

/// How [`ScriptedSlots`] answers the next `start_snapshot` call (ADR-0472).
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum ScriptedSnapshot {
    /// Answer immediately with `answer` (pixels or any `SnapshotRefusal`).
    Immediate(crate::executor::SnapshotAnswer),
    /// Hold the snapshot pending until
    /// [`ScriptedSlots::complete_pending_snapshot`] resolves it or
    /// `SNAPSHOT_MAP_DEADLINE` elapses.
    Pending,
    /// Hold the snapshot pending and drop its waker, simulating wgpu dropping
    /// a `map_async` callback during `Surface::configure` so it times out at
    /// `SNAPSHOT_MAP_DEADLINE`.
    DropCallback,
}

struct PendingScriptedSnapshot {
    slot: SlotId,
    ticket: crate::executor::SnapshotTicket,
    submitted_at: web_time::Instant,
    wake: Option<crate::executor::SnapshotWaker>,
    ready: Option<crate::executor::SnapshotAnswer>,
}

/// The texture ids one `apply_textures` call on a [`ScriptedSlots`] backend
/// was given.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct AppliedTextures {
    /// The slot the updates were for.
    pub slot: SlotId,
    /// The textures that received a frame, in the order given, then those
    /// that received a surface.
    pub frames: Vec<TextureId>,
    /// The textures retired, in the order given.
    pub retired: Vec<TextureId>,
}

/// What a probe the owner starts for a given-up device answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ScriptedProbe {
    /// A device on wgpu's no-op backend.
    Device,
    /// Adapters that present to no window, on the last backend asked.
    Adapters,
    /// No backend gives a device.
    Nothing,
    /// The worker panics.
    Panic,
}

/// One probe of a script, for its worker: it waits for the test where the
/// script holds it, then answers.
#[derive(Debug)]
#[cfg_attr(
    target_arch = "wasm32",
    expect(dead_code, reason = "no worker answers a probe on the web")
)]
pub struct ProbeScript {
    answer: ScriptedProbe,
    held: Option<std::sync::mpsc::Receiver<()>>,
}

/// Holds one scripted probe on its worker, as a driver that hangs does, until
/// it is dropped.
#[derive(Debug)]
pub struct HeldProbe(
    #[expect(dead_code, reason = "its drop is the release")] std::sync::mpsc::Sender<()>,
);

#[cfg(not(target_arch = "wasm32"))]
impl ProbeScript {
    /// Wait while the test holds the probe, and answer.
    ///
    /// # Errors
    /// [`Error::NoSupportedGpu`] for [`ScriptedProbe::Nothing`].
    ///
    /// # Panics
    /// For [`ScriptedProbe::Panic`].
    pub fn answer(self) -> Result<crate::device::DriverAnswer> {
        if let Some(held) = self.held {
            // Released by the holder's drop: nothing is ever sent.
            let _released = held.recv();
        }
        let display = || Arc::new(super::FakeDisplay);
        match self.answer {
            ScriptedProbe::Device => Ok(super::noop_driver_device(display())),
            ScriptedProbe::Adapters => Ok(super::noop_driver_adapters(display())),
            ScriptedProbe::Nothing => Err(Error::NoSupportedGpu { tried: Vec::new() }),
            ScriptedProbe::Panic => panic!("the scripted probe panicked"),
        }
    }
}

#[derive(Default)]
struct Script {
    calls: Vec<SlotCall>,
    /// The stamp of each frame rendered, in order.
    rendered_frames: Vec<flui_foundation::FrameStamp>,
    /// The time each render sampled its scene's tracks at, in order.
    sampled: Vec<(SlotId, flui_layer::TrackTime)>,
    attaches: VecDeque<ScriptedAnswer>,
    resizes: VecDeque<ScriptedAnswer>,
    releases: VecDeque<ScriptedAnswer>,
    restores: VecDeque<ScriptedAnswer>,
    renders: VecDeque<ScriptedAnswer>,
    debug_overlay_answers: VecDeque<ScriptedAnswer>,
    texture_answers: VecDeque<ScriptedAnswer>,
    textures: Vec<AppliedTextures>,
    /// The newest image of each texture each slot was given, until it
    /// retires or the slot detaches.
    kept: Vec<(SlotId, TextureId, flui_painting::paint::Image)>,
    rebuilds: VecDeque<ScriptedAnswer>,
    reclaims: VecDeque<ScriptedAnswer>,
    detaches: VecDeque<ScriptedAnswer>,
    /// The slots the next successful rebuild cannot present to.
    rebuild_refusals: Vec<(SlotId, Error)>,
    device_lost: bool,
    /// What `device_report` answers while the device renders.
    device_report: Option<crate::device::DeviceReport>,
    lose_in_next_render: bool,
    no_device_requests: bool,
    /// The interval each `tick_has_room` named, in order.
    tick_asks: Vec<std::time::Duration>,
    /// What answers `tick_has_room`; every tick has room without it.
    tick_room: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    /// GPU times each slot hands out, oldest first; `None` panics when
    /// taken.
    gpu_times: VecDeque<(SlotId, Option<crate::executor::GpuFrameTime>)>,
    timings: VecDeque<(SlotId, flui_foundation::FrameTiming)>,
    /// Whether device requests wait for [`ScriptedSlots::answer_device_request`].
    hold_device_requests: bool,
    /// The device requests still asking, oldest first, with their wakes.
    held_requests: VecDeque<(DeviceRequestId, DeviceWaker)>,
    /// The device requests answered and not yet installed.
    answered_requests: Vec<DeviceRequestId>,
    /// What the owner's next probes answer; a device without it.
    probe_answers: VecDeque<ScriptedProbe>,
    /// What holds the owner's next probes.
    probe_holds: VecDeque<std::sync::mpsc::Receiver<()>>,
    /// The owner's probes run so far.
    probes: usize,
    /// The clock each rebuild advances, and by how much.
    rebuild_takes: Option<(ManualClock, Duration)>,
    /// What the next render waits on before it answers.
    render_hold: Option<HeldCall>,
    /// How many of the next renders take how long.
    slow_renders: (usize, Duration),
    /// What the next resize waits on before it answers.
    resize_hold: Option<HeldCall>,
    /// The hold of the next memory budget ([`ScriptedSlots::hold_next_memory_budget`]).
    budget_hold: Option<HeldCall>,
    /// What each presented render reports as its raster counters.
    counters: Option<crate::frame::protocol::RasterCounters>,
    /// The fault the last render that panicked raised before it unwound.
    unwound_fault: Option<flui_foundation::GpuFault>,
    /// Whether the next `lose_device` panics.
    lose_device_panics: bool,
    /// Whether the next `tick_not_presented` panics.
    tick_end_panics: bool,
    /// Whether the next `take_unwound_fault` panics.
    take_unwound_fault_panics: bool,
    /// The configuration each attach was given, oldest first.
    attach_configs: Vec<(SlotId, SlotConfig)>,
    /// The explicit memory budgets applied to the backend, oldest first.
    memory_budgets: Vec<Option<u64>>,
    /// What `present_grant` answers for every slot.
    present_grant: Option<flui_foundation::PresentGrant>,
    /// What the next calls of `owes_redraw` answer, oldest first.
    owes_redraw: VecDeque<Option<RedrawOwed>>,
    /// Whether the next `owes_redraw` panics.
    panic_in_owes_redraw: bool,
    /// The panic the last render left an entry out for, not taken yet.
    left_out_panic: Option<&'static str>,
    /// Whether the next `present_grant` panics.
    panic_in_present_grant: bool,
    /// Fragment programs currently registered on the backend, in order.
    registered_programs: Vec<crate::ProgramDraws>,
    /// Whether presented renders leave asynchronous WebGPU-style error scopes
    /// pending until [`ScriptedSlots::answer_error_scopes`].
    async_error_scopes: bool,
    /// Active per-slot asynchronous error-scope records for the current device.
    scope_answers: Vec<(SlotId, Arc<crate::device::error_scopes::ScopeAnswers>)>,
    /// In-flight scoped draws `(slot, epoch, draw_id, remaining, answers)` in
    /// render order, kept across detach and device rebuild so tests can resolve
    /// stale promises against closed records too.
    scope_draws: VecDeque<(
        SlotId,
        flui_foundation::FrameEpoch,
        u64,
        u8,
        Arc<crate::device::error_scopes::ScopeAnswers>,
    )>,
    /// Scripted snapshot dispositions, oldest first.
    snapshots: VecDeque<ScriptedSnapshot>,
    /// Pending scripted snapshot maps awaiting completion or timeout.
    pending_snapshots: Vec<PendingScriptedSnapshot>,
    /// Last presented frame stamp per slot, cleared on resize, release,
    /// restore, or detach.
    last_presented_stamp: Vec<(SlotId, flui_foundation::FrameStamp)>,
    /// Whether `keep_next_image` was requested for a slot.
    keep_image_slots: Vec<SlotId>,
}

/// The two ends a held call waits on: it tells the test it began, then
/// waits for the release.
struct HeldCall {
    began: std::sync::mpsc::Sender<()>,
    release: std::sync::mpsc::Receiver<()>,
}

impl Script {
    /// How long the next render takes, by [`ScriptedSlots::slow_next_renders`].
    fn next_render_takes(&mut self) -> Duration {
        let (renders, time) = &mut self.slow_renders;
        if *renders == 0 {
            return Duration::ZERO;
        }
        *renders -= 1;
        *time
    }
}

/// The two ends of a held call: the backend's and the test's.
fn hold_call() -> (HeldCall, CallHold) {
    let (release, held) = std::sync::mpsc::channel();
    let (began, started) = std::sync::mpsc::channel();
    (
        HeldCall {
            began,
            release: held,
        },
        CallHold {
            _release: release,
            started,
        },
    )
}

/// Wait out `hold`, if the call was held.
fn wait_out(hold: Option<HeldCall>) {
    if let Some(HeldCall { began, release }) = hold {
        // A test that stopped watching does not hold the call up.
        let _told = began.send(());
        // Released or dropped: either way the call goes on.
        let _released = release.recv();
    }
}

/// A call a [`ScriptedSlots`] backend holds (a render, a resize or a memory budget): it
/// answers once this is released or dropped, so a raster thread stands for
/// one that does not answer.
#[derive(Debug)]
pub struct CallHold {
    _release: std::sync::mpsc::Sender<()>,
    started: std::sync::mpsc::Receiver<()>,
}

impl CallHold {
    /// Whether the held call began within `timeout`.
    #[must_use]
    pub fn has_begun_within(&self, timeout: Duration) -> bool {
        self.started.recv_timeout(timeout).is_ok()
    }

    /// Let the held call answer.
    pub fn release(self) {}
}

/// A [`RasterBackend`] with no GPU: it logs every call and answers from a
/// script, presenting and succeeding once the script is spent.
///
/// Clones share one script, so a test keeps a clone after handing one to the
/// executor, on the owner's thread or a raster thread.
#[derive(Clone, Default)]
pub struct ScriptedSlots {
    script: Arc<CrossThreadMutex<Script>>,
}

impl std::fmt::Debug for ScriptedSlots {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScriptedSlots")
            .field("calls", &self.script.lock().calls.len())
            .finish_non_exhaustive()
    }
}

impl ScriptedSlots {
    /// A backend whose every call succeeds and whose every render presents.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Hold the next resize until the answer is released or dropped.
    #[must_use = "dropping the hold releases the resize at once"]
    pub fn hold_next_resize(&self) -> CallHold {
        let (held, hold) = hold_call();
        self.script.lock().resize_hold = Some(held);
        hold
    }

    /// Hold the next render until the answer is released or dropped.
    #[must_use = "dropping the hold releases the render at once"]
    pub fn hold_next_render(&self) -> CallHold {
        let (held, hold) = hold_call();
        self.script.lock().render_hold = Some(held);
        hold
    }

    /// Hold the next memory budget until the answer is released or dropped.
    #[must_use = "dropping the hold releases the call at once"]
    pub fn hold_next_memory_budget(&self) -> CallHold {
        let (held, hold) = hold_call();
        self.script.lock().budget_hold = Some(held);
        hold
    }

    /// Have each of the next `renders` renders take `time`, as a frame that
    /// builds its pipelines does.
    pub fn slow_next_renders(&self, renders: usize, time: Duration) {
        self.script.lock().slow_renders = (renders, time);
    }

    /// Answer the next unanswered render with `answer`.
    pub fn script_render(&self, answer: ScriptedAnswer) {
        self.script.lock().renders.push_back(answer);
    }

    /// Answer the next unanswered attach with `answer`.
    pub fn script_attach(&self, answer: ScriptedAnswer) {
        self.script.lock().attaches.push_back(answer);
    }

    /// Answer the next unanswered resize with `answer`.
    pub fn script_resize(&self, answer: ScriptedAnswer) {
        self.script.lock().resizes.push_back(answer);
    }

    /// Answer the next unanswered release with `answer`, of which only a panic
    /// shows: a release has no error to give.
    pub fn script_release(&self, answer: ScriptedAnswer) {
        self.script.lock().releases.push_back(answer);
    }

    /// Answer the next unanswered restore with `answer`.
    pub fn script_restore(&self, answer: ScriptedAnswer) {
        self.script.lock().restores.push_back(answer);
    }

    /// Answer the next unanswered `apply_textures` with `answer`.
    pub fn script_textures(&self, answer: ScriptedAnswer) {
        self.script.lock().texture_answers.push_back(answer);
    }

    /// Answer the next unanswered `set_debug_overlays` with `answer`.
    pub fn script_debug_overlays(&self, answer: ScriptedAnswer) {
        self.script.lock().debug_overlay_answers.push_back(answer);
    }

    /// Answer the next unanswered `start_snapshot` with `answer` (ADR-0472).
    pub fn script_snapshot(&self, answer: ScriptedSnapshot) {
        self.script.lock().snapshots.push_back(answer);
    }

    /// Complete a pending scripted snapshot for `ticket` with `answer` and
    /// ring its `SnapshotWaker` so an idle executor wakes and delivers it.
    /// Returns `true` if `ticket` was pending.
    #[must_use]
    pub fn complete_pending_snapshot(
        &self,
        ticket: crate::executor::SnapshotTicket,
        answer: crate::executor::SnapshotAnswer,
    ) -> bool {
        let wake = {
            let mut script = self.script.lock();
            let found = script
                .pending_snapshots
                .iter_mut()
                .find(|entry| entry.ticket == ticket)
                .map(|entry| {
                    entry.ready = Some(answer);
                    entry.wake.take()
                });
            drop(script);
            let Some(wake) = found else {
                return false;
            };
            wake
        };
        if let Some(wake) = wake {
            wake.wake();
        }
        true
    }

    /// Number of scripted snapshot maps currently pending.
    #[must_use]
    pub fn pending_snapshot_count(&self) -> usize {
        self.script.lock().pending_snapshots.len()
    }

    /// The texture updates applied so far, oldest first.
    #[must_use]
    pub fn textures(&self) -> Vec<AppliedTextures> {
        self.script.lock().textures.clone()
    }

    /// The explicit memory budgets applied to the backend so far, oldest first.
    #[must_use]
    pub fn memory_budgets(&self) -> Vec<Option<u64>> {
        self.script.lock().memory_budgets.clone()
    }

    /// Lose the device: every render fails
    /// [`Error::DeviceLost`] until a rebuild succeeds.
    pub fn lose_device(&self) {
        self.script.lock().device_lost = true;
    }

    /// Lose the device inside the next render, which fails
    /// [`Error::DeviceLost`], as wgpu's device-lost callback can fire
    /// while a frame records.
    pub fn lose_device_in_next_render(&self) {
        self.script.lock().lose_in_next_render = true;
    }

    /// Panic in the next [`RasterBackend::lose_device`], before the device
    /// is marked lost.
    pub fn panic_in_next_lose_device(&self) {
        self.script.lock().lose_device_panics = true;
    }

    /// Panic in the next [`RasterBackend::tick_not_presented`].
    pub fn panic_in_next_tick_end(&self) {
        self.script.lock().tick_end_panics = true;
    }

    /// Panic in the next [`RasterBackend::take_unwound_fault`], before the
    /// fault is taken.
    pub fn panic_in_next_take_unwound_fault(&self) {
        self.script.lock().take_unwound_fault_panics = true;
    }

    /// Answer `report` from [`RasterBackend::device_report`] while the device
    /// renders, and nothing while it is lost; the executor reads it again
    /// when the device's health moves or another device is installed.
    pub fn report_device(&self, report: Option<crate::device::DeviceReport>) {
        self.script.lock().device_report = report;
    }

    /// Make the owner's next probe for a given-up device answer `answer`, after
    /// those scripted before it.
    pub fn script_probe(&self, answer: ScriptedProbe) {
        self.script.lock().probe_answers.push_back(answer);
    }

    /// Hold the owner's next probe on its worker until the value answered is
    /// dropped.
    #[must_use]
    pub fn hold_next_probe(&self) -> HeldProbe {
        let (holder, held) = std::sync::mpsc::channel();
        self.script.lock().probe_holds.push_back(held);
        HeldProbe(holder)
    }

    /// Count a probe the owner starts for a given-up device, and hand out what
    /// its worker answers.
    #[must_use]
    pub fn probe(&self) -> ProbeScript {
        let mut script = self.script.lock();
        script.probes += 1;
        ProbeScript {
            answer: script
                .probe_answers
                .pop_front()
                .unwrap_or(ScriptedProbe::Device),
            held: script.probe_holds.pop_front(),
        }
    }

    /// The owner's probes for a retried device run so far.
    #[must_use]
    pub fn probes(&self) -> usize {
        self.script.lock().probes
    }

    /// Hand out `gpu` as the GPU time of `slot`'s frame `epoch`, as a GPU
    /// context does once it read the frame's timestamps back (ADR-0388).
    pub fn push_gpu_time(
        &self,
        slot: SlotId,
        epoch: flui_foundation::FrameEpoch,
        gpu: std::time::Duration,
    ) {
        self.script
            .lock()
            .gpu_times
            .push_back((slot, Some(crate::executor::GpuFrameTime::new(epoch, gpu))));
    }

    /// Hand out `timing` as a frame time-line set for `slot` (ADR-0603 §3).
    pub fn push_timing(&self, slot: SlotId, timing: flui_foundation::FrameTiming) {
        self.script.lock().timings.push_back((slot, timing));
    }

    /// Report `counters` as the raster counters of every frame presented
    /// from now on, or none, as a GPU context does for the frames it draws.
    pub fn report_counters(&self, counters: Option<flui_foundation::RasterCounters>) {
        self.script.lock().counters = counters;
    }

    /// Panic when `slot`'s next GPU time is taken, after the times handed
    /// out before it.
    pub fn panic_taking_gpu_time(&self, slot: SlotId) {
        self.script.lock().gpu_times.push_back((slot, None));
    }

    /// Answer that no device request can be answered where the executor
    /// runs, as the web's context does.
    pub fn disallow_device_requests(&self) {
        self.script.lock().no_device_requests = true;
    }

    /// Answer whether a tick of a slot's tracks has room with `room`, called on
    /// the thread that renders; without one every tick has.
    pub fn answer_tick_room_with(&self, room: impl Fn() -> bool + Send + Sync + 'static) {
        self.script.lock().tick_room = Some(Arc::new(room));
    }

    /// The interval of the ticks each question about their room named, in order.
    #[must_use]
    pub fn tick_asks(&self) -> Vec<std::time::Duration> {
        self.script.lock().tick_asks.clone()
    }

    /// Undo [`disallow_device_requests`](Self::disallow_device_requests): device
    /// requests can be answered where the executor runs again, as a driver
    /// that came back does.
    pub fn allow_device_requests(&self) {
        self.script.lock().no_device_requests = false;
    }

    /// Hold every device request from now on until
    /// [`answer_device_request`](Self::answer_device_request), as a worker
    /// whose driver has not answered yet. Without it a request answers at
    /// once, and the turn that started it installs the device.
    pub fn hold_device_requests(&self) {
        self.script.lock().hold_device_requests = true;
    }

    /// Answer the oldest held device request and call its wake, as its
    /// worker does once the driver answered; the install is answered from
    /// the rebuild script. Answers whether a request was held.
    #[must_use]
    pub fn answer_device_request(&self) -> bool {
        let answered = {
            let mut script = self.script.lock();
            let Some((ticket, answered)) = script.held_requests.pop_front() else {
                return false;
            };
            script.answered_requests.push(ticket);
            answered
        };
        answered.wake();
        true
    }

    /// The device requests still asking.
    #[must_use]
    pub fn held_device_requests(&self) -> usize {
        self.script.lock().held_requests.len()
    }

    /// The device renders again with no device installed, as a backend whose
    /// lost device came back by itself.
    pub fn recover_device(&self) {
        self.script.lock().device_lost = false;
    }

    /// Every device install from now on advances `clock` by `duration`, as an
    /// install that takes the answer late does.
    pub fn set_rebuild_duration(&self, clock: &ManualClock, duration: Duration) {
        self.script.lock().rebuild_takes = Some((clock.clone(), duration));
    }

    /// Answer the next unanswered detach with `answer`: a
    /// [`ScriptedAnswer::Panic`] panics once the slot is forgotten, any
    /// other answer detaches.
    pub fn script_detach(&self, answer: ScriptedAnswer) {
        self.script.lock().detaches.push_back(answer);
    }

    /// Answer the next unanswered reclaim, of either kind (`reclaim` or
    /// `reclaim_transient`), with `answer`: a
    /// [`ScriptedAnswer::Panic`] panics, any other answer frees nothing.
    pub fn script_reclaim(&self, answer: ScriptedAnswer) {
        self.script.lock().reclaims.push_back(answer);
    }

    /// Answer the next unanswered device rebuild with `answer`; one the
    /// script does not answer succeeds. A [`ScriptedAnswer::Panic`] panics
    /// once the new device is in place, so the backend no longer reports the
    /// device lost.
    pub fn script_rebuild(&self, answer: ScriptedAnswer) {
        self.script.lock().rebuilds.push_back(answer);
    }

    /// The next successful rebuild answers that the new device cannot
    /// present to `slot`, for `error`.
    pub fn refuse_on_rebuild(&self, slot: SlotId, error: Error) {
        self.script.lock().rebuild_refusals.push((slot, error));
    }

    /// The configuration each attach so far was given, oldest first.
    #[must_use]
    pub fn attach_configs(&self) -> Vec<(SlotId, SlotConfig)> {
        self.script.lock().attach_configs.clone()
    }

    /// Fragment programs currently registered on this backend, in registration
    /// order.
    #[must_use]
    pub fn registered_programs(&self) -> Vec<crate::ProgramDraws> {
        self.script.lock().registered_programs.clone()
    }

    /// Answer `grant` to every `present_grant` from now on, as a window
    /// slot's surface configured in its mode would.
    pub fn answer_present_grant(&self, grant: Option<flui_foundation::PresentGrant>) {
        self.script.lock().present_grant = grant;
    }

    /// The next presented draws leave glyphs out of their images as `answers` says, oldest first;
    /// each draw after them leaves out none.
    pub fn leave_glyphs_out(&self, answers: impl IntoIterator<Item = bool>) {
        let answers = answers
            .into_iter()
            .map(|left_out| left_out.then_some(RedrawOwed::Glyphs));
        self.script.lock().owes_redraw.extend(answers);
    }

    /// The next presented draws leave `entries` display lists waiting to be tried again after a
    /// panic, one fewer after each draw.
    pub fn leave_entries_waiting(&self, entries: usize) {
        let answers = std::iter::repeat_n(Some(RedrawOwed::Entries), entries);
        self.script.lock().owes_redraw.extend(answers);
    }

    /// The next render leaves a display list out, whose recording panicked with `message`, and
    /// answers what it is scripted to all the same.
    pub fn leave_an_entry_out(&self, message: &'static str) {
        self.script.lock().left_out_panic = Some(message);
    }

    /// The next `owes_redraw` panics.
    pub fn panic_in_next_owes_redraw(&self) {
        self.script.lock().panic_in_owes_redraw = true;
    }

    /// The next `present_grant` panics.
    pub fn panic_in_next_present_grant(&self) {
        self.script.lock().panic_in_present_grant = true;
    }

    /// Leave three asynchronous WebGPU error scopes pending on every presented
    /// `render` while `enabled` is true, until
    /// [`answer_error_scopes`](Self::answer_error_scopes) or
    /// [`answer_one_error_scope`](Self::answer_one_error_scope) resolves them
    /// (ADR-0460 §1).
    pub fn set_async_error_scopes(&self, enabled: bool) {
        self.script.lock().async_error_scopes = enabled;
    }

    /// Resolve all three asynchronous error scopes of `slot`'s oldest
    /// unresolved draw stamped `epoch`, in `scopes` order.
    pub fn answer_error_scopes(
        &self,
        slot: SlotId,
        epoch: flui_foundation::FrameEpoch,
        scopes: [Option<flui_foundation::GpuFault>; 3],
    ) {
        for fault in scopes {
            self.answer_one_error_scope(slot, epoch, fault);
        }
    }

    /// Resolve one asynchronous error scope of `slot`'s oldest unresolved draw
    /// stamped `epoch`.
    pub fn answer_one_error_scope(
        &self,
        slot: SlotId,
        epoch: flui_foundation::FrameEpoch,
        fault: Option<flui_foundation::GpuFault>,
    ) {
        let target = {
            let mut script = self.script.lock();
            let found = script
                .scope_draws
                .iter_mut()
                .find(|(s, e, _, rem, _)| *s == slot && *e == epoch && *rem > 0)
                .map(|(_, _, draw_id, rem, answers)| {
                    *rem -= 1;
                    (*draw_id, Arc::clone(answers))
                });
            while script
                .scope_draws
                .front()
                .is_some_and(|(_, _, _, rem, _)| *rem == 0)
            {
                let _done = script.scope_draws.pop_front();
            }
            drop(script);
            found
        };
        if let Some((draw_id, answers)) = target {
            let captured = fault.map(|fault| crate::device::frame_errors::CapturedFault {
                fault,
                message: format!("scripted asynchronous {fault} error scope"),
            });
            answers.record_answer(draw_id, captured);
        }
    }

    /// How many draws of `slot` still have unresolved asynchronous error scopes
    /// on the current device.
    #[must_use]
    pub fn pending_error_scope_draws(&self, slot: SlotId) -> usize {
        let answers = self
            .script
            .lock()
            .scope_answers
            .iter()
            .find(|(s, _)| *s == slot)
            .map(|(_, answers)| Arc::clone(answers));
        answers.map_or(0, |answers| answers.in_flight_count())
    }

    /// Every call so far, oldest first.
    #[must_use]
    pub fn calls(&self) -> Vec<SlotCall> {
        self.script.lock().calls.clone()
    }

    /// The renders so far.
    #[must_use]
    pub fn renders(&self) -> Vec<(SlotId, DamageRegion)> {
        self.script
            .lock()
            .calls
            .iter()
            .filter_map(|call| match *call {
                SlotCall::Render(slot, damage) => Some((slot, damage)),
                _ => None,
            })
            .collect::<Vec<_>>()
    }

    /// The stamps the frames rendered so far carried to the backend, in
    /// order: what a window slot hands its surface target with each present.
    #[must_use]
    pub fn rendered_frames(&self) -> Vec<flui_foundation::FrameStamp> {
        self.script.lock().rendered_frames.clone()
    }

    /// The time each render so far sampled its scene's tracks at, in order:
    /// [`TrackTime::REST`](flui_layer::TrackTime::REST) for a frame drawn at rest.
    #[must_use]
    pub fn sampled(&self) -> Vec<(SlotId, flui_layer::TrackTime)> {
        self.script.lock().sampled.clone()
    }

    /// Room for `renders` more renders in the script's records, so a test that counts the
    /// heap sees what the executor asks of it and not the records' growth.
    pub fn reserve_renders(&self, renders: usize) {
        let mut script = self.script.lock();
        script.calls.reserve(renders);
        script.rendered_frames.reserve(renders);
        script.sampled.reserve(renders);
    }

    fn answer(&self, call: SlotCall) -> Option<ScriptedAnswer> {
        let mut script = self.script.lock();
        script.calls.push(call);
        match call {
            SlotCall::Attach(..) => script.attaches.pop_front(),
            SlotCall::Render(..) | SlotCall::Immediate(..) => script.renders.pop_front(),
            SlotCall::Textures(_) => script.texture_answers.pop_front(),
            SlotCall::Resize(..) => script.resizes.pop_front(),
            SlotCall::Restore(_) => script.restores.pop_front(),
            SlotCall::Release(_) => script.releases.pop_front(),
            SlotCall::DisplayColor(..)
            | SlotCall::Subpixels(..)
            | SlotCall::FrameLatency(..)
            | SlotCall::SwapMode(..)
            | SlotCall::NotPresented(..)
            | SlotCall::TickNotPresented(_)
            | SlotCall::LateFault(..)
            | SlotCall::KeepNextImage(_)
            | SlotCall::Snapshot(..) => None,
            SlotCall::DebugOverlays(..) => script.debug_overlay_answers.pop_front(),
            SlotCall::Detach(_) => script.detaches.pop_front(),
            SlotCall::Reclaim(_) | SlotCall::ReclaimTransient => script.reclaims.pop_front(),
            SlotCall::RebuildDevice | SlotCall::AdoptDevice => script.rebuilds.pop_front(),
        }
    }

    /// Succeed, fail or panic as the next scripted answer of `call`'s kind
    /// says.
    fn succeed(&self, call: SlotCall, what: &str) -> Result<()> {
        match self.answer(call) {
            None | Some(ScriptedAnswer::Answer(_)) => Ok(()),
            Some(ScriptedAnswer::Fail(error)) => Err(error),
            Some(ScriptedAnswer::Panic | ScriptedAnswer::PanicAfterFault(_)) => {
                panic!("scripted {what} panic")
            }
        }
    }
}

impl RasterBackend for ScriptedSlots {
    fn attach(&mut self, slot: SlotId, target: SlotTarget, config: SlotConfig) -> Result<()> {
        let retired = {
            let mut script = self.script.lock();
            script.attach_configs.push((slot, config));
            let fresh = crate::device::error_scopes::ScopeAnswers::new();
            if let Some((_, existing)) = script.scope_answers.iter_mut().find(|(s, _)| *s == slot) {
                Some(std::mem::replace(existing, fresh))
            } else {
                script.scope_answers.push((slot, fresh));
                None
            }
        };
        if let Some(retired) = retired {
            retired.close();
        }
        let attached = match target {
            SlotTarget::Window(_) => AttachedTarget::Window,
            SlotTarget::Offscreen { size, format } => AttachedTarget::Offscreen(size, format),
            SlotTarget::Standing { size, format } => AttachedTarget::Standing(size, format),
        };
        // The surface, if any, drops here, after the script is released.
        self.succeed(SlotCall::Attach(slot, attached), "attach")
    }

    fn resize(&mut self, slot: SlotId, size: DeviceSize) -> Result<()> {
        let hold = self.script.lock().resize_hold.take();
        wait_out(hold);
        let result = self.succeed(SlotCall::Resize(slot, size), "resize");
        if result.is_ok() {
            self.script
                .lock()
                .last_presented_stamp
                .retain(|(s, _)| *s != slot);
        }
        result
    }

    fn release(&mut self, slot: SlotId) {
        self.script
            .lock()
            .last_presented_stamp
            .retain(|(s, _)| *s != slot);
        let _shows_nothing = self.succeed(SlotCall::Release(slot), "release");
    }

    fn restore(&mut self, slot: SlotId, surface: PendingSurface) -> Result<()> {
        self.script
            .lock()
            .last_presented_stamp
            .retain(|(s, _)| *s != slot);
        let answer = self.succeed(SlotCall::Restore(slot), "restore");
        drop(surface);
        answer
    }

    fn set_display_color(&mut self, slot: SlotId, color: DisplayColor) -> Result<()> {
        let _none = self.answer(SlotCall::DisplayColor(slot, color));
        Ok(())
    }

    fn set_subpixels(&mut self, slot: SlotId, order: Option<SubpixelOrder>) {
        let _none = self.answer(SlotCall::Subpixels(slot, order));
    }

    fn set_frame_latency(&mut self, slot: SlotId, latency: FrameLatency) {
        let _none = self.answer(SlotCall::FrameLatency(slot, latency));
    }

    fn set_swap_mode(&mut self, slot: SlotId, mode: flui_foundation::SwapMode) {
        let _none = self.answer(SlotCall::SwapMode(slot, mode));
    }

    fn set_debug_overlays(
        &mut self,
        slot: SlotId,
        overlays: flui_foundation::DebugOverlays,
    ) -> Result<()> {
        self.succeed(
            SlotCall::DebugOverlays(slot, overlays),
            "set_debug_overlays",
        )
    }

    fn present_grant(&self, _slot: SlotId) -> Option<flui_foundation::PresentGrant> {
        let (grant, panics) = {
            let mut script = self.script.lock();
            (
                script.present_grant,
                std::mem::take(&mut script.panic_in_present_grant),
            )
        };
        assert!(!panics, "injected panic in present_grant");
        grant
    }

    fn owes_redraw(&self, _slot: SlotId) -> Option<RedrawOwed> {
        let (owes, panics) = {
            let mut script = self.script.lock();
            (
                script.owes_redraw.pop_front().flatten(),
                std::mem::take(&mut script.panic_in_owes_redraw),
            )
        };
        assert!(!panics, "injected panic in owes_redraw");
        owes
    }

    fn take_left_out_panic(&mut self, _slot: SlotId) -> Option<CaughtPanic> {
        let message = self.script.lock().left_out_panic.take()?;
        catch(|| std::panic::panic_any(message)).err()
    }

    fn apply_textures(&mut self, slot: SlotId, updates: TextureUpdates) -> Result<()> {
        let applied = AppliedTextures {
            slot,
            frames: updates
                .frames
                .iter()
                .map(|(id, _)| *id)
                .chain(updates.surfaces.iter().map(|(id, _)| *id))
                .collect::<Vec<_>>(),
            retired: updates.retired.clone(),
        };
        self.script.lock().textures.push(applied);
        let answered = self.succeed(SlotCall::Textures(slot), "textures");
        {
            // Kept as a context keeps them, for `kept_textures`: a refused
            // update still applies its retirements and the frames that fit.
            let mut script = self.script.lock();
            script.kept.retain(|(kept_slot, id, _)| {
                *kept_slot != slot
                    || !(updates.retired.contains(id)
                        || updates.frames.iter().any(|(newer, _)| newer == id)
                        || updates.surfaces.iter().any(|(newer, _)| newer == id))
            });
            script.kept.extend(
                updates
                    .frames
                    .iter()
                    .map(|(id, image)| (slot, *id, image.clone())),
            );
        }
        // The images drop here, after the script is released.
        answered
    }

    fn render(
        &mut self,
        slot: SlotId,
        frame: flui_foundation::FrameStamp,
        _scene: &Scene,
        damage: DamageRegion,
        at: flui_layer::TrackTime,
    ) -> Result<PresentOutcome> {
        let hold = self.script.lock().render_hold.take();
        wait_out(hold);
        let takes = self.script.lock().next_render_takes();
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0634: the scripted render takes as long as the test says"
        )]
        std::thread::sleep(takes);
        {
            let mut script = self.script.lock();
            script.rendered_frames.push(frame);
            script.sampled.push((slot, at));
            if std::mem::take(&mut script.lose_in_next_render) {
                script.device_lost = true;
            }
            if script.device_lost {
                script.calls.push(SlotCall::Render(slot, damage));
                drop(script);
                return Err(Error::DeviceLost);
            }
        }
        let outcome = match self.answer(SlotCall::Render(slot, damage)) {
            None => Ok(PresentOutcome::Presented),
            Some(ScriptedAnswer::Answer(disposition)) => Ok(disposition),
            Some(ScriptedAnswer::Fail(error)) => Err(error),
            Some(ScriptedAnswer::Panic) => panic!("scripted render panic"),
            Some(ScriptedAnswer::PanicAfterFault(fault)) => {
                self.script.lock().unwound_fault = Some(fault);
                panic!("scripted render panic after a GPU fault")
            }
        };
        if matches!(outcome, Ok(PresentOutcome::Presented)) {
            let answers = {
                let mut script = self.script.lock();
                if let Some((_, existing)) = script
                    .last_presented_stamp
                    .iter_mut()
                    .find(|(s, _)| *s == slot)
                {
                    *existing = frame;
                } else {
                    script.last_presented_stamp.push((slot, frame));
                }
                script.keep_image_slots.retain(|s| *s != slot);
                if script.async_error_scopes {
                    let answers = if let Some((_, existing)) =
                        script.scope_answers.iter().find(|(s, _)| *s == slot)
                    {
                        Arc::clone(existing)
                    } else {
                        let fresh = crate::device::error_scopes::ScopeAnswers::new();
                        script.scope_answers.push((slot, Arc::clone(&fresh)));
                        fresh
                    };
                    drop(script);
                    Some(answers)
                } else {
                    drop(script);
                    None
                }
            };
            if let Some(answers) = answers
                && let Some(draw_id) = answers.attach_pass(None, frame.epoch)
            {
                let mut script = self.script.lock();
                if script.scope_draws.len() >= 64 {
                    let _evicted = script.scope_draws.pop_front();
                }
                script.scope_draws.push_back((
                    slot,
                    frame.epoch,
                    draw_id,
                    crate::device::error_scopes::SCOPES_PER_PASS,
                    answers,
                ));
            }
        }
        outcome
    }

    fn render_immediate(
        &mut self,
        slot: SlotId,
        _scene: &Scene,
        font_reset: FontReset,
    ) -> Result<PresentOutcome> {
        if self.script.lock().device_lost {
            self.script
                .lock()
                .calls
                .push(SlotCall::Immediate(slot, font_reset));
            return Err(Error::DeviceLost);
        }
        match self.answer(SlotCall::Immediate(slot, font_reset)) {
            None => Ok(PresentOutcome::Presented),
            Some(ScriptedAnswer::Answer(disposition)) => Ok(disposition),
            Some(ScriptedAnswer::Fail(error)) => Err(error),
            Some(ScriptedAnswer::Panic) => panic!("scripted lent render panic"),
            Some(ScriptedAnswer::PanicAfterFault(fault)) => {
                self.script.lock().unwound_fault = Some(fault);
                panic!("scripted lent render panic after a GPU fault")
            }
        }
    }

    fn detach(&mut self, slot: SlotId) {
        let answer = self.answer(SlotCall::Detach(slot));
        let retired = {
            let mut script = self.script.lock();
            script.kept.retain(|(kept_slot, _, _)| *kept_slot != slot);
            script.last_presented_stamp.retain(|(s, _)| *s != slot);
            script.pending_snapshots.retain(|entry| entry.slot != slot);
            script.keep_image_slots.retain(|s| *s != slot);
            script
                .scope_answers
                .iter()
                .position(|(s, _)| *s == slot)
                .map(|at| script.scope_answers.swap_remove(at).1)
        };
        if let Some(retired) = retired {
            retired.close();
        }
        assert!(
            !matches!(answer, Some(ScriptedAnswer::Panic)),
            "scripted detach panic"
        );
    }

    fn set_memory_budget(&mut self, budget: Option<u64>) {
        let hold = self.script.lock().budget_hold.take();
        wait_out(hold);
        self.script.lock().memory_budgets.push(budget);
    }

    fn kept_textures(&self, slot: SlotId) -> TextureUpdates {
        TextureUpdates::from_frames(
            self.script
                .lock()
                .kept
                .iter()
                .filter(|(kept_slot, _, _)| *kept_slot == slot)
                .map(|(_, id, image)| (*id, image.clone()))
                .collect::<Vec<_>>(),
        )
    }

    fn reclaim(&mut self, level: MemoryPressureLevel) {
        assert!(
            !matches!(
                self.answer(SlotCall::Reclaim(level)),
                Some(ScriptedAnswer::Panic)
            ),
            "scripted reclaim panic"
        );
    }

    fn reclaim_transient(&mut self) {
        assert!(
            !matches!(
                self.answer(SlotCall::ReclaimTransient),
                Some(ScriptedAnswer::Panic)
            ),
            "scripted transient reclaim panic"
        );
    }

    fn register_fragment_program(&mut self, draws: crate::ProgramDraws) -> Result<()> {
        crate::pipelines::fragment_program::validate_program(draws.program())?;
        let id = draws.program().id();
        let mut script = self.script.lock();
        let others = script
            .registered_programs
            .iter()
            .filter(|held| held.program().id() != id)
            .count();
        if others >= crate::MAX_REGISTERED_PROGRAMS {
            return Err(Error::RegisteredProgramLimit {
                limit: crate::MAX_REGISTERED_PROGRAMS,
            });
        }
        script
            .registered_programs
            .retain(|held| held.program().id() != id);
        script.registered_programs.push(draws);
        drop(script);
        Ok(())
    }

    fn unregister_fragment_program(&mut self, program: &flui_painting::paint::FragmentProgram) {
        self.script
            .lock()
            .registered_programs
            .retain(|held| held.program().id() != program.id());
    }

    fn is_device_lost(&self) -> bool {
        self.script.lock().device_lost
    }

    fn lose_device(&mut self) {
        let mut script = self.script.lock();
        if std::mem::take(&mut script.lose_device_panics) {
            drop(script);
            panic!("scripted lose_device panic");
        }
        script.device_lost = true;
    }

    fn take_unwound_fault(&mut self) -> Option<flui_foundation::GpuFault> {
        let mut script = self.script.lock();
        if std::mem::take(&mut script.take_unwound_fault_panics) {
            drop(script);
            panic!("scripted take_unwound_fault panic");
        }
        script.unwound_fault.take()
    }

    fn device_report(&self) -> Option<crate::device::DeviceReport> {
        let script = self.script.lock();
        if script.device_lost {
            return None;
        }
        script.device_report.clone()
    }

    fn request_device(&mut self, request_id: DeviceRequestId, waker: DeviceWaker) -> Result<()> {
        let mut script = self.script.lock();
        // A request under an earlier ID is dropped, as a context drops
        // its worker's.
        script.held_requests.clear();
        script.answered_requests.clear();
        if script.hold_device_requests {
            script.held_requests.push_back((request_id, waker));
        } else {
            script.answered_requests.push(request_id);
        }
        drop(script);
        Ok(())
    }

    fn install_requested_device(
        &mut self,
        request_id: DeviceRequestId,
    ) -> Option<Result<Vec<(SlotId, Error)>>> {
        {
            let mut script = self.script.lock();
            if script
                .held_requests
                .iter()
                .any(|(held, _)| *held == request_id)
            {
                drop(script);
                return None;
            }
            let answered = script.answered_requests.contains(&request_id);
            // Any other answer is one nobody waits for.
            script.held_requests.clear();
            script.answered_requests.clear();
            drop(script);
            if !answered {
                return Some(Err(Error::DeviceRequestRefused {
                    cause: DeviceRequestRefusal::NoRequestWaiting,
                }));
            }
        }
        let takes = self.script.lock().rebuild_takes.clone();
        if let Some((clock, took)) = takes {
            clock.advance(took);
        }
        Some(match self.answer(SlotCall::RebuildDevice) {
            None | Some(ScriptedAnswer::Answer(_)) => {
                let (refusals, retired) = {
                    let mut script = self.script.lock();
                    script.device_lost = false;
                    let retired = rotate_scripted_scopes(&mut script.scope_answers);
                    (std::mem::take(&mut script.rebuild_refusals), retired)
                };
                for answers in retired {
                    answers.close();
                }
                Ok(refusals)
            }
            Some(ScriptedAnswer::Fail(error)) => Err(error),
            Some(ScriptedAnswer::Panic | ScriptedAnswer::PanicAfterFault(_)) => {
                // The new device is in place when the install unwinds.
                let retired = {
                    let mut script = self.script.lock();
                    script.device_lost = false;
                    rotate_scripted_scopes(&mut script.scope_answers)
                };
                for answers in retired {
                    answers.close();
                }
                panic!("scripted device rebuild panic")
            }
        })
    }

    fn adopt_device(&mut self, device: crate::device::GpuDevice) -> Vec<(SlotId, Error)> {
        drop(device);
        // A scripted panic unwinds before the device is in place: the
        // adoption the owner's retry must answer leaves the device lost.
        assert!(
            !matches!(
                self.answer(SlotCall::AdoptDevice),
                Some(ScriptedAnswer::Panic)
            ),
            "scripted device adoption panic"
        );
        let (refusals, retired) = {
            let mut script = self.script.lock();
            script.device_lost = false;
            let retired = rotate_scripted_scopes(&mut script.scope_answers);
            (std::mem::take(&mut script.rebuild_refusals), retired)
        };
        for answers in retired {
            answers.close();
        }
        refusals
    }

    fn frame_not_presented(&mut self, slot: SlotId, settled: flui_platform::SettledFrames) {
        let _none = self.answer(SlotCall::NotPresented(slot, settled));
    }

    fn tick_has_room(&mut self, _slot: SlotId, interval: std::time::Duration) -> bool {
        let answer = {
            let mut script = self.script.lock();
            script.tick_asks.push(interval);
            script.tick_room.clone()
        };
        answer.is_none_or(|answer| answer())
    }

    fn tick_not_presented(&mut self, slot: SlotId) {
        let _none = self.answer(SlotCall::TickNotPresented(slot));
        let panics = std::mem::take(&mut self.script.lock().tick_end_panics);
        assert!(!panics, "scripted tick_not_presented panic");
    }

    fn device_request_refusal(&self) -> Option<DeviceRequestRefusal> {
        self.script
            .lock()
            .no_device_requests
            .then_some(DeviceRequestRefusal::NotOnThisBackend)
    }

    fn take_gpu_time(&mut self, slot: SlotId) -> Option<crate::executor::GpuFrameTime> {
        let mut script = self.script.lock();
        let at = script
            .gpu_times
            .iter()
            .position(|(timed, _)| *timed == slot)?;
        let (_, time) = script.gpu_times.remove(at)?;
        drop(script);
        Some(time.unwrap_or_else(|| panic!("scripted GPU time panic")))
    }

    fn take_timing(&mut self, slot: SlotId) -> Option<flui_foundation::FrameTiming> {
        let mut script = self.script.lock();
        let at = script
            .timings
            .iter()
            .position(|(timed, _)| *timed == slot)?;
        let (_, timing) = script.timings.remove(at)?;
        drop(script);
        Some(timing)
    }

    fn take_last_counters(
        &mut self,
        slot: SlotId,
    ) -> Option<crate::frame::protocol::RasterCounters> {
        let _ = slot;
        self.script.lock().counters
    }

    fn set_slot_waker(&mut self, slot: SlotId, waker: SlotFrameWaker) {
        let answers = {
            let mut script = self.script.lock();
            if let Some((_, existing)) = script.scope_answers.iter().find(|(s, _)| *s == slot) {
                Arc::clone(existing)
            } else {
                let fresh = crate::device::error_scopes::ScopeAnswers::new();
                script.scope_answers.push((slot, Arc::clone(&fresh)));
                fresh
            }
        };
        answers.set_waker(waker);
    }

    fn has_pending_frame_errors(&self, slot: SlotId) -> bool {
        let answers = self
            .script
            .lock()
            .scope_answers
            .iter()
            .find(|(s, _)| *s == slot)
            .map(|(_, answers)| Arc::clone(answers));
        answers.is_some_and(|answers| answers.has_pending())
    }

    fn poll_scope_event(&mut self, slot: SlotId) -> Option<ScopeEvent> {
        let answers = self
            .script
            .lock()
            .scope_answers
            .iter()
            .find(|(s, _)| *s == slot)
            .map(|(_, answers)| Arc::clone(answers))?;
        answers.pop_ready()
    }

    fn apply_late_fault(&mut self, slot: SlotId, fault: flui_foundation::GpuFault) {
        let _none = self.answer(SlotCall::LateFault(slot, fault));
        let mut script = self.script.lock();
        script.kept.retain(|(kept_slot, _, _)| *kept_slot != slot);
    }

    fn keep_next_image(&mut self, slot: SlotId) {
        let mut script = self.script.lock();
        script.calls.push(SlotCall::KeepNextImage(slot));
        if !script.keep_image_slots.contains(&slot) {
            script.keep_image_slots.push(slot);
        }
    }

    fn start_snapshot(
        &mut self,
        slot: SlotId,
        ticket: crate::executor::SnapshotTicket,
        region: Option<flui_foundation::geometry::DeviceRect>,
        now: web_time::Instant,
        wake: crate::executor::SnapshotWaker,
    ) -> Option<crate::executor::SnapshotAnswer> {
        let mut script = self.script.lock();
        script.calls.push(SlotCall::Snapshot(slot, ticket, region));
        if script.device_lost {
            return Some(crate::executor::SnapshotAnswer::Refused(
                crate::executor::SnapshotRefusal::DeviceLost,
            ));
        }
        if let Some(scripted) = script.snapshots.pop_front() {
            return match scripted {
                ScriptedSnapshot::Immediate(answer) => Some(answer),
                ScriptedSnapshot::Pending => {
                    script.pending_snapshots.push(PendingScriptedSnapshot {
                        slot,
                        ticket,
                        submitted_at: now,
                        wake: Some(wake),
                        ready: None,
                    });
                    None
                }
                ScriptedSnapshot::DropCallback => {
                    script.pending_snapshots.push(PendingScriptedSnapshot {
                        slot,
                        ticket,
                        submitted_at: now,
                        wake: None,
                        ready: None,
                    });
                    None
                }
            };
        }
        let stamp = script
            .last_presented_stamp
            .iter()
            .find(|(s, _)| *s == slot)
            .map(|(_, stamp)| *stamp);
        drop(script);
        match stamp {
            Some(frame) => Some(crate::executor::SnapshotAnswer::Pixels(
                crate::executor::SnapshotPixels::new(
                    wgpu::TextureFormat::Rgba8Unorm,
                    1,
                    1,
                    vec![255, 255, 255, 255],
                    frame,
                ),
            )),
            None => Some(crate::executor::SnapshotAnswer::Refused(
                crate::executor::SnapshotRefusal::NoImage,
            )),
        }
    }

    fn poll_snapshots(
        &mut self,
        now: web_time::Instant,
        into: &mut Vec<(SlotId, crate::executor::SnapshotOutcome)>,
    ) -> bool {
        let mut script = self.script.lock();
        if script.pending_snapshots.is_empty() {
            return false;
        }
        if script.device_lost {
            for entry in script.pending_snapshots.drain(..) {
                into.push((
                    entry.slot,
                    crate::executor::SnapshotOutcome {
                        ticket: entry.ticket,
                        answer: crate::executor::SnapshotAnswer::Refused(
                            crate::executor::SnapshotRefusal::DeviceLost,
                        ),
                    },
                ));
            }
            return false;
        }
        let mut remaining = Vec::with_capacity(script.pending_snapshots.len());
        for entry in script.pending_snapshots.drain(..) {
            if let Some(answer) = entry.ready {
                into.push((
                    entry.slot,
                    crate::executor::SnapshotOutcome {
                        ticket: entry.ticket,
                        answer,
                    },
                ));
            } else if now.saturating_duration_since(entry.submitted_at)
                >= crate::executor::SNAPSHOT_MAP_DEADLINE
            {
                into.push((
                    entry.slot,
                    crate::executor::SnapshotOutcome {
                        ticket: entry.ticket,
                        answer: crate::executor::SnapshotAnswer::Refused(
                            crate::executor::SnapshotRefusal::TimedOut,
                        ),
                    },
                ));
            } else {
                remaining.push(entry);
            }
        }
        script.pending_snapshots = remaining;
        !script.pending_snapshots.is_empty()
    }

    fn has_pending_snapshots(&self) -> bool {
        !self.script.lock().pending_snapshots.is_empty()
    }
}

fn rotate_scripted_scopes(
    slots: &mut [(SlotId, Arc<crate::device::error_scopes::ScopeAnswers>)],
) -> Vec<Arc<crate::device::error_scopes::ScopeAnswers>> {
    slots
        .iter_mut()
        .map(|(_, answers)| {
            let waker = answers.waker();
            let fresh = crate::device::error_scopes::ScopeAnswers::with_waker(waker);
            std::mem::replace(answers, fresh)
        })
        .collect()
}
