//! Owned observations of host state; no runtime or registry borrow escapes.

use flui_foundation::{PresentationAddress, UiRuntimeId};
use flui_scheduler::SchedulerPhase;

use super::{DispatchError, OwnerHost, Residence, RuntimeEntry};
use crate::ui_runtime::UiRuntime;

/// Current scheduling state of one published UI runtime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct RuntimeStatus {
    /// Current primary presentation, including while a close is awaiting delivery.
    pub primary: PresentationAddress,
    /// Observed scheduler phase, also available during runtime checkout.
    pub phase: SchedulerPhase,
    /// Whether the runtime's lifecycle currently allows frames.
    pub frames_enabled: bool,
    /// Whether frames serve the runtime: they are enabled, and the window
    /// system gives the ones it asks for (ADR-0507 §1).
    pub frames_run: bool,
    /// Whether the runtime is leased to an operation now: its own code is
    /// running, so none of its callbacks (subscribers, close handlers) can
    /// run until the lease returns.
    pub checked_out: bool,
    /// Whether its trees hold something to destroy
    /// ([`UiRuntime::has_retired`]); of a leased runtime, whether they did as
    /// the lease began.
    pub retired: bool,
}

impl RuntimeEntry {
    /// Whether its trees hold something to destroy, or did as its lease began.
    pub(super) fn retired(&self) -> bool {
        match &self.residence {
            Residence::Resident(runtime) => runtime.has_retired(),
            Residence::CheckedOut { retired } => *retired,
            Residence::RetiringCheckedOut => false,
        }
    }

    fn status(&self) -> RuntimeStatus {
        let scheduler = self
            .scheduler
            .upgrade()
            .expect("BUG: a resident or leased runtime owns its scheduler");
        RuntimeStatus {
            primary: PresentationAddress {
                ui_runtime_id: self.id,
                presentation_id: *self
                    .presentations
                    .first()
                    .expect("BUG: a published runtime has a presentation"),
            },
            phase: scheduler.phase(),
            frames_enabled: scheduler.frames_enabled(),
            frames_run: scheduler.frames_run(),
            checked_out: !matches!(self.residence, Residence::Resident(_)),
            retired: self.retired(),
        }
    }
}

impl OwnerHost {
    /// Whether a runtime is currently leased to an executing operation.
    /// Registry commits and completion effects run after this becomes false.
    ///
    /// # Errors
    /// A pure publication currently holds the registry.
    pub fn is_executing(&self) -> Result<bool, DispatchError> {
        self.core
            .state
            .try_borrow()
            .map(|state| state.active_runtime.is_some())
            .map_err(|_| DispatchError::Busy)
    }

    /// Snapshot runtime identities in installation order. Closed hosts return none.
    ///
    /// # Errors
    /// A pure publication currently holds the registry.
    pub fn runtime_ids(&self) -> Result<Vec<UiRuntimeId>, DispatchError> {
        let state = self
            .core
            .state
            .try_borrow()
            .map_err(|_| DispatchError::Busy)?;
        Ok(state
            .runtimes
            .iter()
            .filter(|entry| {
                !state.closed && !matches!(entry.residence, Residence::RetiringCheckedOut)
            })
            .map(|entry| entry.id)
            .collect())
    }

    /// Read scheduling state without borrowing the runtime, including during a frame.
    ///
    /// # Errors
    /// Refuses an absent runtime, closed host, or active publication.
    pub fn runtime_status(&self, id: UiRuntimeId) -> Result<RuntimeStatus, DispatchError> {
        let state = self
            .core
            .state
            .try_borrow()
            .map_err(|_| DispatchError::Busy)?;
        let index = state.runtime_index(id).map_err(DispatchError::from)?;
        Ok(state.runtimes[index].status())
    }

    /// The refresh interval presentation `address` paces by (its display's
    /// period, or the 60 Hz default while that is unknown), read between owner
    /// turns for the wake-deadline hook that re-arms the desktop pacing fallback.
    ///
    /// # Errors
    /// Refuses an absent presentation or closed host, and `Busy` while the
    /// runtime is leased to an operation or a publication holds the registry:
    /// its presentation is mid-turn and the hook is not consulted then.
    pub fn presentation_frame_interval(
        &self,
        address: PresentationAddress,
    ) -> Result<std::time::Duration, DispatchError> {
        let state = self
            .core
            .state
            .try_borrow()
            .map_err(|_| DispatchError::Busy)?;
        let index = state
            .presentation_index(address)
            .map_err(DispatchError::from)?;
        match &state.runtimes[index].residence {
            Residence::Resident(runtime) => Ok(runtime.frame_interval(address.presentation_id)),
            Residence::CheckedOut { .. } | Residence::RetiringCheckedOut => {
                Err(DispatchError::Busy)
            }
        }
    }

    /// Observe the active runtime's phase, otherwise the first frame transaction
    /// phase or first installed runtime's phase. A retiring active lease remains
    /// visible until it returns, even after host shutdown withdraws membership.
    ///
    /// # Errors
    /// A pure publication currently holds the registry.
    pub fn phase(&self) -> Result<Option<SchedulerPhase>, DispatchError> {
        let state = self
            .core
            .state
            .try_borrow()
            .map_err(|_| DispatchError::Busy)?;
        if let Some(id) = state.active_runtime {
            let entry = state
                .runtimes
                .iter()
                .find(|entry| entry.id == id)
                .expect("BUG: active lease retains its registry entry");
            return Ok(entry
                .scheduler
                .upgrade()
                .expect("BUG: active lease owns its scheduler")
                .phase()
                .into());
        }
        let mut first = None;
        for entry in &state.runtimes {
            if state.closed || matches!(entry.residence, Residence::RetiringCheckedOut) {
                continue;
            }
            let phase = entry.status().phase;
            if phase == SchedulerPhase::Frame {
                return Ok(Some(phase));
            }
            first.get_or_insert(phase);
        }
        Ok(first)
    }

    /// Earliest cached wall-clock deadline that a frame of the runtimes' windows serves, after
    /// all checkouts return: the
    /// minimum of each resident runtime's `UiRuntime::frame_due`, so a presentation's in-flight
    /// floor counts only where that runtime's host owes it (its
    /// `RuntimeHostServices::with_floor_owed` rule, the one its half of what keeps the
    /// application from being idle reads too). That rule runs under the registry borrow, so it
    /// reads its own state only and never reaches a runtime.
    /// Never reports an incomplete minimum by silently skipping an active runtime.
    /// Deadline extension queries and diagnostics run at owner execution frontiers;
    /// this observation never calls foreign code while holding the registry borrow.
    ///
    /// # Errors
    /// Returns `Busy` during runtime execution or a pure publication.
    pub fn next_wake(&self) -> Result<Option<web_time::Instant>, DispatchError> {
        self.earliest(UiRuntime::frame_due)
    }

    /// When a window of runtime `id` is to be asked for a frame that serves `at`, a deadline of the
    /// host's own ([`UiRuntime::frame_due_for`]).
    ///
    /// # Errors
    /// Refuses an absent runtime or closed host, and `Busy` during runtime execution or a pure
    /// publication.
    pub fn frame_due_for(
        &self,
        id: UiRuntimeId,
        at: web_time::Instant,
    ) -> Result<Option<web_time::Instant>, DispatchError> {
        let state = self
            .core
            .state
            .try_borrow()
            .map_err(|_| DispatchError::Busy)?;
        let index = state.runtime_index(id).map_err(DispatchError::from)?;
        match &state.runtimes[index].residence {
            Residence::Resident(runtime) => Ok(runtime.frame_due_for(at)),
            Residence::CheckedOut { .. } | Residence::RetiringCheckedOut => {
                Err(DispatchError::Busy)
            }
        }
    }

    /// When the host gives the runtimes a turn of its own that carries no frame: at the earliest
    /// deadline of those that run no frames, and where a frame that was to serve one does not
    /// come, a bound after its work began to wait
    /// ([`UiRuntime::owner_turn_due`](crate::ui_runtime::UiRuntime::owner_turn_due), ADR-0507).
    ///
    /// # Errors
    /// Returns `Busy` during runtime execution or a pure publication.
    pub fn next_background_wake(&self) -> Result<Option<web_time::Instant>, DispatchError> {
        self.earliest(UiRuntime::owner_turn_due)
    }

    /// The earliest instant `of` names for a resident runtime.
    fn earliest(
        &self,
        of: impl Fn(&UiRuntime) -> Option<web_time::Instant>,
    ) -> Result<Option<web_time::Instant>, DispatchError> {
        let state = self
            .core
            .state
            .try_borrow()
            .map_err(|_| DispatchError::Busy)?;
        if state.active_runtime.is_some() {
            return Err(DispatchError::Busy);
        }
        Ok(state
            .runtimes
            .iter()
            .filter_map(|entry| match &entry.residence {
                Residence::Resident(runtime) if !state.closed => of(runtime),
                _ => None,
            })
            .min())
    }

    /// The runtimes a turn of the owner serves now, in installation order: those that run no
    /// frames, and those whose frames do not come
    /// ([`UiRuntime::owner_turn_due`](crate::ui_runtime::UiRuntime::owner_turn_due)), which run
    /// none from here until a window of theirs is given one. A window system gives a window
    /// nobody sees no frame, so the host gives each of them a turn of its own
    /// ([`RuntimeOperation::Background`](super::RuntimeOperation::Background),
    /// ADR-0507). Empty for a closed host; a runtime leased now is left out.
    ///
    /// # Errors
    /// A pure publication currently holds the registry.
    pub fn runtimes_without_frames(&self) -> Result<Vec<UiRuntimeId>, DispatchError> {
        self.runtimes_where(UiRuntime::served_by_owner_turn)
    }

    /// The runtimes whose trees left something to destroy
    /// ([`UiRuntime::has_retired`](crate::ui_runtime::UiRuntime::has_retired)), in installation
    /// order. While there are any, the host gives each a
    /// [`RuntimeOperation::FreeRetired`](super::RuntimeOperation::FreeRetired) in a turn of its
    /// loop behind the input that waits (ADR-0541 §3). Empty for a closed host; a runtime leased now is left
    /// out.
    ///
    /// # Errors
    /// A pure publication currently holds the registry.
    pub fn runtimes_to_free(&self) -> Result<Vec<UiRuntimeId>, DispatchError> {
        self.runtimes_where(UiRuntime::has_retired)
    }

    fn runtimes_where(
        &self,
        serves: impl Fn(&UiRuntime) -> bool,
    ) -> Result<Vec<UiRuntimeId>, DispatchError> {
        let state = self
            .core
            .state
            .try_borrow()
            .map_err(|_| DispatchError::Busy)?;
        Ok(state
            .runtimes
            .iter()
            .filter(|entry| {
                !state.closed
                    && matches!(&entry.residence, Residence::Resident(runtime) if serves(runtime))
            })
            .map(|entry| entry.id)
            .collect())
    }
}
