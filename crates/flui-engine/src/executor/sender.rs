//! The owner's side of the executor: it mints slot ids, sends commands and
//! drains each slot's record (ADR-0305 §3, §4).

use std::{cell::RefCell, rc::Rc, sync::Arc};

use flui_foundation::{
    FrameTiming, SurfaceGeneration,
    geometry::{DeviceRect, DeviceSize},
    panic::{CaughtPanic, FirstPanic},
};
use web_time::Instant;

use super::{
    SlotId, SurfaceEvent,
    command::{
        ExecutorFailure, ExecutorHealth, GpuFrameTime, LateFrameFault, RasterCommand,
        RasterOutcome, RasterSendError, SendOutcome, SlotChange, SlotConfig, SlotTarget,
    },
    inbox::{SlotFailure, SlotInbox, SlotPhase, SlotStatus},
    shared::{Lifecycle, SharedState},
    slot::SlotMint,
    snapshot::{SnapshotOutcome, SnapshotTicket},
};
use crate::{
    PendingSurface,
    device::DeviceSnapshot,
    error::{Error, Result},
};

/// Reads the report of the device an executor draws on, from any thread
/// ([`RasterSender::device_report_reader`]).
///
/// The executor reads its backend's report again each time the device's
/// health moves: at its first turn, when the device is lost, and when a
/// rebuilt or adopted device is installed.
#[derive(Clone)]
pub struct DeviceReportReader {
    shared: Arc<SharedState>,
}

impl DeviceReportReader {
    /// The device the executor draws on, as its last turn that moved the
    /// device's health read it. `None` before the executor's first turn,
    /// while the device is lost, for a backend with no GPU device of its
    /// own, and once the executor stopped.
    #[must_use]
    pub fn current(&self) -> Option<crate::device::DeviceReport> {
        if self.shared.health() != ExecutorHealth::Running {
            return None;
        }
        self.shared.device().report.clone()
    }
}

impl std::fmt::Debug for DeviceReportReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceReportReader")
            .field("health", &self.shared.health())
            .finish_non_exhaustive()
    }
}

/// One slot as the owner knows it.
struct OwnerSlot {
    id: SlotId,
    inbox: Arc<SlotInbox>,
    /// A detach was sent: the slot takes no more commands, and its index is
    /// freed once its record reports it detached.
    detaching: bool,
}

#[derive(Default)]
struct OwnerSlots {
    mint: SlotMint,
    entries: Vec<Option<OwnerSlot>>,
}

impl OwnerSlots {
    fn live(&self, id: SlotId) -> Option<&OwnerSlot> {
        self.entries
            .get(id.index() as usize)?
            .as_ref()
            .filter(|slot| slot.id == id)
    }

    fn live_mut(&mut self, id: SlotId) -> Option<&mut OwnerSlot> {
        self.entries
            .get_mut(id.index() as usize)?
            .as_mut()
            .filter(|slot| slot.id == id)
    }

    /// Free the index of every slot whose detach the executor completed, and
    /// hand the slots back: their inboxes may hold the last reference to a
    /// panic payload, which the caller drops once this table is released.
    fn collect_detached(&mut self) -> Vec<OwnerSlot> {
        let mut retired = Vec::new();
        for entry in &mut self.entries {
            let done = entry.as_ref().is_some_and(|slot| {
                slot.detaching && slot.inbox.status().phase == SlotPhase::Detached
            });
            if done && let Some(slot) = entry.take() {
                self.mint.release(slot.id);
                retired.push(slot);
            }
        }
        retired
    }
}

/// The owner's handle on a raster executor: mints slot ids, sends
/// [`RasterCommand`]s and reads each slot's record.
///
/// Owner-local (`!Send`): clones share one slot table on the owner thread, so
/// a destructor the owner runs can send again.
#[derive(Clone)]
pub struct RasterSender {
    shared: Arc<SharedState>,
    slots: Rc<RefCell<OwnerSlots>>,
}

impl std::fmt::Debug for RasterSender {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RasterSender")
            .field("health", &self.shared.health())
            .finish_non_exhaustive()
    }
}

impl RasterSender {
    pub(crate) fn new(shared: Arc<SharedState>) -> Self {
        Self {
            shared,
            slots: Rc::new(RefCell::new(OwnerSlots::default())),
        }
    }

    /// A fresh slot id, for the [`RasterCommand::Attach`] that gives it a
    /// target. Indexes of slots whose detach completed are reused first,
    /// under a new generation.
    ///
    /// # Errors
    /// [`SlotIdentityExhausted`](crate::Error::SlotIdentityExhausted)
    /// when no index is left.
    pub fn mint_slot(&self) -> Result<SlotId> {
        let (retired, minted) = {
            let mut slots = self.slots.borrow_mut();
            let retired = slots.collect_detached();
            (retired, slots.mint.mint())
        };
        // A retired inbox's unclaimed failure is discarded here, with the
        // slot table released (`InboxState`'s drop).
        drop(retired);
        minted
    }

    /// Whether the executor still takes commands.
    #[must_use]
    pub fn health(&self) -> ExecutorHealth {
        self.shared.health()
    }

    /// Send `command`.
    ///
    /// # Errors
    /// The command, handed back: [`RasterSendError::Full`] while the
    /// lifecycle queue is full, [`RasterSendError::StaleSlot`] for a slot that
    /// is not attached under that id (or a frame stamped for another
    /// presentation), [`RasterSendError::Gone`] once the executor stopped.
    pub fn send(&self, command: RasterCommand) -> Result<SendOutcome, RasterSendError> {
        if self.shared.health() != ExecutorHealth::Running {
            return Err(RasterSendError::gone(command));
        }
        let sent = match command {
            RasterCommand::Attach {
                slot,
                address,
                target,
                config,
            } => self.attach(slot, address, target, config),
            RasterCommand::Release { slot } => self.release(slot),
            RasterCommand::Restore { slot, surface } => self.restore(slot, surface),
            RasterCommand::Detach { slot } => self.detach(slot),
            RasterCommand::Frame { slot, snapshot } => self.frame(slot, snapshot),
            RasterCommand::Configure { slot, change } => self.configure(slot, change),
            RasterCommand::SetMemoryBudget(budget) => {
                self.shared.ask_memory_budget(budget);
                Ok(SendOutcome::Accepted)
            }
            RasterCommand::Trim(level) => {
                self.shared.ask_trim(level);
                Ok(SendOutcome::Accepted)
            }
            RasterCommand::RetryDevice { device } => self
                .shared
                .send_lifecycle(Lifecycle::RetryDevice(device))
                .map(|()| SendOutcome::Accepted),
            RasterCommand::RegisterFragmentProgram { draws } => self
                .shared
                .send_lifecycle(Lifecycle::RegisterFragmentProgram(draws))
                .map(|()| SendOutcome::Accepted),
            RasterCommand::UnregisterFragmentProgram { program } => self
                .shared
                .send_lifecycle(Lifecycle::UnregisterFragmentProgram(program))
                .map(|()| SendOutcome::Accepted),
            RasterCommand::Snapshot {
                slot,
                ticket,
                region,
            } => self
                .snapshot_lifecycle(slot, ticket, region)
                .map(|()| SendOutcome::Accepted),
        };
        if sent.is_ok() {
            self.shared.ring();
        }
        sent
    }

    /// Request a standalone copy of `slot`'s retained working image under
    /// `ticket` (ADR-0472 §1, §2).
    ///
    /// Routes through the slot's bounded lifecycle queue (never the coalescing
    /// frame inbox) so a full queue hands the request back as
    /// [`RasterSendError::Full`] instead of silently replacing an earlier
    /// ticket.
    ///
    /// # Errors
    /// [`RasterSendError::Full`] when the lifecycle queue is full;
    /// [`RasterSendError::StaleSlot`] when `slot` is not attached or is
    /// detaching; [`RasterSendError::Gone`] once the executor stopped.
    pub fn snapshot(
        &self,
        slot: SlotId,
        ticket: SnapshotTicket,
        region: Option<DeviceRect>,
    ) -> Result<(), RasterSendError> {
        self.send(RasterCommand::Snapshot {
            slot,
            ticket,
            region,
        })
        .map(|_| ())
    }

    /// Move `slot`'s undrained snapshot answers, oldest first, into `into`,
    /// and return how many moved (ADR-0472 §1).
    pub fn drain_snapshots(&self, slot: SlotId, into: &mut Vec<SnapshotOutcome>) -> usize {
        let Some(inbox) = self.inbox(slot) else {
            return 0;
        };
        inbox.lock().snapshots.drain_into(into)
    }

    /// Queue `draws` for pre-compilation and retention on the backend before
    /// subsequent slot attaches and frames (ADR-0456 §1).
    ///
    /// # Errors
    /// As [`send`](Self::send) for [`RasterCommand::RegisterFragmentProgram`].
    pub fn register_fragment_program(
        &self,
        draws: crate::ProgramDraws,
    ) -> std::result::Result<SendOutcome, RasterSendError> {
        self.send(RasterCommand::RegisterFragmentProgram { draws })
    }

    /// Queue unregistration of `program` on the backend (ADR-0456 §1).
    ///
    /// # Errors
    /// As [`send`](Self::send) for [`RasterCommand::UnregisterFragmentProgram`].
    pub fn unregister_fragment_program(
        &self,
        program: flui_painting::paint::FragmentProgram,
    ) -> std::result::Result<SendOutcome, RasterSendError> {
        self.send(RasterCommand::UnregisterFragmentProgram { program })
    }

    /// The context's device as the executor's last turn left it, read under
    /// one lock.
    #[must_use]
    pub fn device(&self) -> DeviceSnapshot {
        self.shared.device().snapshot
    }

    /// Why the device's last rebuild failed, once: the owner reports it
    /// (ADR-0267).
    #[must_use]
    pub fn take_device_failure(&self) -> Option<Error> {
        self.shared.device().failure.take()
    }

    /// What reads the device's report from any thread, for as long as this
    /// executor runs ([`DeviceReportReader`]).
    #[must_use]
    pub fn device_report_reader(&self) -> DeviceReportReader {
        DeviceReportReader {
            shared: Arc::clone(&self.shared),
        }
    }

    /// Why the raster thread stopped serving, or a turn of it failed, once:
    /// the owner reports it as it reports a device's failure (ADR-0305 §9).
    /// An inline executor holds none: its turn's panics resume on the owner.
    #[must_use]
    pub fn take_executor_failure(&self) -> Option<ExecutorFailure> {
        self.shared.take_failure()
    }

    /// The status of `slot`; `None` for an id the owner does not hold.
    #[must_use]
    pub fn slot_status(&self, slot: SlotId) -> Option<SlotStatus> {
        let inbox = self.inbox(slot)?;
        Some(inbox.status())
    }

    /// How many settlements of `slot` wait for the owner's drain with the
    /// executor's wake returned after them; `0` for an id the owner does not
    /// hold. A settlement whose wake has not run yet, or panicked, is not
    /// counted, so a count here means the window was asked for its frame.
    #[must_use]
    pub fn announced_outcomes(&self, slot: SlotId) -> usize {
        self.inbox(slot)
            .map_or(0, |inbox| inbox.lock().announced_waiting())
    }

    /// Move `slot`'s undrained settlements, oldest first, into `into`, and
    /// answer how many moved.
    pub fn drain_outcomes(&self, slot: SlotId, into: &mut Vec<RasterOutcome>) -> usize {
        self.drain(slot, into, false).0
    }

    /// Move `slot`'s undrained GPU frame times, oldest first, into `into`,
    /// and answer how many moved (ADR-0388). A time names its frame by
    /// epoch and arrives after the frame's settlement; a slot holds at most
    /// eight undrained, dropping the oldest.
    pub fn drain_gpu_times(&self, slot: SlotId, into: &mut Vec<GpuFrameTime>) -> usize {
        let Some(inbox) = self.inbox(slot) else {
            return 0;
        };
        let mut state = inbox.lock();
        let drained = state.gpu_times.len();
        into.extend(state.gpu_times.drain(..));
        drained
    }

    /// Move the undrained parts of the time lines of `slot`'s frames into `into`, as they became known, and
    /// answer how many moved. They are kept while [`SlotChange::TimeLine`] is on: a frame's steps come
    /// with its settlement, its GPU passes a frame or two later, after steps of newer frames: match them by
    /// epoch. A frame that settled `NotShown` or failed has no steps, though its passes may come. A slot
    /// holds at most sixteen undrained, dropping the oldest.
    pub fn drain_timings(&self, slot: SlotId, into: &mut Vec<FrameTiming>) -> usize {
        self.drain_timings_with_dropped(slot, into).0
    }

    /// Like [`Self::drain_timings`], also atomically taking the count of timing sets evicted
    /// before this drain when the slot's 16-entry inbox overflowed (ADR-0603 §3). Returns
    /// `(drained, dropped)`.
    pub fn drain_timings_with_dropped(
        &self,
        slot: SlotId,
        into: &mut Vec<FrameTiming>,
    ) -> (usize, u64) {
        let Some(inbox) = self.inbox(slot) else {
            return (0, 0);
        };
        let (held, dropped) = {
            let mut state = inbox.lock();
            (
                std::mem::take(&mut state.timings),
                std::mem::take(&mut state.dropped_timings),
            )
        };
        let drained = held.len();
        into.extend(held);
        (drained, dropped)
    }

    /// Whether an asynchronous GPU error scope reported a late fault since the
    /// executor last drained its slots' scope events (browser WebGPU,
    /// ADR-0460 §1): an inline owner turns the executor to settle it before
    /// deciding whether a window owes a frame.
    #[must_use]
    pub fn has_pending_late_answers(&self) -> bool {
        self.shared.has_late_answers()
    }

    /// Move `slot`'s undrained late GPU fault corrections, oldest first, into
    /// `into`, and answer how many moved (ADR-0460 §1, §2). Each names a frame
    /// that had already settled optimistically as shown before its error scope
    /// resolved; a slot holds at most eight undrained, dropping the oldest.
    pub fn drain_late_faults(&self, slot: SlotId, into: &mut Vec<LateFrameFault>) -> usize {
        let Some(inbox) = self.inbox(slot) else {
            return 0;
        };
        let mut state = inbox.lock();
        let drained = state.late_faults.len();
        into.extend(state.late_faults.drain(..));
        drained
    }

    /// [`drain_outcomes`](Self::drain_outcomes) and
    /// [`take_failure`](Self::take_failure) under one lock. A panic taken
    /// here came with a settlement moved into `into`, marked; with a frame
    /// the slot has not settled yet, which will settle unmarked; or with a
    /// command that served no frame (a resize or a lifecycle call of its own
    /// turn); never with a settlement an earlier drain took. An owner that
    /// drains a raster thread's slot while the thread runs uses this, so it
    /// can tell which of its frames may have lost their mark.
    #[must_use]
    pub fn drain_outcomes_and_failure(
        &self,
        slot: SlotId,
        into: &mut Vec<RasterOutcome>,
    ) -> Option<SlotFailure> {
        self.drain(slot, into, true).1
    }

    /// Drain `slot` into `into`, and take its failure under the same lock
    /// when `take` is set.
    fn drain(
        &self,
        slot: SlotId,
        into: &mut Vec<RasterOutcome>,
        take: bool,
    ) -> (usize, Option<SlotFailure>) {
        if self.shared.health() == ExecutorHealth::Died {
            self.settle_after_death();
        }
        let Some(inbox) = self.inbox(slot) else {
            return (0, None);
        };
        let mut state = inbox.lock();
        let drained = state.settlements.len();
        into.extend(state.settlements.drain(..));
        let failure = if take {
            state.panicked = false;
            state.failure.take()
        } else {
            None
        };
        drop(state);
        if drained > 0 {
            // A full ring held the slot's next frame: a raster thread may start it.
            self.shared.ring();
        }
        (drained, failure)
    }

    /// The frame and the tick `slot` drew its last track that comes to rest at rest at, taken once:
    /// the screen shows at rest each track of that frame's scene but those that repeat without
    /// end (ADR-0439 §6). The owner knows when
    /// a track rests from the track itself; this says the resting frame is the one shown.
    #[must_use]
    pub fn take_track_settled(&self, slot: SlotId) -> Option<flui_layer::TrackSettled> {
        self.inbox(slot)?.lock().track_settled.take()
    }

    /// Whether the ticks of `slot`'s scene ended with its tracks on their way, taken once: one
    /// could not be drawn (its surface withheld it, the backend refused it, the draw panicked),
    /// or the slot was hidden, configured again or lost its painter. The tracks move on with the
    /// next frame the owner sends (ADR-0439 §3).
    #[must_use]
    pub fn take_tracks_cut(&self, slot: SlotId) -> bool {
        (self.inbox(slot)).is_some_and(|inbox| std::mem::take(&mut inbox.lock().tracks_cut))
    }

    /// Whether the image `slot` shows lacks something a frame of the same scene may draw, taken
    /// once: glyphs that had no room and have it now (ADR-0511 §2), for which a scene asks once
    /// until a draw owes none, or display lists and effect layers that wait to be tried again
    /// after a panic (ADR-0540 §2). A scene whose tracks still move asks at the draw that shows
    /// them at rest.
    #[must_use]
    pub fn take_redraw_owed(&self, slot: SlotId) -> bool {
        (self.inbox(slot)).is_some_and(|inbox| std::mem::take(&mut inbox.lock().redraw_owed))
    }

    /// The first panic a frame of `slot` left a display list or an effect layer out for since
    /// the last take, for the owner to report where the slot's presentation is. It is no
    /// failure of the slot ([`Self::take_failure`]): the frame was drawn without what panicked
    /// and settled as that draw came out, and what panicked is left out of the slot's frames
    /// until something it is recorded from changes (ADR-0540).
    #[must_use]
    pub fn take_left_out_panic(&self, slot: SlotId) -> Option<CaughtPanic> {
        self.inbox(slot)?.lock().left_out.take()
    }

    /// The failure `slot` holds since the last take: the first, or the first
    /// panic in place of a refusal held before it, since the owner reports a
    /// panic and only logs a refusal. Taking it ends the slot's panic mark:
    /// a panic the owner took is not a later frame's.
    #[must_use]
    pub fn take_failure(&self, slot: SlotId) -> Option<SlotFailure> {
        let inbox = self.inbox(slot)?;
        let mut state = inbox.lock();
        state.panicked = false;
        state.failure.take()
    }

    /// The executor died: settle each frame still pending in an inbox
    /// [`FrameStatus::Failed`](super::FrameStatus::Failed), since the
    /// thread no longer can (ADR-0305 §9). A slot keeps its phase: the wedged
    /// thread may still hold its surface, so the owner keeps the window.
    ///
    /// A slot settles its frames in order, so a frame queued behind a render
    /// the wedged thread still holds waits for that render's settlement: it
    /// settles here on the first drain after that render returned, and never
    /// if it does not. Settled first, it would fold the render's record and
    /// leave the render's own answer stale. A slot whose detach the owner sent
    /// settles nothing here: its frame leaves with its presentation, as the
    /// executor's own detach drops it; behind a render that never returns, it
    /// stays in its inbox, as the context does, until the process exits. The
    /// frames are dropped with no borrow or lock held: a scene's destructor
    /// can be user code.
    fn settle_after_death(&self) {
        let mut failed: Vec<(Arc<SlotInbox>, flui_layer::SceneSnapshot)> = Vec::new();
        {
            let slots = self.slots.borrow();
            // A detaching slot's frame leaves with its presentation unsettled, as
            // the executor's own detach drops it: settling it here would race that
            // detach once a held render returns.
            for owned in slots
                .entries
                .iter()
                .flatten()
                .filter(|owned| !owned.detaching)
            {
                let mut state = owned.inbox.lock();
                // In flight beyond the inbox's own frame: a render holds one.
                let behind_a_render = state.in_flight > 1;
                if behind_a_render {
                    continue;
                }
                let frame = state.frame.take().map(|(frame, _queued_at)| frame);
                if let Some(frame) = frame {
                    state.settle(&frame, super::FrameStatus::Failed, None, None, None);
                    drop(state);
                    failed.push((Arc::clone(&owned.inbox), frame));
                }
            }
        }
        // A scene's destructor that panics is its own slot's failure, held
        // with the settlement it came with as a command's panic is: whichever
        // window's drain ran this, the payload reaches the window whose scene
        // it was.
        for (inbox, frame) in failed {
            let epoch = frame.stamp.epoch;
            let mut dropped = FirstPanic::new();
            let _dropped = dropped.contain(move || drop(frame));
            let Some(caught) = dropped.into_caught() else {
                continue;
            };
            let spare = {
                let mut state = inbox.lock();
                let was_panicked = state.panicked;
                let marked = state
                    .settlements
                    .iter_mut()
                    .rev()
                    .find(|settlement| settlement.epoch == epoch)
                    .map(|settlement| settlement.panicked = true)
                    .is_some();
                let spare = state.hold_failure(SlotFailure::Panicked(caught));
                if marked {
                    // The mark went to the settlement the panic came with,
                    // not to the slot's next one.
                    state.panicked = was_panicked;
                }
                spare
            };
            match spare {
                Some(SlotFailure::Panicked(caught)) => drop(caught),
                Some(SlotFailure::Refused(error)) => {
                    let mut caught = FirstPanic::new();
                    let _dropped = caught.contain(move || drop(error));
                    if let Some(payload) = caught.into_payload() {
                        flui_foundation::panic::discard_payload(payload);
                    }
                }
                None => {}
            }
        }
    }

    /// Whether the owner sent `slot`'s detach.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn is_detach_sent(&self, slot: SlotId) -> bool {
        self.slots
            .borrow()
            .live(slot)
            .is_some_and(|owned| owned.detaching)
    }

    fn inbox(&self, slot: SlotId) -> Option<Arc<SlotInbox>> {
        let slots = self.slots.borrow();
        slots.live(slot).map(|owned| Arc::clone(&owned.inbox))
    }

    /// The inbox of a slot that takes commands: live and not detaching.
    fn commanded(&self, slot: SlotId) -> Option<Arc<SlotInbox>> {
        let slots = self.slots.borrow();
        slots
            .live(slot)
            .filter(|owned| !owned.detaching)
            .map(|owned| Arc::clone(&owned.inbox))
    }

    fn attach(
        &self,
        slot: SlotId,
        address: flui_foundation::PresentationAddress,
        target: SlotTarget,
        config: SlotConfig,
    ) -> Result<SendOutcome, RasterSendError> {
        let size = target.size().filter(|size| has_area(*size));
        let (generation, receipt) = if size.is_some() {
            let generation = SurfaceGeneration::ZERO.next();
            (generation, SendOutcome::Configured(generation))
        } else {
            (SurfaceGeneration::ZERO, SendOutcome::Unconfigured)
        };
        let inbox = {
            let mut slots = self.slots.borrow_mut();
            let index = slot.index() as usize;
            if !slots.mint.is_issued(slot) || slots.entries.get(index).is_some_and(Option::is_some)
            {
                drop(slots);
                return Err(RasterSendError::stale_slot(RasterCommand::Attach {
                    slot,
                    address,
                    target,
                    config,
                }));
            }
            if slots.entries.len() <= index {
                slots.entries.resize_with(index + 1, || None);
            }
            let inbox = Arc::new(SlotInbox::new(
                address,
                generation,
                size,
                self.shared.depth(),
            ));
            slots.entries[index] = Some(OwnerSlot {
                id: slot,
                inbox: Arc::clone(&inbox),
                detaching: false,
            });
            inbox
        };
        let message = Lifecycle::Attach {
            slot,
            target,
            config,
            generation,
            inbox,
        };
        let sent = self.shared.send_lifecycle(message);
        if sent.is_err() {
            // The slot was never sent: the owner holds its id again.
            if let Some(entry) = self
                .slots
                .borrow_mut()
                .entries
                .get_mut(slot.index() as usize)
            {
                *entry = None;
            }
        }
        sent.map(|()| receipt)
    }

    fn release(&self, slot: SlotId) -> Result<SendOutcome, RasterSendError> {
        let Some(inbox) = self.commanded(slot) else {
            return Err(RasterSendError::stale_slot(RasterCommand::Release { slot }));
        };
        // Released before the send, so a restore answered before the release
        // is applied does not read as a surface the owner wants. The record
        // stays locked across the send, which runs no user code and never
        // waits: a raster thread's surface change cannot land between the
        // speculative release and its withdrawal and be undone by it.
        let mut state = inbox.lock();
        if !state.phase.can_accept_commands() {
            drop(state);
            return Err(self.refusal(RasterCommand::Release { slot }));
        }
        let surface_state = state.surface.state;
        state.surface = state.surface.on(SurfaceEvent::ReleaseSent);
        let sent = self.shared.send_lifecycle(Lifecycle::Release { slot });
        if sent.is_err() {
            state.surface = state
                .surface
                .on(SurfaceEvent::ReleaseWithdrawn(surface_state));
        } else {
            state.pending_releases = state.pending_releases.saturating_add(1);
        }
        drop(state);
        sent.map(|()| SendOutcome::Accepted)
    }

    fn restore(
        &self,
        slot: SlotId,
        surface: PendingSurface,
    ) -> Result<SendOutcome, RasterSendError> {
        let Some(inbox) = self.commanded(slot) else {
            return Err(RasterSendError::stale_slot(RasterCommand::Restore {
                slot,
                surface,
            }));
        };
        // Minted before the send, so the owner stamps its next frame with it,
        // and taken back if the send fails. The record stays locked across
        // the send, as in `release`: no surface change or rebuild's mint of
        // the raster thread lands between the speculation and its withdrawal.
        let mut state = inbox.lock();
        if !state.phase.can_accept_commands() {
            drop(state);
            return Err(self.refusal(RasterCommand::Restore { slot, surface }));
        }
        let previous = state.generation;
        let surface_state = state.surface.state;
        state.surface = state.surface.on(SurfaceEvent::RestoreSent);
        if previous != SurfaceGeneration::ZERO {
            state.generation = previous.next();
        }
        let generation = state.generation;
        let sent = self.shared.send_lifecycle(Lifecycle::Restore {
            slot,
            surface,
            generation,
        });
        if sent.is_ok() {
            state.pending_restores = state.pending_restores.saturating_add(1);
        } else {
            state.generation = previous;
            state.surface = state
                .surface
                .on(SurfaceEvent::RestoreWithdrawn(surface_state));
        }
        // A refused restore hands its surface back inside the error, dropped
        // by the caller with no lock held.
        drop(state);
        match sent {
            Ok(()) if generation == SurfaceGeneration::ZERO => Ok(SendOutcome::Unconfigured),
            Ok(()) => Ok(SendOutcome::Configured(generation)),
            Err(error) => Err(error),
        }
    }

    /// The refusal of a command to a slot that takes none: refused or
    /// detached while the executor runs, gone once it stopped.
    fn refusal(&self, command: RasterCommand) -> RasterSendError {
        if self.shared.health() == ExecutorHealth::Running {
            RasterSendError::stale_slot(command)
        } else {
            RasterSendError::gone(command)
        }
    }
    fn snapshot_lifecycle(
        &self,
        slot: SlotId,
        ticket: SnapshotTicket,
        region: Option<DeviceRect>,
    ) -> Result<(), RasterSendError> {
        let Some(inbox) = self.commanded(slot) else {
            return Err(RasterSendError::stale_slot(RasterCommand::Snapshot {
                slot,
                ticket,
                region,
            }));
        };
        let phase = inbox.lock().phase;
        if !phase.can_accept_commands() {
            return Err(self.refusal(RasterCommand::Snapshot {
                slot,
                ticket,
                region,
            }));
        }
        self.shared.send_lifecycle(Lifecycle::Snapshot {
            slot,
            ticket,
            region,
        })
    }

    fn detach(&self, slot: SlotId) -> Result<SendOutcome, RasterSendError> {
        let inbox = {
            let mut slots = self.slots.borrow_mut();
            let Some(owned) = slots.live_mut(slot).filter(|owned| !owned.detaching) else {
                drop(slots);
                return Err(RasterSendError::stale_slot(RasterCommand::Detach { slot }));
            };
            owned.detaching = true;
            Arc::clone(&owned.inbox)
        };
        let sent = self
            .shared
            .send_lifecycle(Lifecycle::Detach { slot, inbox });
        if sent.is_err()
            && let Some(owned) = self.slots.borrow_mut().live_mut(slot)
        {
            owned.detaching = false;
        }
        sent.map(|()| SendOutcome::Accepted)
    }

    fn frame(
        &self,
        slot: SlotId,
        mut snapshot: flui_layer::SceneSnapshot,
    ) -> Result<SendOutcome, RasterSendError> {
        let inbox = match self.commanded(slot) {
            Some(inbox) if inbox.address == snapshot.stamp.address => inbox,
            Some(_) | None => {
                return Err(RasterSendError::stale_slot(RasterCommand::Frame {
                    slot,
                    snapshot,
                }));
            }
        };
        let queued_at = Instant::now();
        let superseded = {
            let mut state = inbox.lock();
            match state.phase {
                SlotPhase::Attaching | SlotPhase::Attached => {}
                SlotPhase::Refused | SlotPhase::Detached => {
                    drop(state);
                    let command = RasterCommand::Frame { slot, snapshot };
                    return Err(if self.shared.health() == ExecutorHealth::Running {
                        RasterSendError::stale_slot(command)
                    } else {
                        RasterSendError::gone(command)
                    });
                }
            }
            // The superseded frame never renders, but its damage is real:
            // the producer compared the new frame against it, not against
            // what the target shows.
            // Its texture updates are accepted work too: the new frame
            // applies them before its own.
            if let Some((pending, _queued_at)) = state.frame.as_mut() {
                snapshot.damage = snapshot.damage.union(pending.damage);
                snapshot.keep_image |= pending.keep_image;
                let mut textures = std::mem::take(&mut pending.textures);
                textures.merge(std::mem::take(&mut snapshot.textures));
                snapshot.textures = textures;
            } else {
                state.in_flight += 1;
            }
            state
                .frame
                .replace((snapshot, queued_at))
                .map(|(frame, _queued_at)| frame)
        };
        // The owner learns which frame it replaced by its stamp, so the record
        // it folds is that frame's and never one the executor took.
        let receipt = superseded
            .as_ref()
            .map_or(SendOutcome::Accepted, |replaced| {
                SendOutcome::Replaced(replaced.stamp.epoch)
            });
        // After the lock: a scene's destructor can be user code, and it may
        // send to this slot again. Its panic is the slot's failure, as at any
        // scene the executor drops: the owner holds this frame by the receipt.
        let mut caught = FirstPanic::new();
        caught.contain(move || drop(superseded));
        // Discarded here: what the destructor of a panic already held throws.
        let mut behind = FirstPanic::new();
        super::hold_panic(&inbox, caught, &mut behind);
        Ok(receipt)
    }

    fn configure(&self, slot: SlotId, change: SlotChange) -> Result<SendOutcome, RasterSendError> {
        let Some(inbox) = self.commanded(slot) else {
            return Err(RasterSendError::stale_slot(RasterCommand::Configure {
                slot,
                change,
            }));
        };
        let mut state = inbox.lock();
        if matches!(state.phase, SlotPhase::Refused | SlotPhase::Detached) {
            drop(state);
            let command = RasterCommand::Configure { slot, change };
            return Err(if self.shared.health() == ExecutorHealth::Running {
                RasterSendError::stale_slot(command)
            } else {
                RasterSendError::gone(command)
            });
        }
        Ok(match change {
            SlotChange::Size(size) if has_area(size) => {
                state.generation = state.generation.next();
                state.surface = state.surface.on(SurfaceEvent::SizeSent(size));
                SendOutcome::Configured(state.generation)
            }
            SlotChange::Size(_) => SendOutcome::Unconfigured,
            SlotChange::DisplayColor(color) => {
                state.color = Some(color);
                SendOutcome::Accepted
            }
            SlotChange::Subpixels(order) => {
                state.subpixels = Some(order);
                SendOutcome::Accepted
            }
            SlotChange::FrameLatency(latency) => {
                state.latency = Some(latency);
                SendOutcome::Accepted
            }
            SlotChange::SwapMode(mode) => {
                state.swap_mode = Some(mode);
                SendOutcome::Accepted
            }
            SlotChange::TimeLine(asked) => {
                state.times_frames = Some(asked);
                SendOutcome::Accepted
            }
            SlotChange::DebugOverlays(overlays) => {
                state.debug_overlays = Some(overlays);
                SendOutcome::Accepted
            }
            SlotChange::Visibility(visibility) => {
                state.visibility = Some(visibility);
                SendOutcome::Accepted
            }
        })
    }
}

/// Whether both sides of `size` are positive.
fn has_area(size: DeviceSize) -> bool {
    size.width > 0 && size.height > 0
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod speculation {
    //! The owner's speculative surface holds against the raster thread's
    //! changes, in whatever order they land.

    use std::sync::Arc;

    use crossbeam_channel::bounded;
    use flui_foundation::{
        PresentationAddress, PresentationId, UiRuntimeId, geometry::DeviceSize, sync::thread,
        testing::schedules::Schedules,
    };

    use super::{Lifecycle, RasterSender, SharedState};
    use crate::executor::{
        LIFECYCLE_CAPACITY, RasterCommand, RasterSendError, SlotConfig, SlotTarget, SurfaceEvent,
    };
    use crate::surface::SurfaceState;

    /// A raster thread that drops a slot's surface while the owner's release
    /// is being refused does not have the drop undone by the release's
    /// withdrawal: the owner is still asked for a new surface.
    ///
    /// Red-check: with the record unlocked across the send, the drop lands on
    /// the speculative `Released`, which ignores it, and the withdrawal puts
    /// the hold back to `Held`.
    /// ```diff
    /// src/executor/sender.rs
    /// -        let sent = self.shared.send_lifecycle(Lifecycle::Release { slot });
    /// +        drop(state);
    /// +        let sent = self.shared.send_lifecycle(Lifecycle::Release { slot });
    /// +        let mut state = inbox.lock();
    /// ```
    #[test]
    fn a_surface_drop_during_a_refused_release_still_asks_for_a_new_surface() {
        let explored = Schedules::new(300).run(|| {
            let (queue, _drain) = bounded(LIFECYCLE_CAPACITY);
            let shared = Arc::new(SharedState::new(queue));
            let sender = RasterSender::new(Arc::clone(&shared));
            let slot = sender.mint_slot().expect("a slot id is left");
            sender
                .send(RasterCommand::Attach {
                    slot,
                    address: PresentationAddress {
                        ui_runtime_id: UiRuntimeId::new(1),
                        presentation_id: PresentationId::new(1),
                    },
                    target: SlotTarget::Offscreen {
                        size: DeviceSize::new(8, 8),
                        format: wgpu::TextureFormat::Rgba8Unorm,
                    },
                    config: SlotConfig::new(),
                })
                .expect("the attach is accepted");
            while shared.send_lifecycle(Lifecycle::Release { slot }).is_ok() {}
            let inbox = sender.inbox(slot).expect("the slot is held");
            let raster = thread::start("raster", move || {
                let mut state = inbox.lock();
                state.surface = state.surface.on(SurfaceEvent::SurfaceDropped);
            })
            .expect("a thread starts");
            assert!(matches!(
                sender.send(RasterCommand::Release { slot }),
                Err(RasterSendError::Full(_))
            ));
            raster.join().expect("the drop does not panic");
            assert_eq!(
                sender.slot_status(slot).map(|record| record.surface.state),
                Some(SurfaceState::NeedsRestore)
            );
        });
        assert!(explored.orders > 5, "{explored:?}");
    }
}
