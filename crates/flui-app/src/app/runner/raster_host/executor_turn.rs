//! Turning the executor for one window's slot, the failures that turn leaves
//! and the device's health as the host reports it.

#[cfg(not(target_arch = "wasm32"))]
use super::shared_host::resume_unless_unwinding;
use super::{HostSlot, PlacedExecutor, RasterHost, SlotTurn};

use flui_engine::{
    RasterExecutor,
    device::DeviceHealth,
    executor::StepOutcome,
    executor::{
        PainterEpoch, RasterBackend, RasterCommand, RasterSendError, SendOutcome, SlotFailure,
        Ticks,
    },
};
use flui_foundation::PresentationAddress;
use flui_foundation::panic::{CaughtPanic, FirstPanic};
use web_time::Instant;

/// Retry interval when a threaded executor's lifecycle queue is full during a
/// fragment-program sync (`RasterHost::program_retry_at`).
const PROGRAM_SYNC_RETRY: std::time::Duration = std::time::Duration::from_millis(4);

impl RasterHost {
    /// Turn the executor for `address`'s window with no frame of its own: a
    /// lost device whose rebuild is due is asked for, and one whose request
    /// answered is installed, whether or not a window
    /// has anything new to draw. What the turn left for the window (a
    /// refusal, a panic) is settled now, so the frame's own turn finds its
    /// failure slot empty.
    pub(crate) fn service(&mut self, address: PresentationAddress) {
        if let Some(placed) = self.placed.as_mut() {
            Self::flush_programs_for_slot(
                placed,
                &self.programs,
                address,
                &mut self.deferred_panic,
            );
            let _settled = Self::turn_for(placed, address);
        }
    }

    /// Sync desired fragment-program registrations and unregistrations before
    /// `address` services or submits a frame, holding any caught panic for
    /// report after [`SharedRasterHost::try_with`](super::SharedRasterHost::try_with)
    /// releases its borrow (ADR-0287).
    pub(super) fn flush_programs_for_slot(
        placed: &mut PlacedExecutor,
        programs: &super::HostPrograms,
        address: PresentationAddress,
        deferred_panic: &mut FirstPanic,
    ) {
        let mut caught = FirstPanic::new();
        let _sent = Self::sync_programs(placed, programs, Some(address), &mut caught);
        if !caught.is_held() {
            return;
        }
        if let Some(slot) = placed
            .slots
            .get_mut(&address)
            .filter(|_| placed.executor.inline().is_some())
        {
            slot.panic.absorb(caught);
        } else {
            deferred_panic.absorb(caught);
        }
    }

    /// Sync desired fragment-program registrations and unregistrations outside
    /// any window's frame (before a memory trim or deferred flush), turning an
    /// inline executor once when commands were sent and holding any panic in
    /// `caught`.
    pub(super) fn flush_programs_held(&mut self, caught: &mut FirstPanic) {
        let now = super::super::run_clock::now();
        self.flush_programs_at_held(now, false, caught);
    }

    /// Sync desired fragment-program registrations and unregistrations at `now`.
    /// When `from_owner_turn` is `true`, skips probing while an armed retry
    /// deadline is still in the future so pre-deadline wakes never spin.
    pub(super) fn flush_programs_at_held(
        &mut self,
        now: Instant,
        from_owner_turn: bool,
        caught: &mut FirstPanic,
    ) {
        let Some(placed) = self.placed.as_mut() else {
            return;
        };
        if from_owner_turn && placed.program_retry_at.is_some_and(|at| now < at) {
            placed.programs_attempted_in_turn = true;
            return;
        }
        let sent =
            Self::sync_programs_at(placed, &self.programs, None, now, from_owner_turn, caught);
        if sent && placed.executor.inline().is_some() {
            let _turned = caught.contain(|| placed.turn_executor());
        }
    }

    /// Send bounded desired-vs-synced fragment-program updates onto `placed` at
    /// the current run clock instant.
    pub(super) fn sync_programs(
        placed: &mut PlacedExecutor,
        programs: &super::HostPrograms,
        slot_for_turn: Option<PresentationAddress>,
        caught: &mut FirstPanic,
    ) -> bool {
        let now = super::super::run_clock::now();
        Self::sync_programs_at(placed, programs, slot_for_turn, now, false, caught)
    }

    /// Send bounded desired-vs-synced fragment-program updates onto `placed`.
    /// Unregistrations always precede registrations. Commands refused because a
    /// threaded lifecycle queue is full remain unsynced and arm a paced
    /// [`PlacedExecutor::program_retry_at`] deadline without re-firing `owner_turn_owed`
    /// while a deadline is already armed; a stopped or dead sender clears retry
    /// scheduling without repeating warnings.
    fn sync_programs_at(
        placed: &mut PlacedExecutor,
        programs: &super::HostPrograms,
        slot_for_turn: Option<PresentationAddress>,
        now: Instant,
        from_owner_turn: bool,
        caught: &mut FirstPanic,
    ) -> bool {
        placed.programs_attempted_in_turn = true;
        if programs.is_synced() {
            placed.program_retry_at = None;
            return false;
        }
        if placed.sender_closed
            || placed.sender.health() != flui_engine::executor::ExecutorHealth::Running
        {
            placed.sender_closed = true;
            placed.program_retry_at = None;
            return false;
        }
        let had_retry = placed.program_retry_at.is_some();
        let max_steps = flui_engine::MAX_REGISTERED_PROGRAMS.saturating_mul(2);
        let mut sent_any = false;
        for _ in 0..max_steps {
            let Some(step) = programs.next_step() else {
                break;
            };
            let (completion, command) = step.into_command();
            let sent = match placed.sender.send(command) {
                Ok(outcome) => Ok(outcome),
                Err(RasterSendError::Full(command)) if placed.executor.inline().is_some() => {
                    if let Some(address) = slot_for_turn {
                        let _turned = Self::turn_for(placed, address);
                    } else {
                        let _turned = caught.contain(|| placed.turn_executor());
                    }
                    placed.sender.send(*command)
                }
                Err(full @ RasterSendError::Full(_)) => Err(full),
                Err(other) => Err(other),
            };
            match sent {
                Ok(_) => {
                    sent_any = true;
                    programs.complete_step(completion);
                }
                Err(RasterSendError::Full(_)) => {
                    break;
                }
                Err(error) => {
                    let already_closed = std::mem::replace(&mut placed.sender_closed, true);
                    placed.program_retry_at = None;
                    if !already_closed {
                        let _logged = caught.contain(move || {
                            tracing::warn!(
                                %error,
                                "raster host: fragment program update was refused by the executor"
                            );
                        });
                    }
                    break;
                }
            }
        }
        if programs.is_synced()
            || placed.sender_closed
            || placed.sender.health() != flui_engine::executor::ExecutorHealth::Running
        {
            if placed.sender.health() != flui_engine::executor::ExecutorHealth::Running {
                placed.sender_closed = true;
            }
            placed.program_retry_at = None;
        } else {
            let keep_existing = placed.program_retry_at.filter(|at| now < *at);
            placed.program_retry_at = keep_existing.or_else(|| now.checked_add(PROGRAM_SYNC_RETRY));
            placed.owner_turn_owed |=
                !from_owner_turn && !had_retry && placed.program_retry_at.is_some();
        }
        sent_any
    }

    /// Send `command` for `address`'s window; one the full lifecycle queue
    /// refused is sent again once a turn has made room, since a change the
    /// owner made (a release before the native window goes, a visibility, a
    /// device retry) is not asked for again. A panic of that turn is held in
    /// `caught`.
    pub(super) fn send_with_room(
        placed: &mut PlacedExecutor,
        address: PresentationAddress,
        command: RasterCommand,
        caught: &mut FirstPanic,
    ) -> Result<SendOutcome, RasterSendError> {
        match placed.sender.send(command) {
            Err(RasterSendError::Full(command)) => {
                let _turned = caught.contain(|| Self::turn_for(placed, address));
                placed.sender.send(*command)
            }
            sent => sent,
        }
    }

    /// Turn the executor on `address`'s behalf and settle what the turn left
    /// for its slot: a refusal is logged, and a panic of the slot's commands
    /// or of the turn itself is held for the window's report after its
    /// frame. Answers whether the slot's own commands panicked. What the
    /// window does next (a new surface, another size, nothing until it
    /// changes) is read from the slot's record, not from the failure.
    pub(super) fn turn_for(placed: &mut PlacedExecutor, address: PresentationAddress) -> SlotTurn {
        Self::turn_ticks(placed, address, Ticks::None).0
    }

    /// [`turn_for`](Self::turn_for) with the `ticks` the turn draws, and what the executor did.
    pub(super) fn turn_ticks(
        placed: &mut PlacedExecutor,
        address: PresentationAddress,
        ticks: Ticks,
    ) -> (SlotTurn, StepOutcome) {
        let mut caught = FirstPanic::new();
        let outcome = caught
            .contain(|| placed.turn_with(ticks))
            .unwrap_or_default();
        // A raster thread's failures are taken with its settlements alone
        // (`drain_settled`), so the frame they came with is the one refused.
        let Some(slot) = placed
            .slots
            .get_mut(&address)
            .filter(|_| placed.executor.inline().is_some())
        else {
            caught.resume();
            return (SlotTurn::Clean, outcome);
        };
        let failure = placed.sender.take_failure(slot.slot);
        // The turn's own panic (a retired scene's `Drop`, a trim, a device
        // rebuild) goes to the window that turned it, for its report. The
        // slot's own panic takes precedence over it, as before this host
        // took a thread's failures with their settlements: it is this
        // window's, while the turn's may be another window's work, and the
        // executor records no order between the two.
        let painters = placed.sender.device().painter_epoch;
        (
            Self::hold_slot_failure(slot, failure, caught, painters),
            outcome,
        )
    }

    /// Settle `failure`, taken from `slot`'s executor slot, with `turned`,
    /// the panic of the turn that left it: a panic of the slot's commands is
    /// held for the window's report in precedence over the turn's (not by time:
    /// the executor records no order between them), and a refusal
    /// is logged last. The log and the refusal's drop run contained, their
    /// panic held with the slot's (a subscriber is user code), so a caller
    /// that drained settlements with the failure still hands them on. `painters` is the
    /// executor's painter-reset count as the slot's failure was taken.
    pub(super) fn hold_slot_failure(
        slot: &mut HostSlot,
        failure: Option<SlotFailure>,
        turned: FirstPanic,
        painters: PainterEpoch,
    ) -> SlotTurn {
        let refusal = match failure {
            Some(SlotFailure::Panicked(payload)) => {
                // The slot's own panic settles its frame `Retry`, whose retry repaints in full
                // after the frame-failure backoff (ADR-0258 §6), so the painter resets counted
                // by now (`painters`) are that retry's to answer: read again before the next
                // frame, they would repaint at once, into the same panic.
                slot.painters = painters;
                slot.panic.absorb(FirstPanic::from(payload));
                slot.panic.absorb(turned);
                return SlotTurn::Panicked;
            }
            refusal => refusal,
        };
        slot.panic.absorb(turned);
        match refusal {
            Some(SlotFailure::Refused(error)) => {
                let _logged = slot.panic.contain(move || {
                    tracing::warn!(%error, "raster host: the executor refused a window's command");
                    drop(error);
                });
            }
            Some(failure) => {
                let _logged = slot.panic.contain(move || {
                    tracing::warn!(?failure, "raster host: a window's slot failed");
                    drop(failure);
                });
            }
            None => {}
        }
        SlotTurn::Clean
    }

    /// Move the return of a given-up device on (ADR-0602), before `address`'s
    /// frame at `now`: `asked` when its application asked for a try. A full
    /// lifecycle queue is turned for that window's slot and sent to again.
    /// Answers whether the application is to be told that the device it asked
    /// for did not come.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn turn_device_return(
        &mut self,
        address: PresentationAddress,
        now: web_time::Instant,
        asked: bool,
    ) -> bool {
        let Some(placed) = self.placed.as_mut() else {
            return false;
        };
        if placed.sender.health() == flui_engine::executor::ExecutorHealth::Died {
            placed.device_return = super::device_return::DeviceReturn::default();
            return false;
        }
        // Out of its place for the turn, which lends the rest of the host.
        let mut returning = std::mem::take(&mut placed.device_return);
        returning.observe(placed.sender.device().health, now);
        if asked {
            returning.ask(address);
        }
        let mut made_room = FirstPanic::new();
        let mut caught = FirstPanic::new();
        caught.contain(|| {
            returning.turn(super::device_return::Turn {
                factory: &self.factory,
                placed,
                now,
                send: |placed: &mut PlacedExecutor, command| {
                    Self::send_with_room(placed, address, command, &mut made_room)
                },
            });
        });
        placed.device_return = returning;
        made_room.absorb(caught);
        made_room.contain(|| placed.spread_news());
        // What ran under the window's frame is the frame's to report, resumed
        // here as any turn's panic is. The refusal is taken after it, so a
        // frame that unwinds leaves it for the next.
        resume_unless_unwinding(made_room);
        placed.device_return.take_refusal(address)
    }

    /// The user acted in one of the windows ([`PlacedExecutor::user_acted`]).
    pub(super) fn user_acted(&mut self) {
        if let Some(placed) = self.placed.as_mut() {
            placed.user_acted();
        }
    }

    /// Follow the executor's record after a turn, so the waits for a device it
    /// just gave up on start now, and the other windows hear of a give-up or a
    /// return their own frames did not see.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn follow_device(&mut self, now: web_time::Instant) {
        if let Some(placed) = self.placed.as_mut() {
            let health = placed.sender.device().health;
            placed.device_return.observe(health, now);
            placed.spread_news();
        }
    }

    /// The panics of `address`'s frames since the last ones were taken: the first that failed a
    /// frame or a command of the window's, and the first that a frame shown all the same left a
    /// display list or an effect layer out for (ADR-0540 §5).
    pub(super) fn take_frame_panics(
        &mut self,
        address: PresentationAddress,
    ) -> [Option<CaughtPanic>; 2] {
        let Some(placed) = self.placed.as_mut() else {
            return [None, None];
        };
        let Some(slot) = placed.slots.get_mut(&address) else {
            return [None, None];
        };
        let failed = std::mem::replace(&mut slot.panic, FirstPanic::new()).into_caught();
        let left_out = placed.sender.take_left_out_panic(slot.slot);
        // Taken whether or not the window left one out itself, whose panic is the one reported.
        let popups = self.take_popups_left_out(address);
        let mut first = FirstPanic::new();
        for caught in [left_out, popups].into_iter().flatten() {
            first.absorb(FirstPanic::from(caught));
        }
        [failed, first.into_caught()]
    }

    /// Where the context's device stands.
    ///
    /// A backend that cannot rebuild where the executor runs (the web) is
    /// replaced by its owner, which retires the executor (ADR-0305 §8): the
    /// executor's give-up is then the rebuild the owner owes, not one the
    /// application must ask for, and a device the backend reports lost is
    /// lost before any turn has seen it.
    pub(crate) fn device_health(&self) -> DeviceHealth {
        let Some(placed) = self.placed.as_ref() else {
            return DeviceHealth::Healthy;
        };
        let health = placed.sender.device().health;
        // A raster thread's backend rebuilds where it runs: a native one.
        let Some(backend) = placed.executor.inline().map(RasterExecutor::backend) else {
            return health;
        };
        if backend.device_request_refusal().is_none()
            || !(health.is_lost() || backend.is_device_lost())
        {
            return health;
        }
        DeviceHealth::Rebuilding { attempts: 0 }
    }

    /// When the executor must next turn for a lost device (its next rebuild,
    /// or its request's deadline), for the
    /// loop's wake;
    /// `None` once it died, since a dead executor rebuilds nothing.
    pub(crate) fn device_retry_at(&self) -> Option<web_time::Instant> {
        self.placed
            .as_ref()
            .filter(|_| !self.executor_died())
            .and_then(|placed| placed.sender.device().retry_at)
    }

    /// Whether the executor died (ADR-0305 §9): terminal for every window.
    pub(super) fn executor_died(&self) -> bool {
        self.placed.as_ref().is_some_and(|placed| {
            placed.sender.health() == flui_engine::executor::ExecutorHealth::Died
        })
    }
}

impl PlacedExecutor {
    /// Whether the executor gave its device up. The web's owner replaces the
    /// whole context instead (ADR-0305 §8).
    pub(super) fn is_given_up(&self) -> bool {
        cfg!(not(target_arch = "wasm32"))
            && matches!(self.sender.device().health, DeviceHealth::GivenUp { .. })
    }

    /// The user acted in a window of this host: a given-up device is tried for
    /// at once, or once the pause after the last answer is over (ADR-0602 §1).
    pub(super) fn user_acted(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            // A give-up no frame has seen yet starts its waits here.
            let health = self.sender.device().health;
            self.device_return
                .observe(health, crate::app::runner::run_now());
            self.device_return.act();
        }
        #[cfg(target_arch = "wasm32")]
        debug_assert!(!self.is_given_up(), "BUG: the web gives no device up here");
    }

    /// Ask every window for a frame when the return has something each is to
    /// see ([`DeviceReturn::take_news`](super::device_return::DeviceReturn::take_news)).
    #[cfg(not(target_arch = "wasm32"))]
    fn spread_news(&mut self) {
        if self.device_return.take_news() {
            self.redraws.wake();
        }
    }

    /// When a frame of `address`'s window next has something to do for the
    /// return of a given-up device; `now` for at once.
    pub(super) fn return_deadline(
        &self,
        address: PresentationAddress,
        now: web_time::Instant,
    ) -> Option<web_time::Instant> {
        #[cfg(not(target_arch = "wasm32"))]
        let deadline = self.device_return.deadline(self, address, now);
        // Never given up there (`is_given_up`).
        #[cfg(target_arch = "wasm32")]
        let deadline = {
            let _ = address;
            self.is_given_up().then_some(now)
        };
        deadline
    }
}
