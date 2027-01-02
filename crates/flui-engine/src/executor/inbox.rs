//! A slot's inbox and record: what the owner sends it and what the executor
//! settles, behind the one lock the executor's protocol has (ADR-0305 §3–§6).
//!
//! The lock is held only to swap values. Nothing runs under it that the
//! inbox does not own: a superseded or settled scene is dropped, a panic
//! payload discarded, the host woken and every `tracing` event emitted after
//! it is released, since each of those can run user code.

use std::{collections::VecDeque, fmt};

use flui_foundation::{
    FrameTiming, PresentationAddress, SurfaceGeneration,
    geometry::DeviceSize,
    panic::{CaughtPanic, FirstPanic, discard_payload},
    sync::{CrossThreadMutex, CrossThreadMutexGuard},
};
use flui_layer::{SceneSnapshot, TrackSettled, TrackTicks};

use flui_platform::{DisplayColor, SubpixelOrder};

use super::command::{FrameStatus, GpuFrameTime, LateFrameFault, RasterOutcome, SlotVisibility};
use super::snapshot::SnapshotAnswers;
use super::surface::SlotSurface;
use crate::{FrameLatency, error::Error, frame::left_out_panic::LeftOutPanic};

/// How many settlements an inline slot holds undrained: the executor starts
/// no frame of a slot whose ring is full (ADR-0305 §4, §5).
pub(crate) const INLINE_DEPTH: usize = 1;

/// How many a slot on a raster thread holds: one frame presenting while the
/// owner builds the next (ADR-0305 §5).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const THREADED_DEPTH: usize = 2;

/// How many GPU frame times a slot holds undrained: past it the oldest goes,
/// so an owner that never reads them holds no more (ADR-0388).
pub(crate) const UNDRAINED_GPU_TIMES: usize = 8;

/// How many parts of its frames' time lines a slot holds undrained, two of a
/// frame: past it the oldest goes.
pub(crate) const UNDRAINED_TIMINGS: usize = 2 * UNDRAINED_GPU_TIMES;

/// How many late error-scope corrections a slot holds undrained: past it the
/// oldest goes, so an owner that never reads them holds no more (ADR-0460 §1).
pub(crate) const UNDRAINED_LATE_FAULTS: usize = 8;

/// Where a slot is in its life, as its record reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SlotPhase {
    /// Sent to the executor and not attached by it yet.
    Attaching,
    /// Attached: its frames render.
    Attached,
    /// The executor could not attach it; [`RasterSender::take_failure`]
    /// says why. Detach it to free its id.
    ///
    /// [`RasterSender::take_failure`]: super::RasterSender::take_failure
    Refused,
    /// Taken down, by a detach or by the executor stopping. Its id is free
    /// once the owner mints again.
    Detached,
}

impl SlotPhase {
    /// Whether a slot in this phase takes commands: one attaching or
    /// attached, not one refused or detached.
    pub(crate) fn can_accept_commands(self) -> bool {
        match self {
            Self::Attaching | Self::Attached => true,
            Self::Refused | Self::Detached => false,
        }
    }
}

/// Why a slot failed since the owner last took a failure: the first one, or
/// the first panic in place of a refusal held before it.
#[non_exhaustive]
pub enum SlotFailure {
    /// The backend refused a command on the slot: its attach, a restore, a
    /// colour change, or a resize (which the executor retries on its next turn
    /// only when the refusal is transient).
    Refused(Error),
    /// A command on the slot panicked. The owner reports the panic and the
    /// line that raised it where the slot's presentation is (ADR-0258 §1,
    /// ADR-0537), then resumes or discards it.
    Panicked(CaughtPanic),
}

impl fmt::Debug for SlotFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(error) => f.debug_tuple("Refused").field(error).finish(),
            Self::Panicked(caught) => f.debug_tuple("Panicked").field(&caught.text()).finish(),
        }
    }
}

/// A slot's record as the owner reads it.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotStatus {
    /// Where the slot is in its life.
    pub phase: SlotPhase,
    /// Frames accepted and not settled yet: none, and
    /// [`ExecutorHandle::await_frames`](crate::ExecutorHandle::await_frames)
    /// returns.
    pub in_flight: u32,
    /// Surface releases accepted and not carried out yet: until none is left the
    /// executor may still draw to the window's surface, whatever
    /// [`surface`](Self::surface) says, and
    /// [`ExecutorHandle::release`](crate::ExecutorHandle::release) waits.
    pub pending_releases: u32,
    /// Settlements written and not drained yet.
    pub undrained: usize,
    /// The generation the slot's next frame must be stamped with.
    pub required_generation: SurfaceGeneration,
    /// Whether the slot has a surface, and its newest size with the
    /// backend's answer: what the owner does next (a new surface, another
    /// size, nothing until the window changes) is read here, not from the
    /// failures it takes.
    pub surface: SlotSurface,
    /// The draws of the slot's scene that only moved its motion tracks on, since the slot was
    /// made.
    pub ticks: TrackTicks,
}

/// The values one slot's owner and executor exchange.
pub(crate) struct InboxState {
    /// The frame waiting for the executor, with when it was placed here (the
    /// start of its `inbox_wait_us`); a later frame supersedes it and its time.
    pub(crate) frame: Option<(SceneSnapshot, web_time::Instant)>,
    /// The slot's surface and size, changed only through
    /// [`SlotSurface::on`]: a [`SlotSize::Pending`](super::SlotSize::Pending) size is the one the
    /// executor applies next.
    pub(crate) surface: SlotSurface,
    /// The latest visibility asked for and not applied yet.
    pub(crate) visibility: Option<SlotVisibility>,
    /// The latest display colour reported and not applied yet.
    pub(crate) color: Option<DisplayColor>,
    /// The latest order of stripes told and not applied yet.
    #[expect(
        clippy::option_option,
        reason = "no change waits, or one to a display without stripes, or one to an order"
    )]
    pub(crate) subpixels: Option<Option<SubpixelOrder>>,
    /// The latest frame latency asked for and not applied yet.
    pub(crate) latency: Option<FrameLatency>,
    /// The latest swap mode asked for and not applied yet.
    pub(crate) swap_mode: Option<flui_foundation::SwapMode>,
    /// The latest post-composition debug overlays asked for and not applied yet.
    pub(crate) debug_overlays: Option<flui_foundation::DebugOverlays>,
    /// Whether to keep the frames' time lines, as last asked and not applied yet.
    pub(crate) times_frames: Option<bool>,
    /// The slot's one surface-generation counter (ADR-0305 §6): a resize
    /// mints here, and so does the executor when the surface is lost.
    pub(crate) generation: SurfaceGeneration,
    /// Frames accepted and not settled yet.
    pub(crate) in_flight: u32,
    /// Surface releases queued and not carried out yet.
    pub(crate) pending_releases: u32,
    /// Settlements not drained yet, oldest first.
    pub(crate) settlements: VecDeque<RasterOutcome>,
    /// Separate four-place snapshot answer record beside `settlements`
    /// (ADR-0472 §1): snapshot answers never occupy the 1- or 2-deep frame
    /// settlement ring.
    pub(crate) snapshots: SnapshotAnswers,
    /// GPU frame times not drained yet, oldest first, at most
    /// [`UNDRAINED_GPU_TIMES`].
    pub(crate) gpu_times: VecDeque<GpuFrameTime>,
    /// Parts of the frames' time lines not drained yet, oldest first, at most
    /// [`UNDRAINED_TIMINGS`].
    pub(crate) timings: VecDeque<FrameTiming>,
    /// Count of timing sets evicted from `timings` when [`UNDRAINED_TIMINGS`]
    /// overflowed before the owner drained them (ADR-0603 §3).
    pub(crate) dropped_timings: u64,
    /// Late GPU fault corrections for already-drained frames, oldest first, at
    /// most [`UNDRAINED_LATE_FAULTS`] (ADR-0460 §1).
    pub(crate) late_faults: VecDeque<LateFrameFault>,
    /// Settlements written over the slot's life, and how many of them a wake
    /// that returned has announced: those not announced yet are the newest
    /// of `settlements`.
    pub(crate) written: u64,
    pub(crate) announced: u64,
    pub(crate) phase: SlotPhase,
    pub(crate) failure: Option<SlotFailure>,
    /// The first panic a draw of the slot's frames left a display list or an effect layer out
    /// for and answered all the same (ADR-0540 §5), not taken by the owner yet. No failure of
    /// the slot: its frame settled as the draw came out.
    pub(crate) left_out: LeftOutPanic,
    /// Whether a panic of the slot was held since its last settlement and
    /// the owner has not taken it.
    pub(crate) panicked: bool,
    /// The frame and the tick the slot last drew a track come to rest at, not taken by the
    /// owner yet (ADR-0439 §6). A later one replaces it: the owner reads where the screen stands.
    pub(crate) track_settled: Option<TrackSettled>,
    /// Whether the ticks of the slot's scene ended with its tracks on their way, and no frame was
    /// shown since: only a frame of the owner's moves them on (ADR-0439 §3). Not taken by the
    /// owner yet.
    pub(crate) tracks_cut: bool,
    /// Whether the image the slot shows lacks glyphs a draw of the same scene has room for, and
    /// no draw is due (ADR-0511 §2): the owner is asked for one. Not taken by the owner yet.
    pub(crate) redraw_owed: bool,
    /// The ticks the slot drew since it was made.
    pub(crate) ticks: TrackTicks,
    /// Number of queued `Lifecycle::Restore` messages not yet processed by the
    /// executor for this slot.
    pub(crate) pending_restores: u32,
}

/// A slot's inbox, shared by its owner and the executor.
pub(crate) struct SlotInbox {
    /// The presentation the slot is bound to.
    pub(crate) address: PresentationAddress,
    /// How many settlements it holds undrained before its next frame waits.
    pub(crate) depth: usize,
    state: CrossThreadMutex<InboxState>,
}

impl SlotInbox {
    pub(crate) fn new(
        address: PresentationAddress,
        generation: SurfaceGeneration,
        size: Option<DeviceSize>,
        depth: usize,
    ) -> Self {
        Self {
            address,
            depth,
            state: CrossThreadMutex::new(InboxState {
                frame: None,
                surface: SlotSurface::attached(size),
                visibility: None,
                color: None,
                subpixels: None,
                latency: None,
                swap_mode: None,
                debug_overlays: None,
                times_frames: None,
                generation,
                in_flight: 0,
                pending_releases: 0,
                settlements: VecDeque::with_capacity(depth),
                snapshots: SnapshotAnswers::new(),
                gpu_times: VecDeque::with_capacity(UNDRAINED_GPU_TIMES),
                timings: VecDeque::new(),
                dropped_timings: 0,
                late_faults: VecDeque::with_capacity(UNDRAINED_LATE_FAULTS),
                written: 0,
                announced: 0,
                phase: SlotPhase::Attaching,
                failure: None,
                left_out: LeftOutPanic::default(),
                panicked: false,
                track_settled: None,
                tracks_cut: false,
                redraw_owed: false,
                ticks: TrackTicks::default(),
                pending_restores: 0,
            }),
        }
    }

    /// The state, locked. Callers swap values and release it before running
    /// anything that can be user code.
    pub(crate) fn lock(&self) -> CrossThreadMutexGuard<'_, InboxState> {
        self.state.lock()
    }

    pub(crate) fn status(&self) -> SlotStatus {
        let state = self.lock();
        SlotStatus {
            phase: state.phase,
            in_flight: state.in_flight,
            pending_releases: state.pending_releases,
            undrained: state.settlements.len(),
            required_generation: state.generation,
            surface: state.surface,
            ticks: state.ticks,
        }
    }
}

/// The last owner of an inbox drops what it still holds as a command would:
/// a frame's scene, an error nobody took and a panic payload nobody took run
/// their destructors contained, and a payload goes to `discard_payload`
/// (ADR-0281).
impl Drop for InboxState {
    fn drop(&mut self) {
        let frame = self.frame.take();
        let failure = self.failure.take();
        let mut caught = FirstPanic::new();
        if let Some(frame) = frame {
            let _dropped = caught.contain(move || drop(frame));
        }
        match failure {
            Some(SlotFailure::Panicked(caught)) => drop(caught),
            Some(SlotFailure::Refused(error)) => {
                let _dropped = caught.contain(move || drop(error));
            }
            None => {}
        }
        if let Some(payload) = caught.into_payload() {
            discard_payload(payload);
        }
    }
}

impl InboxState {
    /// Count the ticks that were `shown`, and those `passed_over` before a draw.
    pub(crate) fn count_ticks(&mut self, shown: u64, passed_over: u64) {
        self.ticks = self.ticks.and(TrackTicks::new(shown, passed_over));
    }

    /// Settle `frame` (the one the executor took): one fewer in flight. The
    /// settlement is marked when a panic of the slot was held since its last
    /// one: the owner tells the frame a slot's panic came with however late
    /// it drains. `fault` is the GPU fault the frame's work raised.
    pub(crate) fn settle(
        &mut self,
        frame: &SceneSnapshot,
        status: FrameStatus,
        counters: Option<&crate::frame::protocol::RasterCounters>,
        fault: Option<flui_foundation::GpuFault>,
        grant: Option<flui_foundation::PresentGrant>,
    ) {
        debug_assert!(self.in_flight > 0, "BUG: a settled frame was in flight");
        self.in_flight = self.in_flight.saturating_sub(1);
        // A u64 count of frames does not wrap in any process lifetime.
        self.written = self.written.saturating_add(1);
        self.settlements.push_back(RasterOutcome {
            address: frame.stamp.address,
            epoch: frame.stamp.epoch,
            status,
            panicked: std::mem::take(&mut self.panicked),
            counters: counters.copied(),
            fault,
            grant,
        });
    }

    /// Hold `time` for the owner's drain, dropping the oldest held time once
    /// [`UNDRAINED_GPU_TIMES`] are.
    pub(crate) fn hold_gpu_time(&mut self, time: GpuFrameTime) {
        if self.gpu_times.len() >= UNDRAINED_GPU_TIMES {
            let _oldest = self.gpu_times.pop_front();
        }
        self.gpu_times.push_back(time);
    }

    /// Hold `timing` for the owner's drain, dropping the oldest held one once
    /// [`UNDRAINED_TIMINGS`] are and recording the eviction in `dropped_timings`.
    pub(crate) fn hold_timing(&mut self, timing: FrameTiming) {
        if self.timings.len() >= UNDRAINED_TIMINGS {
            let _oldest = self.timings.pop_front();
            self.dropped_timings = self.dropped_timings.saturating_add(1);
        }
        self.timings.push_back(timing);
    }

    /// Correct an undrained optimistic settlement of `epoch` in place, or hold
    /// a [`LateFrameFault`] when the owner already drained `epoch`'s initial
    /// settlement (ADR-0460 §1, §2).
    pub(crate) fn correct_or_hold_late_fault(
        &mut self,
        address: PresentationAddress,
        epoch: flui_foundation::FrameEpoch,
        status: FrameStatus,
        fault: flui_foundation::GpuFault,
    ) {
        if let Some(undrained) = self
            .settlements
            .iter_mut()
            .find(|settlement| settlement.epoch == epoch && settlement.fault.is_none())
        {
            undrained.status = status;
            undrained.counters = None;
            undrained.fault = Some(fault);
            undrained.grant = None;
            return;
        }
        if self.late_faults.len() >= UNDRAINED_LATE_FAULTS {
            let _oldest = self.late_faults.pop_front();
        }
        self.late_faults.push_back(LateFrameFault {
            address,
            epoch,
            status,
            fault,
        });
    }

    /// Mark every settlement written so far as announced: the wake that
    /// followed them returned, so each window was asked for the frame that
    /// drains its slot.
    pub(crate) fn announce(&mut self) {
        self.announced = self.written;
    }

    /// How many undrained settlements a returned wake has announced. A
    /// settlement whose wake has not run yet, or panicked, is not counted.
    pub(crate) fn announced_waiting(&self) -> usize {
        let unannounced =
            usize::try_from(self.written.saturating_sub(self.announced)).unwrap_or(usize::MAX);
        self.settlements.len().saturating_sub(unannounced)
    }

    /// Keep `failure` if none is held, or in place of a held refusal when it
    /// is a panic, whose payload the owner reports; hand back the one not
    /// kept, for the caller to discard once the lock is released. A panic
    /// marks the slot's next settlement, kept or not.
    #[must_use]
    pub(crate) fn hold_failure(&mut self, failure: SlotFailure) -> Option<SlotFailure> {
        let panic = matches!(failure, SlotFailure::Panicked(_));
        self.panicked |= panic;
        match &self.failure {
            None => {
                self.failure = Some(failure);
                None
            }
            Some(SlotFailure::Refused(_)) if panic => self.failure.replace(failure),
            Some(_) => Some(failure),
        }
    }
}
