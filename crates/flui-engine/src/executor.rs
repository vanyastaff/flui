//! The raster executor: one mutator that renders every presentation's slot,
//! fed by closed commands (ADR-0305 §3–§6, §10).
//!
//! The owner holds a [`RasterSender`]: it mints a [`SlotId`], attaches the
//! slot, sends frames and configuration changes, and drains the slot's
//! settlements. The [`RasterExecutor`] holds the backend (a
//! [`GpuContext`](crate::GpuContext), or the testing stand-in) and applies
//! what was sent in [`step`](RasterExecutor::step): first the lifecycle
//! queue in order, then each slot's inbox, where a later frame supersedes a
//! pending one and each kind of change keeps its latest value.
//!
//! Each frame settles by its stamp into its slot's record: a ring of the
//! placement's depth the owner drains on its own thread, so a settlement
//! names the frame it answers, not whatever frame is current when the
//! owner reads it. Every accepted frame settles on every exit: rendered,
//! refused on a stale generation, not shown, failed, panicked, or still
//! pending when the executor stops. A frame superseded in the inbox never
//! renders and gets no settlement: the send that superseded it names its
//! stamp ([`SendOutcome::Replaced`]); a detached slot's pending frame
//! leaves with its presentation.
//!
//! The executor is inline, and the owner runs its turn, or on its own raster
//! thread ([`RasterExecutor::spawn`]), which a doorbell every accepted send
//! rings wakes. Its locks (each slot's inbox's, the device's record's, the
//! thread's doorbell and failure) are held only to swap values: nothing that
//! can run user code (a destructor, the host's wake, a `tracing` event) runs
//! under them.

mod backend;
mod command;
mod device_health;
mod draw;
mod idle;
mod inbox;
mod redraw;
mod sender;
mod shared;
mod slot;
mod snapshot;
mod surface;
#[cfg(not(target_arch = "wasm32"))]
mod thread;
mod tracks;
mod verdict;

use std::{num::NonZeroU64, rc::Rc, sync::Arc};

use crossbeam_channel::{Receiver, bounded};
use flui_foundation::{
    IdMint, MonotonicClock, SurfaceGeneration,
    geometry::DeviceSize,
    panic::{FirstPanic, discard_payload},
};
use flui_layer::{DamageRegion, FullReason, ResyncReason, SceneSnapshot, TrackTime};
use flui_platform::SettledFrames;

pub use crate::device::encoder::GpuWork;
pub use crate::device::error_scopes::{ScopeEvent, SlotFrameWaker};
pub use crate::device::request::PainterEpoch;
pub use crate::frame::protocol::RasterCounters;
pub use backend::RasterBackend;
pub(crate) use command::GpuFrameTime;
pub use command::{
    ExecutorFailure, ExecutorHealth, FontReset, FrameOutcome, FrameStatus, LIFECYCLE_CAPACITY,
    LateFrameFault, PresentOutcome, RasterCommand, RasterSendError, RedrawOwed, SendOutcome,
    SlotChange, SlotConfig, SlotTarget, SlotVisibility, WEDGED_AFTER,
};
pub use inbox::{SlotFailure, SlotPhase, SlotStatus};
pub use sender::{DeviceReportReader, RasterSender};
pub(crate) use slot::SlotMint;
pub use slot::{SlotDomain, SlotId};
pub(crate) use snapshot::unpack_mapped_rows;
pub use snapshot::{
    MAX_PENDING_SNAPSHOTS, MAX_SNAPSHOT_BYTES, SNAPSHOT_MAP_DEADLINE, SNAPSHOT_POLL_INTERVAL,
    SnapshotAnswer, SnapshotOutcome, SnapshotPixels, SnapshotRefusal, SnapshotTicket,
    SnapshotWaker,
};
use surface::SurfaceEvent;
pub use surface::{SlotSize, SlotSurface};
#[cfg(not(target_arch = "wasm32"))]
pub use thread::ExecutorHandle;
pub use tracks::Ticks;

/// Where an executor turns (ADR-0305 §10): on the owner thread, within the
/// owner's calls, or on its own raster thread, with one frame presenting
/// while the owner builds the next.
///
/// # Examples
///
/// ```
/// use flui_engine::RasterPlacement;
///
/// assert_eq!(RasterPlacement::default(), RasterPlacement::Inline);
/// assert_eq!(RasterPlacement::Inline.depth().get(), 1);
/// ```
#[expect(
    clippy::exhaustive_enums,
    reason = "ADR-0305 §10 decides the two placements; a third is a new decision"
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RasterPlacement {
    /// The owner turns the executor itself, within the call that sent it work.
    #[default]
    Inline,
    /// One raster thread turns it ([`RasterExecutor::spawn`]).
    Threaded,
}

impl RasterPlacement {
    /// How many frames of one slot are in flight at most: the depth of its
    /// settlement ring (ADR-0305 §5).
    #[must_use]
    pub const fn depth(self) -> std::num::NonZeroUsize {
        match self {
            Self::Inline => {
                const {
                    std::num::NonZeroUsize::new(inbox::INLINE_DEPTH)
                        .expect("BUG: INLINE_DEPTH must be non-zero")
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            Self::Threaded => {
                const {
                    std::num::NonZeroUsize::new(inbox::THREADED_DEPTH)
                        .expect("BUG: THREADED_DEPTH must be non-zero")
                }
            }
            #[cfg(target_arch = "wasm32")]
            Self::Threaded => {
                const {
                    std::num::NonZeroUsize::new(inbox::INLINE_DEPTH)
                        .expect("BUG: INLINE_DEPTH must be non-zero")
                }
            }
        }
    }
}

use self::{
    device_health::{DeviceRebuilds, FailedRebuild},
    draw::Drawn,
    inbox::{InboxState, SlotInbox},
    shared::{Lifecycle, SharedState},
};
use crate::{
    device::{DeviceHealth, DeviceRequestId, DeviceWaker},
    error::{DeviceRequestRefusal, Error},
};

/// What one [`RasterExecutor::step`] did.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct StepOutcome {
    /// Lifecycle commands applied.
    pub commands: usize,
    /// Settlements written.
    pub settled: usize,
    /// Snapshot answers written into slots' snapshot answer records (ADR-0472 §1).
    pub snapshots: usize,
    /// Slots that drew their tracked scene at a tick of its cadence, with no frame from the
    /// owner (ADR-0439 §3).
    pub ticks: usize,
    /// Of [`ticks`](Self::ticks), those the window presented. The others left its picture as it
    /// was, since their tracks move nothing it shows, and took no room in its swap chain.
    pub ticks_presented: usize,
    /// When the executor gives its backend's transient pools back if no slot draws first
    /// ([`RasterBackend::reclaim_transient`]): an owner that turns the executor itself turns it
    /// again by then. `None` once they were given back, and before any slot drew.
    pub idle_release_at: Option<web_time::Instant>,
}

/// One attached slot, as the executor holds it.
struct ExecutorSlot {
    id: SlotId,
    inbox: Arc<SlotInbox>,
    /// The generation of the configuration the backend has; a frame renders
    /// only when its stamp equals it.
    applied: SurfaceGeneration,
    visibility: SlotVisibility,
    /// Why the next rendered frame repaints the whole target, if it does:
    /// the slot was just attached, resized or shown again, or a frame of it
    /// failed.
    full_redraw: Option<FullReason>,
    /// The size the backend last refused, so a size refused again on every
    /// turn warns once. What became of the size is the slot's
    /// [`SlotSurface`], in its inbox.
    warned_size: Option<DeviceSize>,
    /// Whether the slot presents to a window's surface, which only its owner
    /// can replace.
    window: bool,
    /// The frame the slot draws again at each tick while its tracks move (ADR-0439 §3).
    tracked: Option<tracks::TrackedScene>,
    /// What the window shows of a moving scene; `None` for one at rest or with no track, and
    /// while nobody sees the window.
    tracks_seen: Option<tracks::TracksSeen>,
    /// The settle time of the tracks the owner was told last rest on the screen.
    rest_told: Option<TrackTime>,
    /// What the owner was last asked to draw the scene the slot shows again for.
    asked_to_redraw: redraw::AskedToRedraw,
    /// The slot's frames that settled with a GPU fault in a row (ADR-0460 §2).
    faults: verdict::FaultStreak,
}

/// The raster executor: owns the backend and every slot, and renders them on
/// one mutator (ADR-0305 §10).
///
/// Inline: the owner runs [`step`](RasterExecutor::step) after it sends. Dropping the
/// executor shuts it down.
pub struct RasterExecutor<B: RasterBackend> {
    backend: B,
    shared: Arc<SharedState>,
    /// The lifecycle queue; dropped once the executor stopped and drained it.
    lifecycle: Option<Receiver<Lifecycle>>,
    /// The host's wake: called once a turn wrote a settlement or moved the
    /// device's health, with no lock held and contained. Owner-local, as the
    /// inline executor is; the threaded placement asks `Send` of it at its
    /// spawn (ADR-0305 §11).
    wake: Box<dyn Fn()>,
    /// The time the device's rebuilds are paced on: the UI runtime's clock,
    /// so a manual one walks the backoff without sleeping.
    clock: Rc<dyn MonotonicClock>,
    /// The clock's last answer, which a read that panics falls back to.
    read_at: std::cell::Cell<web_time::Instant>,
    /// The context's device rebuilds (ADR-0305 §8).
    rebuilds: DeviceRebuilds,
    /// The rebuilds the slots' faulted draws asked for since a draw last
    /// presented (ADR-0460 §2).
    fault_rebuilds: verdict::FaultRebuilds,
    /// What a device request calls once it answered, from the thread that
    /// answered: the host's wake inline, the raster thread's doorbell
    /// threaded, so the next turn installs the device.
    device_answered: DeviceWaker,
    /// One request ID per device request, never reissued.
    request_ids: IdMint<NonZeroU64>,
    /// Whether the device was lost when the backend's report was last read
    /// into the shared record; `None` until it is first read and after a
    /// device was installed, so the next publication reads it again.
    report_read: std::cell::Cell<Option<bool>>,
    /// Since when no slot drew, until the backend's transient pools were given back.
    idle: idle::Idle,
    slots: Vec<Option<ExecutorSlot>>,
}

impl<B: RasterBackend> std::fmt::Debug for RasterExecutor<B> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RasterExecutor")
            .field("health", &self.shared.health())
            .field("device", &self.rebuilds.health())
            .field("slots", &self.slots.iter().flatten().count())
            .finish_non_exhaustive()
    }
}

impl<B: RasterBackend> RasterExecutor<B> {
    /// An inline executor over `backend`, and the owner's sender for it.
    ///
    /// `clock` paces the rebuilds of a lost device; `wake` is the host's: the
    /// executor calls it once a turn wrote a settlement or moved the device's
    /// health, with no lock held and contained. `device_answered` is the
    /// host's wake from another thread: a lost device's replacement is asked
    /// for on a worker, which calls it once the owner's next turn can install
    /// the device (ADR-0305 §8).
    #[must_use]
    pub fn new(
        backend: B,
        clock: Rc<dyn MonotonicClock>,
        wake: impl Fn() + 'static,
        device_answered: impl Fn() + Send + Sync + 'static,
    ) -> (Self, RasterSender) {
        let (lifecycle_tx, lifecycle) = bounded(LIFECYCLE_CAPACITY);
        let shared = Arc::new(SharedState::new(lifecycle_tx));
        let sender = RasterSender::new(Arc::clone(&shared));
        (
            Self::assemble(
                backend,
                clock.now(),
                clock,
                Box::new(wake),
                DeviceWaker::new(Arc::new(device_answered)),
                shared,
                lifecycle,
            ),
            sender,
        )
    }

    /// The executor over `shared`, on the thread that will turn it; `read_at`
    /// is the clock's first answer, read by the caller, so building runs no
    /// code the executor does not own.
    fn assemble(
        backend: B,
        read_at: web_time::Instant,
        clock: Rc<dyn MonotonicClock>,
        wake: Box<dyn Fn()>,
        device_answered: DeviceWaker,
        shared: Arc<SharedState>,
        lifecycle: Receiver<Lifecycle>,
    ) -> Self {
        Self {
            backend,
            shared,
            lifecycle: Some(lifecycle),
            wake,
            read_at: std::cell::Cell::new(read_at),
            clock,
            rebuilds: DeviceRebuilds::default(),
            fault_rebuilds: verdict::FaultRebuilds::default(),
            device_answered,
            request_ids: IdMint::new(),
            idle: idle::Idle::Released,
            report_read: std::cell::Cell::new(None),
            slots: Vec::new(),
        }
    }

    /// Whether the executor still takes commands.
    #[must_use]
    pub fn health(&self) -> ExecutorHealth {
        self.shared.health()
    }

    /// The backend, for a read that is not a command (an offscreen slot's
    /// readback).
    #[must_use]
    pub const fn backend(&self) -> &B {
        &self.backend
    }

    /// The backend, to arm a fault a test injects.
    #[cfg(test)]
    pub(crate) fn backend_mut(&mut self) -> &mut B {
        &mut self.backend
    }

    /// Render `scene`, which the caller lends for this call alone, into
    /// window slot `slot` in full and outside its frames: the development
    /// reload plugin's scene (ADR-0305 §10). Only the executor its owner
    /// holds has it, so a lent scene never crosses a thread. The caller turns
    /// the executor first, so the slot's newest size is applied.
    ///
    /// The slot's next frame draws in full, since the screen then shows a
    /// scene its frames never described. A surface the render lost moves the
    /// slot's generation as a frame's loss does, and one dropped asks the
    /// owner for another; a lost device is noted on the next turn. A panic
    /// is held as the slot's failure, for the owner to take, and nothing is
    /// shown.
    ///
    /// Answers [`PresentOutcome::NotShown`] without rendering for a slot
    /// that is not attached, not shown or not configured yet, and once the
    /// executor stopped.
    ///
    /// # Errors
    /// The backend's render error.
    pub fn render_immediate(
        &mut self,
        slot: SlotId,
        scene: &flui_layer::Scene,
        font_reset: FontReset,
    ) -> Result<PresentOutcome, Error> {
        if self.shared.health() != ExecutorHealth::Running {
            return Ok(PresentOutcome::NotShown);
        }
        let Self {
            backend,
            slots,
            shared,
            idle,
            clock,
            read_at,
            fault_rebuilds,
            ..
        } = self;
        let Some(held) = slots
            .get_mut(slot.index() as usize)
            .and_then(Option::as_mut)
            .filter(|held| held.id == slot)
        else {
            return Ok(PresentOutcome::NotShown);
        };
        held.owe_full(RESET);
        if !held.visibility.is_shown() || held.applied == SurfaceGeneration::ZERO {
            return Ok(PresentOutcome::NotShown);
        }
        let state = draw::DrawState {
            shared,
            rebuilds: fault_rebuilds,
        };
        let (drawn, after) = draw::draw(backend, held, state, |backend, id| {
            let outcome = backend.render_immediate(id, scene, font_reset)?;
            // A lent scene settles nothing, so no record takes its counters.
            Ok((outcome, None))
        });
        // A draw that reached the painter filled its pools, so the idle release
        // counts from it.
        let mut first = FirstPanic::new();
        if drawn.painted() {
            idle.drew(read_clock(&**clock, read_at, &mut first));
        }
        // The slot owes a full repaint whatever the outcome, a shown one included:
        // the screen shows a scene the slot's frames never described.
        let answer = match drawn {
            Drawn::Shown { outcome, .. } => Ok(outcome),
            Drawn::NotShown => Ok(PresentOutcome::NotShown),
            Drawn::Refused { error, loss, .. } => {
                surface_lost(&mut held.inbox.lock(), &mut held.applied, loss);
                Err(error)
            }
            Drawn::Panicked { payload, .. } => {
                hold(&held.inbox, SlotFailure::Panicked(payload), &mut first);
                Ok(PresentOutcome::NotShown)
            }
        };
        if let Some(payload) = after {
            hold(&held.inbox, SlotFailure::Panicked(payload), &mut first);
        }
        first.resume();
        answer
    }

    /// [`step_with`](Self::step_with) every tick that is due.
    pub fn step(&mut self) -> StepOutcome {
        self.step_with(Ticks::Due)
    }

    /// Apply everything sent since the last turn: the trim, then the
    /// lifecycle queue in order, then each slot's inbox and the ticks asked for
    /// of the scenes whose tracks move.
    ///
    /// Every command runs contained. A panic in a slot's command settles its
    /// frame [`FrameStatus::Retry`] and goes into the slot's record; a
    /// panic in the trim, a destructor or the host's wake is resumed once the
    /// turn's state is committed.
    pub fn step_with(&mut self, ticks: Ticks) -> StepOutcome {
        let mut outcome = StepOutcome::default();
        if self.shared.health() != ExecutorHealth::Running {
            return outcome;
        }
        let mut first = FirstPanic::new();
        let mut adopted = false;
        let mut refused_inboxes: smallvec::SmallVec<[Arc<SlotInbox>; 2]> =
            smallvec::SmallVec::new();
        if let shared::PendingMemoryBudget::Set(budget) = self.shared.take_memory_budget() {
            first.contain(|| self.backend.set_memory_budget(budget));
        }
        if let Some(level) = self.shared.take_trim() {
            first.contain(|| self.backend.reclaim(level));
        }
        while self.shared.work_goes_on()
            && let Some(message) = self
                .lifecycle
                .as_ref()
                .and_then(|queue| queue.try_recv().ok())
        {
            outcome.commands += 1;
            outcome.settled += match message {
                Lifecycle::Attach {
                    slot,
                    target,
                    config,
                    generation,
                    inbox,
                } => {
                    let settled = self.attach(
                        slot,
                        target,
                        config,
                        generation,
                        Arc::clone(&inbox),
                        &mut first,
                    );
                    if settled > 0 && self.attached(slot).is_none() {
                        refused_inboxes.push(inbox);
                    }
                    settled
                }
                Lifecycle::Release { slot } => {
                    self.release(slot, &mut first);
                    0
                }
                Lifecycle::Restore {
                    slot,
                    surface,
                    generation,
                } => {
                    self.restore(slot, surface, generation, &mut first);
                    0
                }
                Lifecycle::Detach { slot, inbox } => {
                    self.detach(slot, &inbox, &mut first);
                    0
                }
                Lifecycle::RetryDevice(device) => {
                    adopted |= self.adopt_device(device, &mut first);
                    0
                }
                Lifecycle::RegisterFragmentProgram(draws) => {
                    first.contain(|| {
                        if let Err(error) = self.backend.register_fragment_program(draws) {
                            tracing::warn!(
                                %error,
                                "raster executor: fragment program registration refused"
                            );
                        }
                    });
                    0
                }
                Lifecycle::UnregisterFragmentProgram(program) => {
                    first.contain(|| self.backend.unregister_fragment_program(&program));
                    0
                }
                Lifecycle::Snapshot {
                    slot,
                    ticket,
                    region,
                } => {
                    outcome.snapshots += self.start_snapshot(slot, ticket, region, &mut first);
                    0
                }
            };
        }
        // An owner that waits for the answer to one of them has it, and stands
        // still for none of the frames below.
        #[cfg(not(target_arch = "wasm32"))]
        let mut told = outcome.commands > 0 && self.shared.note_step();
        #[cfg(target_arch = "wasm32")]
        let mut told = false;
        // Poll pending snapshots before `recover_device`: a lost device must
        // answer `DeviceLost` for every in-flight map before an immediate
        // rebuild replaces the device (ADR-0472 §3).
        if self.shared.work_goes_on() && self.backend.has_pending_snapshots() {
            outcome.snapshots += self.poll_snapshots(&mut first);
        }
        let recovered = self.shared.work_goes_on() && self.recover_device(&mut first);
        let mut device_moved = adopted || recovered;
        // Whether a slot drew a frame or a tick this turn.
        let mut drew = false;
        // Cleared before polling the slots' scope events so an answer arriving
        // concurrently during the poll re-marks the obligation for the next
        // turn rather than being cleared unseen.
        self.shared.clear_late_answers();
        first.contain(|| self.backend.begin_turn());
        for index in 0..self.slots.len() {
            // An executor that died while a render held a slot renders nothing
            // more once that render returns: the owner gave its windows up, and
            // the stop that follows settles or drops what the inboxes hold
            // (ADR-0305 §9).
            if !self.shared.work_goes_on() {
                break;
            }
            told |= self.service_scope_events(index, &mut first);
            let serviced = self.service(index, ticks, &mut first);
            outcome.settled += serviced.settled;
            let ticked = self.tick(index, ticks, &mut first);
            outcome.ticks += usize::from(ticked.drawn);
            outcome.ticks_presented += usize::from(ticked.presented);
            told |= ticked.told;
            drew |= serviced.rendered || ticked.rendered;
        }
        first.contain(|| self.backend.end_turn());
        if self.shared.work_goes_on() {
            self.follow_idle(drew, &mut first);
        }
        // A loss this turn's own frames met is published now, so the owner
        // knows a rebuild is due without waiting for another turn to see it.
        if self.shared.work_goes_on() {
            device_moved |= self.note_loss(&mut first);
        }
        if self.shared.work_goes_on() && self.backend.has_pending_snapshots() {
            outcome.snapshots += self.poll_snapshots(&mut first);
        }
        if outcome.settled > 0 || outcome.snapshots > 0 || device_moved || told {
            // Only a wake that returned has asked every window for its
            // frame; the owner waives a window's in-flight floor only for
            // settlements announced so (ADR-0305 §5).
            if first.contain(|| (self.wake)()).is_some() {
                for slot in self.slots.iter().flatten() {
                    slot.inbox.lock().announce();
                }
                for inbox in &refused_inboxes {
                    inbox.lock().announce();
                }
            }
        }

        outcome.idle_release_at = self.idle_release_at();
        first.resume();
        outcome
    }

    /// Whether any snapshot buffer map is currently pending on this executor's
    /// backend (ADR-0472 §3).
    #[must_use]
    pub fn has_pending_snapshots(&self) -> bool {
        self.backend.has_pending_snapshots()
    }

    /// When the backend's transient pools are given back unless a slot draws
    /// first ([`StepOutcome::idle_release_at`]); `None` once given back, and
    /// before any slot drew.
    #[must_use]
    pub fn idle_release_at(&self) -> Option<web_time::Instant> {
        self.idle.due_at()
    }

    /// Give the backend's transient pools back at once, as the idle release
    /// does at its time, so that a test of another deadline reads an
    /// executor that owes none. Nothing for one that owes no release.
    #[cfg(feature = "testing")]
    pub fn release_idle_now(&mut self) {
        if self.idle.due_at().is_none() {
            return;
        }
        self.idle = idle::Idle::Released;
        self.backend.reclaim_transient();
    }

    /// Note a turn in which a slot drew, or give the backend's transient pools
    /// back once no slot has drawn for [`idle::IDLE_RECLAIM_AFTER`]. The clock
    /// is read only when a slot drew or a release is owed, so a turn of an
    /// executor that stands released reads nothing.
    fn follow_idle(&mut self, drew: bool, first: &mut FirstPanic) {
        if drew {
            let now = self.now(first);
            self.idle.drew(now);
        } else if self.idle.due_at().is_some() {
            let now = self.now(first);
            // Taken before the call, so a release that panics is not asked
            // again on every turn: the panic resumes once the turn committed.
            if self.idle.take_due(now) {
                first.contain(|| self.backend.reclaim_transient());
            }
        }
    }

    /// Stop: every send answers [`RasterSendError::Gone`] from now on, every
    /// slot is taken down, and every frame still pending settles
    /// [`FrameStatus::Failed`], those of slots whose attach was still
    /// queued included. Called by `Drop`; a second call does nothing.
    pub fn shutdown(&mut self) {
        // The queue goes at the first stop. A raster thread's owner marks the
        // shared state stopped before the thread drains, so the state alone
        // does not say whether this executor drained.
        if self.lifecycle.is_none() {
            return;
        }
        self.shared.shutdown();
        let mut first = FirstPanic::new();
        let mut settled = 0;
        // Every send that saw the executor running has queued its command by
        // now, and every later one answers `Gone`: draining the queue answers
        // every command a send accepted.
        let queue = self.lifecycle.take();
        for message in queue.iter().flat_map(Receiver::try_iter) {
            let inbox = match message {
                Lifecycle::Attach { inbox, target, .. } => {
                    // A window target's destructor can be user code.
                    first.contain(move || drop(target));
                    inbox
                }
                Lifecycle::Release { .. } => continue,
                Lifecycle::RetryDevice(device) => {
                    first.contain(move || drop(device));
                    continue;
                }
                Lifecycle::Restore { surface, .. } => {
                    first.contain(move || drop(surface));
                    continue;
                }
                Lifecycle::Detach { slot, inbox } => {
                    self.detach(slot, &inbox, &mut first);
                    inbox
                }
                Lifecycle::RegisterFragmentProgram(_)
                | Lifecycle::UnregisterFragmentProgram(_)
                | Lifecycle::Snapshot { .. } => {
                    continue;
                }
            };
            settled += close(&inbox, &mut first);
        }
        drop(queue);
        // A dead executor still takes its slots down here, the one backend
        // call it makes after the call it died during: the surfaces go with
        // their slots, and a call that wedges again is covered by the owner,
        // which settles what the inboxes hold (ADR-0305 §9).
        for entry in &mut self.slots {
            if let Some(slot) = entry.take() {
                first.contain(|| self.backend.detach(slot.id));
                crate::pulse::beat();
                settled += close(&slot.inbox, &mut first);
            }
        }
        if settled > 0 {
            first.contain(|| (self.wake)());
        }
        first.resume();
    }

    fn attach(
        &mut self,
        slot: SlotId,
        target: SlotTarget,
        config: SlotConfig,
        generation: SurfaceGeneration,
        inbox: Arc<SlotInbox>,
        first: &mut FirstPanic,
    ) -> usize {
        let mut caught = FirstPanic::new();
        let window = matches!(target, SlotTarget::Window(_));
        let failure = match caught.contain(|| self.backend.attach(slot, target, config)) {
            Some(Ok(())) => None,
            Some(Err(error)) => Some(SlotFailure::Refused(error)),
            None => {
                Some(SlotFailure::Panicked(caught.into_payload().expect(
                    "BUG: a contained call that did not return holds its panic",
                )))
            }
        };
        let Some(failure) = failure else {
            let woken = self.device_answered.clone();
            let shared = Arc::clone(&self.shared);
            let waker = SlotFrameWaker::new(Arc::new(move || {
                shared.note_late_answer();
                woken.wake();
            }));
            first.contain(|| self.backend.set_slot_waker(slot, waker));
            inbox.lock().phase = SlotPhase::Attached;
            let index = slot.index() as usize;
            if self.slots.len() <= index {
                self.slots.resize_with(index + 1, || None);
            }
            self.slots[index] = Some(ExecutorSlot {
                id: slot,
                inbox,
                applied: generation,
                visibility: config.visibility,
                full_redraw: Some(FullReason::FirstFrame),
                warned_size: None,
                window,
                tracked: None,
                tracks_seen: None,
                rest_told: None,
                asked_to_redraw: redraw::AskedToRedraw::default(),
                faults: verdict::FaultStreak::default(),
            });
            return 0;
        };
        let cause = cause(&failure);
        // A frame sent before the refusal was visible settles here; later
        // ones are refused at send.
        let (frame, extra) = {
            let mut state = inbox.lock();
            state.phase = SlotPhase::Refused;
            let extra = state.hold_failure(failure);
            let frame = state.frame.take().map(|(frame, _queued_at)| frame);
            if let Some(frame) = frame.as_ref() {
                state.settle(frame, FrameStatus::Failed, None, None, None);
            }
            drop(state);
            (frame, extra)
        };
        let settled = usize::from(frame.is_some());
        retire(frame, extra, first);
        report(Report::Refused { slot, cause }, first);
        settled
    }

    /// Adopt `device`, the owner's probe's answer to a retry (ADR-0305 §8);
    /// answers `true`, which wakes the owner: the retry is served and every
    /// window wants a surface, whether or not the adoption returned.
    ///
    /// Every device sent is adopted, in the order sent, whatever the health
    /// it meets: the owner makes its windows' surfaces with the factory of
    /// the last device it sent, so the context's instance has to be that
    /// device's. The owner sends one only for a device it read given up and
    /// with no retry of its own still unserved (ADR-0267), which the
    /// device's record counts ([`DeviceRetryStats`](crate::device::DeviceRetryStats)).
    ///
    /// Adopting drops every window's surface, made on the instance the
    /// device's replaces, so each window slot asks its owner for another;
    /// an adoption that panics part way asks the same, since what surfaces
    /// it left are not the ones the owner's factory now makes. Its device
    /// stays lost and the retry is counted unadopted: a streak given up
    /// stays given up, and the owner tells the application so, and any
    /// other is rebuilt on the backoff.
    fn adopt_device(&mut self, device: crate::device::GpuDevice, first: &mut FirstPanic) -> bool {
        let adopted = first.contain(|| self.backend.adopt_device(device));
        let was_adopted = adopted.is_some();
        for slot in self.slots.iter().flatten().filter(|slot| slot.window) {
            let mut state = slot.inbox.lock();
            // A restore already on its way was made with the probe's factory
            // and replaces the dropped surface.
            state.surface = state.surface.on(SurfaceEvent::SurfaceDropped);
        }
        if let Some(refused) = adopted {
            self.rebuilds.recovered();
            // Restamped before the health says the device renders, as after
            // a rebuild, so no owner stamps a frame for the old device after
            // reading it.
            self.after_rebuild(refused, first);
        }
        let now = self.now(first);
        let _published = self.publish_device(
            None,
            Some(ServedRetry {
                adopted: was_adopted,
            }),
            now,
            first,
        );
        if was_adopted {
            report(Report::DeviceRebuilt, first);
        }
        true
    }

    /// See whether the device is lost, ask for its replacement when its
    /// backoff allows, install the replacement once the request answered,
    /// and publish the device's health; answers whether the health moved, so
    /// the owner is woken to read it.
    ///
    /// The request is answered off this thread (ADR-0305 §8): the turn that
    /// starts it does not wait, and the turn after the answer's wake installs
    /// it. A request that fails, answers no device or panics on its worker
    /// counts toward the backoff, from when its answer was taken. Its error
    /// waits in the device's record for the owner; its panic is resumed at
    /// the end of the turn, once every slot is served.
    fn recover_device(&mut self, first: &mut FirstPanic) -> bool {
        let before = self.rebuilds.health();
        let lost = self.backend.is_device_lost();
        let mut rebuilt = false;
        if lost {
            self.rebuilds.note_lost();
        } else if before.is_lost() {
            // The backend renders again without an installed device this
            // executor saw succeed (one that panicked after its device was in
            // place): the slots are restamped all the same, so "healthy after
            // lost" always means every frame stamped before the loss is
            // refused. A request still under way is dropped with the streak.
            self.rebuilds.recovered();
            self.after_rebuild(Vec::new(), first);
            rebuilt = true;
        }
        let mut failure = None;
        let mut failed = None;
        let mut now = self.now(first);
        if self.rebuilds.is_due(now) {
            if !self.backend.can_request_devices() {
                // No request can be answered here: give up at once instead of
                // walking the backoff (the web, ADR-0305 §8).
                self.rebuilds.give_up();
                failure = Some(Error::DeviceRequestRefused {
                    cause: DeviceRequestRefusal::NotOnThisBackend,
                });
                failed = Some(FailedRebuild::GivenUp);
            } else if let Ok(raw) = self.request_ids.next() {
                let ticket = DeviceRequestId::new(raw);
                let answered = self.device_answered.clone();
                match first.contain(|| self.backend.request_device(ticket, answered)) {
                    Some(Ok(())) => {
                        // The deadline counts from once the request is with
                        // its worker: the adapter, asked on this thread, may
                        // itself have taken long.
                        now = self.now(first);
                        self.rebuilds.note_requested(ticket, now);
                    }
                    Some(Err(error)) => {
                        failure = Some(error);
                        now = self.now(first);
                        failed = Some(self.rebuilds.record_failure(now));
                    }
                    None => {
                        now = self.now(first);
                        failed = Some(self.rebuilds.record_failure(now));
                    }
                }
            } else {
                // Every ticket was spent: no request can be told from an
                // earlier one, so none starts.
                self.rebuilds.give_up();
                failure = Some(Error::DeviceRequestRefused {
                    cause: DeviceRequestRefusal::TicketsExhausted,
                });
                failed = Some(FailedRebuild::GivenUp);
            }
        }
        // A request answered at once (a backend that asks on this thread) is
        // installed in the turn that started it.
        if let Some(ticket) = self.rebuilds.requested() {
            match first.contain(|| self.backend.install_requested_device(ticket)) {
                Some(None) if self.rebuilds.is_request_overdue(now) => {
                    // The driver hangs inside the request: the attempt fails,
                    // and its worker is left to end on its own.
                    failure = Some(Error::DeviceRequestRefused {
                        cause: DeviceRequestRefusal::Overdue,
                    });
                    failed = Some(self.rebuilds.record_failure(now));
                }
                Some(None) => {}
                Some(Some(Ok(refused))) => {
                    self.rebuilds.recovered();
                    // The slots are restamped before the health says the
                    // device renders, so no owner stamps a frame for the old
                    // device after reading it.
                    self.after_rebuild(refused, first);
                    rebuilt = true;
                }
                Some(Some(Err(error))) => {
                    failure = Some(error);
                    now = self.now(first);
                    failed = Some(self.rebuilds.record_failure(now));
                }
                None => {
                    now = self.now(first);
                    failed = Some(self.rebuilds.record_failure(now));
                }
            }
            if failed.is_some() && !self.backend.is_device_lost() {
                // The install failed with its new device in place: the slots
                // are restamped before this turn serves them, as after an
                // install that succeeded.
                self.rebuilds.recovered();
                self.after_rebuild(Vec::new(), first);
                rebuilt = true;
            }
        }
        let after = self.publish_device(failure, None, now, first);
        if lost && !before.is_lost() {
            report(Report::DeviceLost, first);
        }
        if let Some(failed) = failed {
            report(Report::RebuildFailed(failed, after), first);
        } else if rebuilt {
            report(Report::DeviceRebuilt, first);
        }
        before != after || rebuilt
    }

    /// See whether this turn's frames lost the device while it was published
    /// healthy, and publish the loss with its rebuild due now; answers
    /// whether it did.
    fn note_loss(&mut self, first: &mut FirstPanic) -> bool {
        if self.rebuilds.health().is_lost() || !self.backend.is_device_lost() {
            return false;
        }
        self.rebuilds.note_lost();
        let now = self.now(first);
        let _published = self.publish_device(None, None, now, first);
        report(Report::DeviceLost, first);
        true
    }

    /// The clock's time, read under containment: the clock is the owner's
    /// code, and a read that panics answers the last time it gave, so the
    /// turn still publishes the device's record and wakes its owner before
    /// the panic is resumed.
    fn now(&self, first: &mut FirstPanic) -> web_time::Instant {
        read_clock(&*self.clock, &self.read_at, first)
    }

    /// Write the device's health, its next attempt, a new failure and a
    /// retry this turn served into the record the owner reads, in one
    /// critical section; answers the health written. The failure it replaces
    /// is dropped outside the lock and contained.
    fn publish_device(
        &self,
        failure: Option<Error>,
        served: Option<ServedRetry>,
        now: web_time::Instant,
        first: &mut FirstPanic,
    ) -> DeviceHealth {
        let health = self.rebuilds.health();
        let retry_at = self.rebuilds.next_attempt_at(now);
        // Read again only when the device was lost or found since the last
        // read, or another was installed: a turn that moves nothing
        // allocates nothing. A backend whose report panics publishes none.
        let lost = health.is_lost();
        let report = (self.report_read.get() != Some(lost)).then(|| {
            self.report_read.set(Some(lost));
            if lost {
                None
            } else {
                first.contain(|| self.backend.device_report()).flatten()
            }
        });
        let replaced = {
            let mut record = self.shared.device();
            record.snapshot.health = health;
            record.snapshot.retry_at = retry_at;
            if let Some(report) = report {
                record.report = report;
            }
            if let Some(ServedRetry { adopted }) = served {
                let retries = &mut record.snapshot.retries;
                retries.served = retries.served.saturating_add(1);
                retries.unadopted = retries.unadopted.saturating_add(u64::from(!adopted));
            }
            let replaced = match failure {
                Some(error) => record.failure.replace(error),
                None => None,
            };
            drop(record);
            replaced
        };
        if let Some(error) = replaced {
            let _dropped = first.contain(move || drop(error));
        }
        health
    }

    /// The device was rebuilt: every frame stamped before it is refused on
    /// its generation, as after a restore, and every slot redraws in full. A
    /// size the lost device refused is the new device's to answer, and is
    /// pending again; a size still pending keeps its barrier, since only a
    /// size the backend accepts authorises frames laid out for it. A slot
    /// the new device cannot present to waits for a new surface from its
    /// owner, and one over its size limit for a size that fits.
    ///
    /// `refused` names the slots the backend could not configure on the new
    /// device; it is empty when the device came back without that answer (a
    /// rebuild that panicked or failed with its device in place).
    fn after_rebuild(&mut self, refused: Vec<(SlotId, Error)>, first: &mut FirstPanic) {
        // The new device draws with a new painter.
        self.shared.note_painter_reset();
        // The installed device may be another adapter's.
        self.report_read.set(None);
        for slot in self.slots.iter_mut().flatten() {
            slot.owe_full(RESET);
            // A fault of the old device does not count against the new one.
            slot.faults.reset();
            let mut state = slot.inbox.lock();
            state.surface = state.surface.on(SurfaceEvent::DeviceRebuilt);
            slot.asked_to_redraw.device_rebuilt(&mut state.redraw_owed);
        }
        for (id, error) in refused {
            let Some(slot) = self.attached(id) else {
                let _dropped = first.contain(move || drop(error));
                continue;
            };
            let extra = {
                let mut state = slot.inbox.lock();
                // A slot over the new device's limit, window or offscreen,
                // keeps its target and waits for a size that fits; a window
                // slot dropped its surface or failed to configure it, and the
                // owner makes another.
                if let Some(size) = over_limit(&error) {
                    state.surface = state.surface.on(SurfaceEvent::OverLimit(size));
                } else if slot.window {
                    state.surface = state.surface.on(SurfaceEvent::SurfaceDropped);
                }
                state.hold_failure(SlotFailure::Refused(error))
            };
            retire(None, extra, first);
            report(
                Report::Refused {
                    slot: id,
                    cause: "refused",
                },
                first,
            );
        }
        // Minted once the new device's answers are in: a size it refused is
        // not settled, so its new generation authorises no frame.
        for slot in self.slots.iter_mut().flatten() {
            let mut state = slot.inbox.lock();
            // A window slot that never had a size has no frame to refuse.
            if state.generation != SurfaceGeneration::ZERO {
                state.generation = state.generation.next();
                if state.surface.size.is_settled() {
                    slot.applied = state.generation;
                }
            }
        }
    }

    fn start_snapshot(
        &mut self,
        slot: SlotId,
        ticket: SnapshotTicket,
        region: Option<flui_foundation::geometry::DeviceRect>,
        first: &mut FirstPanic,
    ) -> usize {
        if self.attached(slot).is_none() {
            return 0;
        }
        let now = self.now(first);
        let wake_target = self.device_answered.clone();
        let waker = SnapshotWaker::new(Arc::new(move || wake_target.wake()));
        let mut caught = FirstPanic::new();
        let started = caught.contain(|| {
            self.backend
                .start_snapshot(slot, ticket, region, now, waker)
        });
        let Some(held) = self.attached(slot) else {
            return 0;
        };
        match started {
            Some(Some(answer)) => {
                held.inbox
                    .lock()
                    .snapshots
                    .push(SnapshotOutcome { ticket, answer });
                1
            }
            Some(None) => 0,
            None => {
                held.inbox.lock().snapshots.push(SnapshotOutcome {
                    ticket,
                    answer: SnapshotAnswer::Refused(SnapshotRefusal::NoImage),
                });
                hold_panic(&held.inbox, caught, first);
                1
            }
        }
    }

    fn poll_snapshots(&mut self, first: &mut FirstPanic) -> usize {
        let now = self.now(first);
        let mut ready = Vec::new();
        let _still_pending = first.contain(|| self.backend.poll_snapshots(now, &mut ready));
        let mut written = 0;
        for (slot, outcome) in ready {
            if let Some(held) = self.attached(slot) {
                held.inbox.lock().snapshots.push(outcome);
                written += 1;
            }
        }
        written
    }

    fn detach(&mut self, slot: SlotId, inbox: &SlotInbox, first: &mut FirstPanic) {
        let index = slot.index() as usize;
        if self
            .slots
            .get(index)
            .and_then(Option::as_ref)
            .is_some_and(|held| held.id == slot)
        {
            self.slots[index] = None;
            first.contain(|| self.backend.detach(slot));
            crate::pulse::beat();
        }
        // The pending frame leaves with its presentation, unsettled.
        let frame = {
            let mut state = inbox.lock();
            state.phase = SlotPhase::Detached;
            state.in_flight = 0;
            state.frame.take().map(|(frame, _queued_at)| frame)
        };
        retire(frame, None, first);
    }

    /// The attached slot `slot` names; `None` for a stale or refused one.
    fn attached(&mut self, slot: SlotId) -> Option<&mut ExecutorSlot> {
        self.slots
            .get_mut(slot.index() as usize)
            .and_then(Option::as_mut)
            .filter(|held| held.id == slot)
    }

    fn release(&mut self, slot: SlotId, first: &mut FirstPanic) {
        let Self { backend, slots, .. } = self;
        let Some(held) = slots
            .get_mut(slot.index() as usize)
            .and_then(Option::as_mut)
            .filter(|held| held.id == slot)
        else {
            return;
        };
        held.owe_full(RESET);
        let mut caught = FirstPanic::new();
        let released = caught.contain(|| backend.release(slot)).is_some();
        // Counted once the backend let go of the surface, or panicked at it: an owner
        // that waits gives the window's surface back now.
        let mut state = held.inbox.lock();
        state.pending_releases = state.pending_releases.saturating_sub(1);
        drop(state);
        if !released {
            hold_panic(&held.inbox, caught, first);
        }
    }

    fn restore(
        &mut self,
        slot: SlotId,
        surface: crate::PendingSurface,
        generation: SurfaceGeneration,
        first: &mut FirstPanic,
    ) {
        if self.attached(slot).is_none() {
            // The slot was refused or detached: the surface leaves with it.
            first.contain(move || drop(surface));
            return;
        }
        let Self { backend, slots, .. } = self;
        let held = slots[slot.index() as usize]
            .as_mut()
            .expect("BUG: the slot was found attached above");
        // The restore answers for every frame stamped before it, whatever its
        // outcome: a refused or panicked one leaves the slot released, whose
        // frames settle not shown. It authorises its generation only while
        // that is still the slot's newest: a loss settled after the restore
        // was sent minted (and, without a barrier, authorised) a newer one,
        // which the restored surface serves. A size still pending or refused
        // keeps its barrier: the restored surface is configured at the size
        // the slot has, and only a size the backend accepts authorises frames
        // laid out for a newer one.
        // It is authorised once the backend answered: a restore over the size
        // limit leaves the size refused, and frames stamped for it stale.
        held.owe_full(FullReason::SurfaceChanged);
        let mut caught = FirstPanic::new();
        let answer = caught.contain(|| backend.restore(slot, surface));
        let (event, failure) = match answer {
            Some(Ok(())) => (SurfaceEvent::Restored, None),
            // A size over the device's limit keeps the surface, as after a
            // rebuild: the slot waits for a size that fits, not for another
            // surface.
            Some(Err(error)) => (
                over_limit(&error).map_or(SurfaceEvent::RestoreRefused, SurfaceEvent::OverLimit),
                Some(error),
            ),
            // The newest restore was not refused: it panicked, which the
            // owner hears as the slot's held panic, and the slot still wants
            // a surface.
            None => (SurfaceEvent::RestorePanicked, None),
        };
        let (settled, extra) = {
            let mut state = held.inbox.lock();
            state.pending_restores = state.pending_restores.saturating_sub(1);
            // Do not clobber a newer `Restore` that arrived while this one ran
            // (`Restore #1 -> Release -> Restore #2`).
            if state.pending_restores == 0 {
                state.surface = state.surface.on(event);
            }
            let settled = state.generation == generation && state.surface.size.is_settled();
            let extra = match failure {
                Some(error) => state.hold_failure(SlotFailure::Refused(error)),
                None => None,
            };
            drop(state);
            (settled, extra)
        };
        if settled {
            held.applied = generation;
        }
        if event == SurfaceEvent::RestorePanicked {
            hold_panic(&held.inbox, caught, first);
            return;
        }
        let refused = matches!(
            event,
            SurfaceEvent::RestoreRefused | SurfaceEvent::OverLimit(_)
        );
        retire(None, extra, first);
        if refused {
            report(
                Report::Refused {
                    slot,
                    cause: "refused",
                },
                first,
            );
        }
    }

    /// Apply slot `index`'s pending changes and render its pending frame;
    /// answers what it settled and whether the backend drew the frame.
    fn service(&mut self, index: usize, ticks: Ticks, first: &mut FirstPanic) -> Serviced {
        let Self {
            backend,
            slots,
            shared,
            clock,
            fault_rebuilds,
            ..
        } = self;
        let Some(slot) = slots.get_mut(index).and_then(Option::as_mut) else {
            return Serviced::default();
        };
        // Once the executor died (a call below wedged past the owner's
        // deadline, then returned) no further backend call of this service
        // runs: the owner gave its windows up (ADR-0305 §9).
        let died = || !shared.work_goes_on();
        let (
            size,
            generation,
            restoring,
            visibility,
            (color, subpixels),
            (latency, swap_mode, debug_overlays),
            frame,
            queued_at,
        ) = {
            let mut state = slot.inbox.lock();
            // While a newer `Lifecycle::Restore` is queued (not yet drained by
            // this turn), leave pending resize and frames for that surface in
            // the inbox so `service` never resizes the old surface or advances
            // `slot.applied` past the unexecuted restore.
            let restoring = state.pending_restores > 0;
            // A full ring holds the next frame where it is.
            let (frame, queued_at) = if !restoring && state.settlements.len() < slot.inbox.depth {
                state.frame.take().unzip()
            } else {
                (None, None)
            };
            (
                pending_size(state.surface.size),
                state.generation,
                restoring,
                state.visibility.take(),
                (state.color.take(), state.subpixels.take()),
                (
                    state.latency.take(),
                    state.swap_mode.take(),
                    state.debug_overlays.take(),
                ),
                frame,
                queued_at,
            )
        };
        let inbox_wait_us = queued_at.map_or(0, |at| {
            u64::try_from(at.elapsed().as_micros()).unwrap_or(u64::MAX)
        });
        if let Some(visibility) = visibility {
            if !slot.visibility.is_shown() && visibility.is_shown() {
                slot.owe_full(RESET);
            }
            if !visibility.is_shown() {
                slot.tracks_seen = None;
            }
            slot.visibility = visibility;
            if !died() {
                let mut caught = FirstPanic::new();
                if caught
                    .contain(|| backend.set_visibility(slot.id, visibility))
                    .is_none()
                {
                    hold_panic(&slot.inbox, caught, first);
                }
            }
        }
        if let Some(latency) = latency
            && !died()
        {
            let mut caught = FirstPanic::new();
            if caught
                .contain(|| backend.set_frame_latency(slot.id, latency))
                .is_none()
            {
                hold_panic(&slot.inbox, caught, first);
            }
        }
        if let Some(mode) = swap_mode
            && !died()
        {
            let mut caught = FirstPanic::new();
            if caught
                .contain(|| backend.set_swap_mode(slot.id, mode))
                .is_none()
            {
                hold_panic(&slot.inbox, caught, first);
            }
        }
        if let Some(overlays) = debug_overlays
            && !died()
        {
            let mut caught = FirstPanic::new();
            match caught.contain(|| backend.set_debug_overlays(slot.id, overlays)) {
                Some(Ok(())) => {}
                Some(Err(error)) => {
                    let extra = slot.inbox.lock().hold_failure(SlotFailure::Refused(error));
                    retire(None, extra, first);
                }
                None => hold_panic(&slot.inbox, caught, first),
            }
        }
        if let Some(order) = subpixels
            && !died()
        {
            let mut caught = FirstPanic::new();
            if caught
                .contain(|| backend.set_subpixels(slot.id, order))
                .is_none()
            {
                hold_panic(&slot.inbox, caught, first);
            }
        }
        if let Some(color) = color
            && !died()
        {
            let mut caught = FirstPanic::new();
            match caught.contain(|| backend.set_display_color(slot.id, color)) {
                Some(Ok(())) => slot.owe_full(FullReason::SurfaceChanged),
                Some(Err(error)) => {
                    let extra = slot.inbox.lock().hold_failure(SlotFailure::Refused(error));
                    retire(None, extra, first);
                }
                None => hold_panic(&slot.inbox, caught, first),
            }
        }
        let mut failure = None;
        // A resize that panicked or failed for any reason but its size stays
        // pending, so the next turn retries it: the owner already stamps
        // frames with the generation it minted. A size past the device's
        // limit is not retried: the slot keeps its configuration until the
        // owner sends another size or the device is rebuilt.
        let mut answer = None;
        let mut resize_report = None;
        if let Some(size) = size
            && !restoring
            && !died()
        {
            let mut caught = FirstPanic::new();
            match caught.contain(|| backend.resize(slot.id, size)) {
                Some(Ok(())) => {
                    slot.applied = generation;
                    slot.warned_size = None;
                    slot.owe_full(FullReason::SurfaceChanged);
                    answer = Some(SurfaceEvent::Resized(size));
                }
                Some(Err(error)) => {
                    // Only a size past the device's limit is refused for
                    // good; any other error is the surface's or the moment's,
                    // and the size stays pending for the next turn.
                    let refused = over_limit(&error) == Some(size);
                    if refused {
                        answer = Some(SurfaceEvent::SizeRefused(size));
                    }
                    // One warning a size, however often it is refused.
                    if slot.warned_size.replace(size) != Some(size) {
                        resize_report = Some(Report::ResizeRefused {
                            slot: slot.id,
                            retried: !refused,
                        });
                    }
                    failure = Some(SlotFailure::Refused(error));
                }
                None => {
                    failure = caught.into_payload().map(SlotFailure::Panicked);
                }
            }
        }
        // A frame's texture updates apply whether or not it is shown: a
        // retirement releases memory, and a hidden slot's next frame draws
        // the newest image. A panic joins this turn's failure: the first of
        // the resize's, the textures' and the render's is the one held, or
        // the first panic in place of a refusal before it (`join`).
        let mut frame = frame;
        let mut discarded = None;
        let textures_report = frame.as_mut().and_then(|frame| {
            let updates = std::mem::take(&mut frame.textures);
            if updates.is_empty() || died() {
                return None;
            }
            let mut caught = FirstPanic::new();
            match caught.contain(|| backend.apply_textures(slot.id, updates)) {
                Some(Ok(())) => None,
                Some(Err(error)) => Some(Report::TexturesRefused {
                    slot: slot.id,
                    error,
                }),
                None => {
                    let panicked = caught.into_payload().map(SlotFailure::Panicked);
                    discarded = join(&mut failure, panicked);
                    None
                }
            }
        });
        let Some(frame) = frame else {
            let extra = {
                let mut state = slot.inbox.lock();
                // The answer counts only while no newer size was sent since the
                // one answered: a newer one stays pending for the next turn.
                if let Some(answer) = answer
                    && state.generation == generation
                {
                    state.surface = state.surface.on(answer);
                }
                let extra = match failure {
                    Some(failure) => state.hold_failure(failure),
                    None => None,
                };
                drop(state);
                extra
            };
            retire(None, extra, first);
            retire(None, discarded, first);
            report_each([resize_report, textures_report], first);
            return Serviced::default();
        };
        // A call before the render that the executor died during (a resize or a
        // texture upload that wedged) does not reach the window the owner gave
        // up: the frame settles failed, in its slot's order (ADR-0305 §9).
        let sampling = tracks::Sampling::of(&frame, slot.shows_tick(), ticks, &**clock, first);

        let previous = slot.forget_tracks();
        let drawn = if died() {
            Err(Undrawn::Died)
        } else {
            render(
                backend,
                slot,
                draw::DrawState {
                    shared,
                    rebuilds: fault_rebuilds,
                },
                &frame,
                inbox_wait_us,
                sampling.at,
            )
        };
        let (drawn, after) = match drawn {
            Ok((drawn, after)) => (Ok(drawn), after),
            Err(undrawn) => (Err(undrawn), None),
        };
        let rendered = drawn.as_ref().is_ok_and(Drawn::painted);
        let owes_redraw = match drawn {
            Ok(Drawn::Shown { owes_redraw, .. }) => owes_redraw,
            _ => None,
        };
        let fault = drawn.as_ref().ok().and_then(Drawn::fault);
        // A frame that settles without a present, other than one a dead
        // executor never drew, holds nothing back on a host that waits for the
        // frame under way: told before the settlement wakes the window.
        let settled = match &drawn {
            Ok(Drawn::Shown {
                outcome: PresentOutcome::Presented,
                ..
            })
            | Err(Undrawn::Died) => None,
            Ok(Drawn::Shown { .. }) => Some(SettledFrames::Unchanged(frame.stamp)),
            _ => Some(SettledFrames::Undrawn(frame.stamp)),
        };
        let mut render_report = None;
        let mut discarded_render = None;
        let (verdict, counters, surface_loss) = match drawn {
            Ok(Drawn::Shown {
                outcome: PresentOutcome::Presented,
                counters,
                ..
            }) => {
                slot.full_redraw = None;
                (FrameStatus::Presented, counters, SurfaceLoss::Kept)
            }
            Ok(Drawn::Shown { counters, .. }) => {
                (FrameStatus::NoPresent, counters, SurfaceLoss::Kept)
            }
            Ok(Drawn::NotShown) | Err(Undrawn::Hidden) => {
                (FrameStatus::NotShown, None, SurfaceLoss::Kept)
            }
            Ok(Drawn::Refused {
                error,
                verdict,
                loss,
            }) => {
                render_report = Some(Report::FrameFailed {
                    slot: slot.id,
                    error,
                    verdict,
                });
                (verdict, None, loss)
            }
            Ok(Drawn::Panicked {
                payload, verdict, ..
            }) => {
                discarded_render = join(&mut failure, Some(SlotFailure::Panicked(payload)));
                (verdict, None, SurfaceLoss::Kept)
            }
            Err(Undrawn::Stale { stamped }) => {
                render_report = Some(Report::Stale {
                    slot: slot.id,
                    stamped,
                    applied: slot.applied,
                });
                (FrameStatus::SurfaceStale, None, SurfaceLoss::Kept)
            }
            Err(Undrawn::Died) => (FrameStatus::Failed, None, SurfaceLoss::Kept),
        };
        // A backend call after the render (the fault an unwound frame left, the
        // device's loss) that panicked follows the render's own failure.
        let discarded_after = join(&mut failure, after.map(SlotFailure::Panicked));
        let presented = matches!(verdict, FrameStatus::Presented | FrameStatus::NoPresent);
        // The GPU times this frame's render read back for earlier frames,
        // taken before the lock, since a backend is not called under it. The
        // newest the record can hold are kept, the oldest first. A backend
        // answers a few per frame; one that keeps answering is cut off at
        // `GPU_TIMES_PER_FRAME`, and the panic of one that panics is held for
        // the owner, as a render's is.
        let mut gpu_times = [None; inbox::UNDRAINED_GPU_TIMES];
        let mut caught = FirstPanic::new();
        let taken = caught.contain(|| {
            for _ in 0..GPU_TIMES_PER_FRAME {
                let Some(time) = backend.take_gpu_time(slot.id) else {
                    break;
                };
                gpu_times.rotate_left(1);
                gpu_times[inbox::UNDRAINED_GPU_TIMES - 1] = Some(time);
            }
        });
        let discarded_gpu_times = match taken {
            Some(()) => None,
            None => join(
                &mut failure,
                caught.into_payload().map(SlotFailure::Panicked),
            ),
        };
        let mut caught = FirstPanic::new();
        let told = match settled {
            Some(settled) => caught.contain(|| backend.frame_not_presented(slot.id, settled)),
            None => Some(()),
        };
        let discarded_notice = match told {
            Some(()) => None,
            None => join(
                &mut failure,
                caught.into_payload().map(SlotFailure::Panicked),
            ),
        };
        // What a presented frame was presented with (ADR-0462 §3), read
        // before the lock as every backend call here is.
        let mut caught = FirstPanic::new();
        let granted = if verdict == FrameStatus::Presented {
            caught.contain(|| backend.present_grant(slot.id))
        } else {
            Some(None)
        };
        let discarded_grant = match granted {
            Some(_) => None,
            None => join(
                &mut failure,
                caught.into_payload().map(SlotFailure::Panicked),
            ),
        };
        let granted = granted.flatten();
        let passed_over = match (verdict, frame.cadence, sampling.settles) {
            (FrameStatus::Presented, Some(cadence), Some(settles)) => {
                slot.shows_tracks(cadence, sampling.at, settles)
            }
            // The picture stands for this time too, so no tick up to it was missed.
            (FrameStatus::NoPresent, Some(cadence), Some(settles)) => {
                let _unseen = slot.shows_tracks(cadence, sampling.at, settles);
                0
            }
            // A scene with no track has no time on their timeline.
            (FrameStatus::Presented | FrameStatus::NoPresent, ..) => {
                slot.tracks_seen = None;
                0
            }
            _ => 0,
        };
        let extra = {
            let mut state = slot.inbox.lock();
            // The answer counts only while no newer size was sent since the
            // one answered: a newer one stays pending for the next turn.
            if let Some(answer) = answer
                && state.generation == generation
            {
                state.surface = state.surface.on(answer);
            }
            surface_lost(&mut state, &mut slot.applied, surface_loss);
            for time in gpu_times.into_iter().flatten() {
                state.hold_gpu_time(time);
            }
            // Held before the settlement, which carries the mark of every
            // panic held since the slot's last one.
            let extra = failure.and_then(|failure| state.hold_failure(failure));
            state.count_ticks(0, passed_over);
            state.tracks_cut &= !presented;
            // A moving scene is drawn again at its next tick, which asks for nobody.
            if verdict == FrameStatus::Presented {
                slot.asked_to_redraw.presented(
                    frame.scene.version().id(),
                    owes_redraw.filter(|_| sampling.moving.is_none()),
                    &mut state.redraw_owed,
                );
            }
            state.settle(&frame, verdict, counters.as_ref(), fault, granted);
            extra
        };
        if presented
            && sampling.moving.is_none()
            && let Some(settles) = sampling.settles
        {
            slot.tracks_rest(frame.stamp, sampling.at, settles);
        }
        // A frame shown with a track still moving stays with the slot, which draws it again
        // at each tick; any other is retired, as the scene it replaced is.
        match sampling.moving {
            Some((cadence, settles)) if presented => {
                slot.tracked = Some(tracks::TrackedScene {
                    frame,
                    cadence,
                    settles,
                    passed: sampling.at,
                    asks_again: None,
                });
                retire(None, extra, first);
            }
            _ => retire(Some(frame), extra, first),
        }
        retire(previous, None, first);
        retire(None, discarded, first);
        retire(None, discarded_render, first);
        retire(None, discarded_after, first);
        retire(None, discarded_gpu_times, first);
        retire(None, discarded_notice, first);
        retire(None, discarded_grant, first);
        report_each([resize_report, textures_report, render_report], first);
        Serviced {
            settled: 1,
            rendered,
        }
    }

    /// Drain and apply `slot`'s resolved asynchronous GPU error-scope events
    /// (browser WebGPU, ADR-0460 §1, §2); answers whether any late fault
    /// updated the slot's record for the owner.
    fn service_scope_events(&mut self, index: usize, first: &mut FirstPanic) -> bool {
        let Self {
            backend,
            slots,
            shared,
            fault_rebuilds,
            ..
        } = self;
        let Some(slot) = slots.get_mut(index).and_then(Option::as_mut) else {
            return false;
        };
        let mut told = false;
        for _ in 0..SCOPE_EVENTS_PER_TURN {
            if !shared.work_goes_on() {
                break;
            }
            let mut caught = FirstPanic::new();
            let Some(polled) = caught.contain(|| backend.poll_scope_event(slot.id)) else {
                hold_panic(&slot.inbox, caught, first);
                break;
            };
            let Some(event) = polled else {
                break;
            };
            match event {
                ScopeEvent::CleanPresented => {
                    slot.faults.reset();
                    fault_rebuilds.presented();
                }
                ScopeEvent::Faulted {
                    epoch,
                    fault,
                    message,
                } => {
                    let mut caught = FirstPanic::new();
                    if caught
                        .contain(|| backend.apply_late_fault(slot.id, fault))
                        .is_none()
                    {
                        hold_panic(&slot.inbox, caught, first);
                    }
                    shared.note_painter_reset();
                    if let Some(tracked) = slot.tracked.take() {
                        Self::cut_tracks(slot, tracked, None, first);
                    }
                    slot.owe_full(RESET);
                    let verdict = draw::escalate(slot, fault_rebuilds, fault);
                    if verdict == FrameStatus::DeviceLost {
                        let mut caught = FirstPanic::new();
                        if caught.contain(|| backend.lose_device()).is_none() {
                            hold_panic(&slot.inbox, caught, first);
                        }
                    }
                    let address = slot.inbox.address;
                    slot.inbox
                        .lock()
                        .correct_or_hold_late_fault(address, epoch, verdict, fault);
                    told = true;
                    report(
                        Report::FrameFailed {
                            slot: slot.id,
                            error: Error::Gpu { fault, message },
                            verdict,
                        },
                        first,
                    );
                }
            }
        }
        told
    }
}

/// What servicing one slot did ([`RasterExecutor::service`]).
#[derive(Clone, Copy, Default)]
struct Serviced {
    /// Settlements written.
    settled: usize,
    /// Whether the frame's draw reached the painter ([`Drawn::painted`]), whose
    /// pools an idle executor gives back.
    rendered: bool,
}

/// Commit what a render did to its slot's surface: a lost one mints the
/// slot's next generation, and one dropped asks the owner for another.
fn surface_lost(state: &mut InboxState, applied: &mut SurfaceGeneration, loss: SurfaceLoss) {
    if loss != SurfaceLoss::Kept {
        state.generation = state.generation.next();
        // A resize still pending or refused keeps its barrier: only a size
        // the backend accepts authorises frames laid out for it.
        if state.surface.size.is_settled() {
            *applied = state.generation;
        }
    }
    if loss == SurfaceLoss::Dropped {
        state.surface = state.surface.on(SurfaceEvent::SurfaceDropped);
    }
}

/// The size a slot was sent and the executor has not applied yet.
fn pending_size(size: SlotSize) -> Option<DeviceSize> {
    match size {
        SlotSize::Pending(size) => Some(size),
        SlotSize::Unsized | SlotSize::Applied(_) | SlotSize::Refused(_) => None,
    }
}

/// The size `error` says the device cannot configure a surface at, when it
/// is a size past the device's limit.
fn over_limit(error: &Error) -> Option<DeviceSize> {
    match *error {
        Error::InvalidTargetSize { width, height } => Some(DeviceSize::new(
            i32::try_from(width).ok()?,
            i32::try_from(height).ok()?,
        )),
        _ => None,
    }
}

/// How many GPU times the executor takes from a backend after one frame: a
/// timer publishes at most its ring per frame, so a backend past this bound
/// is answering without end.
const GPU_TIMES_PER_FRAME: usize = 4 * inbox::UNDRAINED_GPU_TIMES;

/// How many resolved error-scope events the executor drains from one slot in a
/// single turn: bounded above the slot's ring so a misbehaving backend cannot
/// spin a turn without end.
const SCOPE_EVENTS_PER_TURN: usize = 4 * crate::device::error_scopes::MAX_PENDING_SCOPE_EPOCHS;

/// The full repaint a slot owes after the raster side lost what it showed.
const RESET: FullReason = FullReason::Resync(ResyncReason::RasterReset);

impl ExecutorSlot {
    /// Owe a full repaint for `reason`, unless one is owed already.
    fn owe_full(&mut self, reason: FullReason) {
        let _owed = self.full_redraw.get_or_insert(reason);
    }
}

/// A slot dropped with its tracked scene drops the scene contained: its destructor can be
/// user code, and a slot leaves on paths that resume no panic.
impl Drop for ExecutorSlot {
    fn drop(&mut self) {
        let Some(frame) = self.forget_tracks() else {
            return;
        };
        let mut caught = FirstPanic::new();
        caught.contain(move || drop(frame));
        if let Some(payload) = caught.into_payload() {
            discard_payload(payload);
        }
    }
}

impl<B: RasterBackend> Drop for RasterExecutor<B> {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Why a frame settles without the backend being asked to draw it.
enum Undrawn {
    /// The executor died during a call before the render (ADR-0305 §9).
    Died,
    /// The slot is not shown.
    Hidden,
    /// The frame was stamped for another surface than the one the backend has.
    Stale { stamped: SurfaceGeneration },
}

/// Render `frame` into `slot` with its tracks sampled at `at`, and read the draw's counters;
/// `Err` for a frame the backend is not asked for, which owes the slot a full repaint all the
/// same. A drawn frame comes with the panic of a backend call after the render ([`draw::draw`]).
fn render<B: RasterBackend>(
    backend: &mut B,
    slot: &mut ExecutorSlot,
    state: draw::DrawState<'_>,
    frame: &SceneSnapshot,
    inbox_wait_us: u64,
    at: TrackTime,
) -> Result<(Drawn, Option<Box<dyn std::any::Any + Send>>), Undrawn> {
    let stamped = frame.stamp.surface_generation;
    if !slot.visibility.is_shown() {
        slot.owe_full(RESET);
        return Err(Undrawn::Hidden);
    }
    if stamped == SurfaceGeneration::ZERO || stamped != slot.applied {
        slot.owe_full(FullReason::SurfaceChanged);
        return Err(Undrawn::Stale { stamped });
    }
    let damage = slot.full_redraw.map_or(frame.damage, DamageRegion::Full);
    Ok(draw::draw(backend, slot, state, |backend, id| {
        let render_start = web_time::Instant::now();
        if frame.keep_image {
            backend.keep_next_image(id);
        }
        let outcome = backend.render(id, frame.stamp, &frame.scene, damage, at)?;
        let raster_cpu_us = u64::try_from(render_start.elapsed().as_micros()).unwrap_or(u64::MAX);
        let counters = outcome
            .delivers_counters()
            .then(|| backend.take_last_counters(id))
            .flatten()
            .map(|mut counters| {
                counters.inbox_wait_us = inbox_wait_us;
                counters.raster_cpu_us = raster_cpu_us;
                counters
            });
        Ok((outcome, counters))
    }))
}

/// A tracing event about a command, emitted once the command committed:
/// a subscriber is user code, and one that panics must not strand a frame.
enum Report {
    Refused {
        slot: SlotId,
        cause: &'static str,
    },
    ResizeRefused {
        slot: SlotId,
        /// Whether the next turn retries it.
        retried: bool,
    },
    Stale {
        slot: SlotId,
        stamped: SurfaceGeneration,
        applied: SurfaceGeneration,
    },
    /// A frame's texture update refused an image; the texture keeps its
    /// previous one.
    TexturesRefused {
        slot: SlotId,
        error: Error,
    },
    FrameFailed {
        slot: SlotId,
        error: Error,
        verdict: FrameStatus,
    },
    /// The device was seen lost.
    DeviceLost,
    /// A rebuild failed; the device's record holds why.
    RebuildFailed(FailedRebuild, DeviceHealth),
    /// The device renders again.
    DeviceRebuilt,
}

/// What kind of failure a slot's record holds, for a report that must not
/// format the failure itself: an error's `Debug` or `Display` can be user
/// code, and the owner reads the failure from the record.
fn cause(failure: &SlotFailure) -> &'static str {
    match failure {
        SlotFailure::Refused(_) => "refused",
        SlotFailure::Panicked(_) => "panicked",
    }
}

fn report(report: Report, first: &mut FirstPanic) {
    first.contain(move || match report {
        Report::Refused { slot, cause } => {
            tracing::warn!(
                ?slot,
                cause,
                "raster executor: slot refused; the record holds why"
            );
        }
        Report::ResizeRefused { slot, retried } => {
            tracing::warn!(
                ?slot,
                retried,
                "raster executor: resize refused; the record holds why"
            );
        }
        Report::Stale {
            slot,
            stamped,
            applied,
        } => tracing::debug!(
            ?slot,
            ?stamped,
            ?applied,
            "raster executor: frame stamped against another surface generation"
        ),
        Report::TexturesRefused { slot, error } => tracing::warn!(
            ?slot,
            %error,
            "raster executor: external texture frame refused; the texture keeps its previous image"
        ),
        Report::FrameFailed {
            slot,
            error,
            verdict,
        } => tracing::warn!(
            slot.public = ?slot,
            // The engine's, wgpu's and the driver's words about GPU objects: of the application
            // they can name the label of a fragment program, which is its code, not its content.
            error.public = %error,
            verdict.public = ?verdict,
            "raster executor: frame failed"
        ),
        Report::DeviceLost => tracing::error!("raster executor: GPU device lost; rebuilding it"),
        // The first failure, the backoff reaching its ceiling and the
        // rebuild given up are errors; a failure between them is not news.
        Report::RebuildFailed(FailedRebuild::First, health) => tracing::error!(
            health.public = ?health,
            "raster executor: GPU device rebuild failed; retrying with backoff; the sender holds why"
        ),
        Report::RebuildFailed(FailedRebuild::ReachedCap, health) => tracing::error!(
            health.public = ?health,
            "raster executor: GPU device rebuild still failing at the backoff's ceiling"
        ),
        Report::RebuildFailed(FailedRebuild::Again { wait }, health) => tracing::debug!(
            health.public = ?health,
            wait.public = ?wait,
            "raster executor: GPU device rebuild failed; retrying"
        ),
        Report::RebuildFailed(FailedRebuild::GivenUp, health) => tracing::error!(
            health.public = ?health,
            "raster executor: GPU device rebuild given up; the slots render again once the \
             owner adopts a probed device with RetryDevice"
        ),
        Report::DeviceRebuilt => tracing::warn!("raster executor: GPU device rebuilt"),
    });
}

fn report_each<const N: usize>(reports: [Option<Report>; N], first: &mut FirstPanic) {
    for each in reports.into_iter().flatten() {
        report(each, first);
    }
}

/// A `RetryDevice` command a turn served, counted in the record in the same
/// write as the health its adoption left.
#[derive(Clone, Copy)]
struct ServedRetry {
    /// The executor adopted the device the retry carried.
    adopted: bool,
}

/// What a frame did to its slot's surface.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SurfaceLoss {
    /// The surface is as it was.
    Kept,
    /// The surface was lost, and the backend configures it again: the slot's
    /// next generation is minted.
    Lost,
    /// The surface was lost for good and dropped: the next generation is
    /// minted and the record asks the owner for a new surface.
    Dropped,
}

/// Take `inbox` down for good, settling its pending frame `Failed`; answers
/// how many settlements it wrote.
fn close(inbox: &SlotInbox, first: &mut FirstPanic) -> usize {
    let frame = {
        let mut state = inbox.lock();
        state.phase = SlotPhase::Detached;
        let frame = state.frame.take().map(|(frame, _queued_at)| frame);
        if let Some(frame) = frame.as_ref() {
            state.settle(frame, FrameStatus::Failed, None, None, None);
        }
        state.in_flight = 0;
        frame
    };
    let settled = usize::from(frame.is_some());
    retire(frame, None, first);
    settled
}

/// Drop what a command took out of an inbox, after its lock is released: a
/// scene's destructor and a panic payload's can be user code.
fn retire(frame: Option<SceneSnapshot>, extra: Option<SlotFailure>, first: &mut FirstPanic) {
    if let Some(frame) = frame {
        first.contain(move || drop(frame));
    }
    match extra {
        Some(SlotFailure::Panicked(payload)) => discard_payload(payload),
        Some(SlotFailure::Refused(error)) => {
            let _dropped = first.contain(move || drop(error));
        }
        None => {}
    }
}

/// Hold the panic `caught` contained in `inbox`'s record, or discard it when
/// the record holds a failure already.
fn hold_panic(inbox: &SlotInbox, caught: FirstPanic, first: &mut FirstPanic) {
    if let Some(payload) = caught.into_payload() {
        hold(inbox, SlotFailure::Panicked(payload), first);
    }
}

/// Hold `failure` in `inbox`'s record, or discard it when the record holds a
/// failure already.
fn hold(inbox: &SlotInbox, failure: SlotFailure, first: &mut FirstPanic) {
    let extra = inbox.lock().hold_failure(failure);
    retire(None, extra, first);
}

/// Join `next` into a turn's `failure` and answer the one discarded: a panic
/// takes the place of a refusal, since its payload is what the owner reports,
/// and otherwise the first stands.
fn join(failure: &mut Option<SlotFailure>, next: Option<SlotFailure>) -> Option<SlotFailure> {
    match (failure.as_ref(), next) {
        (_, None) => None,
        (None, next) => {
            *failure = next;
            None
        }
        (Some(SlotFailure::Refused(_)), Some(next @ SlotFailure::Panicked(_))) => {
            failure.replace(next)
        }
        (Some(_), next) => next,
    }
}

/// `clock`'s time, read under containment; a read that panics answers the
/// last time read (`read_at`).
fn read_clock(
    clock: &dyn MonotonicClock,
    read_at: &std::cell::Cell<web_time::Instant>,
    first: &mut FirstPanic,
) -> web_time::Instant {
    match first.contain(|| clock.now()) {
        Some(now) => {
            read_at.set(now);
            now
        }
        None => read_at.get(),
    }
}
