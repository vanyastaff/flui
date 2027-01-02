//! Closed frame delivery and strong runtime checkout.

use std::rc::{Rc, Weak};

use flui_foundation::{PresentationAddress, UiRuntimeId, panic::FirstPanic};

use crate::ui_runtime::UiRuntime;
use crate::ui_runtime::popups::OpenPopups;

use super::text_sizing::{AnsweringDelivery, FrameRun};
use super::{
    DeliveryClaim, OwnerCore, OwnerHost, OwnerWork, PublicationError, RecoveryState, Residence,
    RetiredRuntime, RuntimeWork, retire_value, retire_work,
};

/// Native work borrowed for one owner delivery, never stored in the registry.
pub trait OwnerEffects {
    /// Record an admitted runtime lifecycle observation at its FIFO execution point.
    fn runtime_lifecycle(&self, runtime: UiRuntimeId, state: flui_scheduler::AppLifecycleState);
    /// Every runtime present at the stop operation has been notified or retired.
    /// Called after all checkouts return, including when a listener failed.
    fn runtimes_stopped(&self, recovery: RecoveryState);
    /// Withdraw all listed native bindings before retiring any of their resources.
    /// Active driver leases retain resources until return; bindings from another
    /// host incarnation must remain untouched. Called once for host shutdown.
    fn retire_host(&self, presentations: &[PresentationAddress], recovery: RecoveryState);
    /// Apply native surface metrics before the addressed logical metrics change.
    fn resize_surface(
        &self,
        address: PresentationAddress,
        metrics: flui_foundation::geometry::WindowMetrics,
    );
    /// Invoke the concrete driver installed for this exact surface binding.
    fn frame(&self, address: PresentationAddress, runtime: &mut UiRuntime);
    /// Give `runtime` its turn without a frame
    /// ([`RuntimeOperation::Background`](super::RuntimeOperation::Background)).
    /// The host runs [`UiRuntime::pump_background`] in it, with the work its drivers have.
    fn background(&self, id: UiRuntimeId, runtime: &mut UiRuntime);
    /// Withdraw native routing and retire resources before terminal UI callbacks.
    fn retire_presentation(
        &self,
        address: PresentationAddress,
        surviving_primary: Option<PresentationAddress>,
    );
    /// Complete application work after runtime checkout has returned.
    fn after_turn(&self, recovery: RecoveryState);
    /// Resolve one owned numeric frontier after every runtime loan has ended.
    /// Return it when no native producer accepts it; the owner then parks it.
    fn text_sizing(
        &self,
        frontier: super::TextSizingFrontier,
        recovery: RecoveryState,
    ) -> Option<super::TextSizingFrontier>;
    /// Whether this host acts on a presentation's demand for its display's
    /// highest refresh rate. A host that answers `false` is never told, and its
    /// runtimes arm no hold and report no hold deadline.
    fn tracks_frame_rate_demand(&self) -> bool;
    /// A presentation's demand for its display's highest refresh rate changed.
    ///
    /// Delivered after the runtime that decided it has returned to the owner,
    /// and never for a presentation that has retired. The owner remembers what
    /// it delivered, so a hook that panics is offered the same change again at
    /// the next work item. The runtime has no platform edge: the host turns the
    /// change into a request to the presentation's window.
    fn frame_rate_demand_changed(
        &self,
        address: PresentationAddress,
        demand: crate::frame_rate_demand::FrameRateDemand,
    );
    /// Request another owner opportunity without fabricating a frame delivery.
    fn request_continuation(&self) -> bool;
}

/// Whether accepted work ran in this call or joined an existing owner turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "accepted work runs in this call or joins the current owner turn"
)]
pub enum Delivery {
    /// This call acquired the owner turn and started delivery.
    Driven,
    /// The current owner turn will deliver this work later.
    Queued,
}

/// An owner-local dispatch target is no longer available.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DispatchError {
    /// This host used its final preference revision; old revisions are never reissued.
    #[error("the host preference revision space is exhausted")]
    PreferenceRevisionExhausted,
    /// A terminal close has already fenced this exact presentation.
    #[error("the presentation is closing")]
    PresentationClosing,
    /// The host that minted this handle has been destroyed.
    #[error("the owner host no longer exists")]
    OwnerGone,
    /// The host has withdrawn all admission.
    #[error("the owner host is closed")]
    Closed,
    /// The runtime incarnation is absent.
    #[error("the UI runtime is no longer installed")]
    UnknownRuntime,
    /// The presentation incarnation is absent.
    #[error("the presentation is no longer installed")]
    UnknownPresentation,
    /// A runtime is already checked out or a publication owns the registry.
    #[error("the UI runtime is busy")]
    Busy,
    /// The runtime's command inbox has no room for this request.
    #[error("the UI runtime's command inbox is full")]
    InboxFull,
}

impl From<PublicationError> for DispatchError {
    fn from(error: PublicationError) -> Self {
        match error {
            PublicationError::PresentationClosing => Self::PresentationClosing,
            PublicationError::Closed => Self::Closed,
            // Only the preparation of a presentation leases a seal, and no dispatch prepares one.
            PublicationError::UnknownRuntime | PublicationError::RenderOwners(_) => {
                Self::UnknownRuntime
            }
            PublicationError::UnknownPresentation => Self::UnknownPresentation,
            PublicationError::Busy => Self::Busy,
            PublicationError::ForeignOwner => Self::OwnerGone,
        }
    }
}

/// Weak authority to deliver frames for one installed presentation incarnation.
#[derive(Clone)]
pub struct FrameDispatcher {
    owner: Weak<OwnerCore>,
    address: PresentationAddress,
}

impl std::fmt::Debug for FrameDispatcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FrameDispatcher")
            .field("address", &self.address)
            .finish_non_exhaustive()
    }
}

impl FrameDispatcher {
    /// Invalidate this presentation after its native surface was recreated.
    ///
    /// # Errors
    /// Refuses an expired or closing target, closed host, or active publication.
    pub fn surface_restored(&self, effects: &dyn OwnerEffects) -> Result<Delivery, DispatchError> {
        let core = self.owner.upgrade().ok_or(DispatchError::OwnerGone)?;
        core.deliver(RuntimeWork::SurfaceRestored(self.address), effects)
    }

    /// Admit a real frame delivery, [`HostInput::Frame`](crate::HostInput::Frame)
    /// with the host's [`FrameRequest`](flui_platform::FrameRequest) on the event timeline. A bare
    /// vsync is a request that knows nothing else. Nested calls join the same owner
    /// FIFO.
    ///
    /// # Errors
    /// Refuses an expired host or exact presentation, or an active publication.
    pub fn deliver(
        &self,
        request: impl Into<flui_platform::FrameRequest>,
        effects: &dyn OwnerEffects,
    ) -> Result<Delivery, DispatchError> {
        let core = self.owner.upgrade().ok_or(DispatchError::OwnerGone)?;
        core.deliver(
            RuntimeWork::Frame(self.address, FrameRun::first(request.into())),
            effects,
        )
    }
}

impl OwnerCore {
    pub(super) fn deliver(
        self: &Rc<Self>,
        work: RuntimeWork,
        effects: &dyn OwnerEffects,
    ) -> Result<Delivery, DispatchError> {
        let _callback = self.begin_callback(effects)?;
        let starts_turn = {
            let mut state = self
                .state
                .try_borrow_mut()
                .map_err(|_| DispatchError::Busy)?;
            let index = work.validate_admission(&state)?;
            if let RuntimeWork::Close(address) = &work {
                state.runtimes[index].closing.push(address.presentation_id);
            }
            let carried_work = !state.queue.is_empty();
            let merged = state.queue.back_mut().is_some_and(|pending| match pending {
                OwnerWork::Runtime(previous) => previous.merge_pending_state(&work),
                _ => false,
            });
            if !merged {
                state.queue.push_back(OwnerWork::Runtime(work));
            }
            if !carried_work && state.claim == DeliveryClaim::Idle && state.callback_remaining != 0
            {
                state.claim = DeliveryClaim::Executing;
                true
            } else {
                false
            }
        };
        if starts_turn {
            self.drive(effects);
            Ok(Delivery::Driven)
        } else {
            Ok(Delivery::Queued)
        }
    }
}

impl OwnerHost {
    /// Notify every runtime of terminal shutdown as one closed owner operation.
    /// All sibling notifications finish before reentrant work or publications run.
    ///
    /// # Errors
    /// Refuses a closed host or an active publication.
    pub fn stop_runtimes(&self, effects: &dyn OwnerEffects) -> Result<Delivery, DispatchError> {
        let _callback = self.core.begin_callback(effects)?;
        let starts = {
            let mut state = self.core.state.borrow_mut();
            if state.closed {
                return Err(DispatchError::Closed);
            }
            state.queue.push_back(OwnerWork::StopRuntimes);
            if state.claim == DeliveryClaim::Idle && state.callback_remaining != 0 {
                state.claim = DeliveryClaim::Executing;
                true
            } else {
                false
            }
        };
        if starts {
            self.core.drive(effects);
        }
        Ok(if starts {
            Delivery::Driven
        } else {
            Delivery::Queued
        })
    }

    /// Acquire weak frame authority without exposing a runtime borrow.
    ///
    /// # Errors
    /// Refuses an absent presentation, closed host, or active publication.
    pub fn frame_dispatcher(
        &self,
        address: PresentationAddress,
    ) -> Result<FrameDispatcher, DispatchError> {
        self.core
            .state
            .try_borrow()
            .map_err(|_| DispatchError::Busy)?
            .authorizer(address)?;
        Ok(FrameDispatcher {
            owner: Rc::downgrade(&self.core),
            address,
        })
    }

    /// Spend one finite owner opportunity on accepted work. No frame is added.
    pub fn continue_work(&self, effects: &dyn OwnerEffects) {
        let _callback = self
            .core
            .begin_callback(effects)
            .expect("BUG: continuation requested during pure publication");
        self.core.continue_work(effects);
    }

    /// Withdraw logical membership and native routing before retiring work.
    /// An active lease retires on return; it never restores a runtime into
    /// this closed host or a replacement host. Reentrant shutdown is inert.
    pub fn shutdown(&self, effects: &dyn OwnerEffects) {
        let (retired, queued, presentations, idle) = {
            let mut state = self.core.state.borrow_mut();
            if state.closed {
                return;
            }
            state.closed = true;
            let queued = std::mem::take(&mut state.queue);
            state.continuation = None;
            let entries = std::mem::take(&mut state.runtimes);
            let mut retired = Vec::new();
            let mut presentations = Vec::new();
            for mut entry in entries {
                presentations.extend(entry.presentations.iter().map(|&presentation_id| {
                    PresentationAddress {
                        ui_runtime_id: entry.id,
                        presentation_id,
                    }
                }));
                match entry.residence {
                    Residence::Resident(_) => retired.push(RetiredRuntime::Entry(entry)),
                    Residence::CheckedOut | Residence::RetiringCheckedOut => {
                        entry.residence = Residence::RetiringCheckedOut;
                        state.runtimes.push(entry);
                    }
                }
            }
            (
                retired,
                queued,
                presentations,
                state.claim == DeliveryClaim::Idle,
            )
        };
        self.core.retired.borrow_mut().extend(retired);
        // retire_host runs contained so queued work is still retired.
        let mut first_failure = FirstPanic::new();
        first_failure.contain(|| {
            effects.retire_host(&presentations, RecoveryState::current(&FirstPanic::new()));
        });
        for work in queued {
            match work {
                OwnerWork::Install(install) => {
                    // A cancelled installation runs contained so the rest are cancelled.
                    let recovery = RecoveryState::current(&first_failure);
                    first_failure.contain(|| {
                        install.cancel(recovery);
                    });
                }
                work @ (OwnerWork::Runtime(_) | OwnerWork::StopRuntimes) => {
                    retire_work(work, &mut first_failure);
                }
            }
        }
        if idle {
            self.core.drain_retired(&mut first_failure);
        }
        first_failure.resume();
    }

    /// Whether any resident runtime has a parked settledness wait awaiting an answer.
    /// Returns `false` while the registry is busy or closed so a turn with no parked
    /// wait allocates nothing (ADR-0400 §3).
    #[must_use]
    pub fn awaits_settled_answer(&self) -> bool {
        let Ok(state) = self.core.state.try_borrow() else {
            return false;
        };
        if state.closed || state.active_runtime.is_some() {
            return false;
        }
        state.runtimes.iter().any(|entry| match &entry.residence {
            Residence::Resident(runtime) => runtime.awaits_settled_answer(),
            Residence::CheckedOut | Residence::RetiringCheckedOut => false,
        })
    }

    /// Gather every resident runtime's half of what keeps the application unsettled
    /// into `into`.
    ///
    /// # Errors
    /// Returns `DispatchError::Busy` while a runtime is checked out or a publication
    /// holds the registry.
    pub fn gather_unsettled(
        &self,
        into: &mut crate::settledness::UnsettledCauses,
    ) -> Result<(), DispatchError> {
        let state = self
            .core
            .state
            .try_borrow()
            .map_err(|_| DispatchError::Busy)?;
        if state.closed {
            return Ok(());
        }
        if state.active_runtime.is_some() {
            return Err(DispatchError::Busy);
        }
        for entry in &state.runtimes {
            match &entry.residence {
                Residence::Resident(runtime) => runtime.unsettled(into),
                Residence::CheckedOut | Residence::RetiringCheckedOut => {
                    return Err(DispatchError::Busy);
                }
            }
        }
        Ok(())
    }

    /// Answer every resident runtime's parked settledness waits from the composed
    /// `unsettled` causes (`HostHalf::Complete`). Each runtime is checked out through
    /// `RuntimeLease` before its answer runs, so no registry borrow is held across
    /// agent replies or platform wakes, and a panic in one runtime does not skip the
    /// rest or lose the lease.
    ///
    /// # Errors
    /// Returns `DispatchError::Busy` while a runtime is checked out or a publication
    /// holds the registry.
    ///
    /// # Panics
    /// Resumes the first panic raised while answering a runtime's parked waits, after
    /// every remaining resident runtime has been answered, leases have been returned,
    /// and any retired runtimes have been drained.
    pub fn answer_settled(
        &self,
        unsettled: &crate::settledness::UnsettledCauses,
    ) -> Result<(), DispatchError> {
        let ids: Vec<UiRuntimeId> = {
            let state = self
                .core
                .state
                .try_borrow()
                .map_err(|_| DispatchError::Busy)?;
            if state.closed {
                return Ok(());
            }
            if state.active_runtime.is_some() {
                return Err(DispatchError::Busy);
            }
            state
                .runtimes
                .iter()
                .filter_map(|entry| match &entry.residence {
                    Residence::Resident(runtime) if runtime.awaits_settled_answer() => {
                        Some(entry.id)
                    }
                    _ => None,
                })
                .collect()
        };
        let mut first = FirstPanic::new();
        for id in ids {
            let Ok(mut lease) = RuntimeLease::checkout_runtime(&self.core, id) else {
                continue;
            };
            first.contain(|| {
                if let Some(runtime) = lease.runtime.as_deref_mut() {
                    runtime.answer_settled(
                        unsettled.at(),
                        crate::settledness::HostHalf::Complete(unsettled),
                    );
                }
            });
            let incoming = RecoveryState::current(&first);
            lease.return_to_owner(&mut first, incoming);
        }
        self.core.drain_retired(&mut first);
        first.resume();
        Ok(())
    }
}

struct RuntimeLease {
    core: Rc<OwnerCore>,
    id: UiRuntimeId,
    runtime: Option<Box<UiRuntime>>,
}

impl RuntimeLease {
    fn checkout(core: &Rc<OwnerCore>, work: &RuntimeWork) -> Result<Self, DispatchError> {
        Self::checkout_validated(core, |state| work.validate(state))
    }

    fn checkout_runtime(core: &Rc<OwnerCore>, id: UiRuntimeId) -> Result<Self, DispatchError> {
        Self::checkout_validated(core, |state| {
            state.runtime_index(id).map_err(DispatchError::from)
        })
    }

    fn checkout_validated(
        core: &Rc<OwnerCore>,
        validate: impl FnOnce(&super::OwnerState) -> Result<usize, DispatchError>,
    ) -> Result<Self, DispatchError> {
        let runtime = {
            let mut state = core.state.borrow_mut();
            let index = validate(&state)?;
            let entry = &mut state.runtimes[index];
            let previous = std::mem::replace(&mut entry.residence, Residence::CheckedOut);
            let Residence::Resident(runtime) = previous else {
                entry.residence = previous;
                return Err(DispatchError::Busy);
            };
            state.active_runtime = Some(runtime.id());
            runtime
        };
        runtime.owner_checkout_active.set(true);
        runtime.set_text_commits_checked_out(true);
        Ok(Self {
            core: Rc::clone(core),
            id: runtime.id(),
            runtime: Some(runtime),
        })
    }

    /// Refresh while the registry is released, then return the runtime before
    /// invoking observers. Unwinding restoration itself never queries user code.
    fn return_to_owner(self, first: &mut FirstPanic, incoming: RecoveryState) {
        let runtime = self
            .runtime
            .as_deref()
            .expect("BUG: returning lease owns its runtime");
        // Grants a platform entry queued while the runtime was out of its
        // slot run before it goes back (ADR-0142 item 6).
        // The checkout anchor runs contained so the lease is returned.
        first.contain(|| runtime.finish_checkout());
        let state = if first.is_held() {
            RecoveryState::PreservingFailure
        } else {
            incoming
        };
        // Deadline refresh runs contained so the lease is returned.
        first.contain(|| {
            runtime.refresh_deadline_observations(state);
        });
        let reports = runtime.take_pending_sampling_reports();
        drop(self);
        // Sampling reports deliver contained after the lease is released.
        first.contain(|| reports.deliver());
    }
}

impl Drop for RuntimeLease {
    fn drop(&mut self) {
        let Some(runtime) = self.runtime.take() else {
            return;
        };
        runtime.owner_checkout_active.set(false);
        runtime.set_text_commits_checked_out(false);
        let retired = {
            let mut state = self.core.state.borrow_mut();
            if state.active_runtime == Some(self.id) {
                state.active_runtime = None;
            }
            match state.runtimes.iter().position(|entry| entry.id == self.id) {
                Some(index) if matches!(state.runtimes[index].residence, Residence::CheckedOut) => {
                    state.runtimes[index].residence = Residence::Resident(runtime);
                    None
                }
                Some(index)
                    if matches!(
                        state.runtimes[index].residence,
                        Residence::RetiringCheckedOut
                    ) =>
                {
                    state.runtimes[index].residence = Residence::Resident(runtime);
                    Some(RetiredRuntime::Entry(state.runtimes.remove(index)))
                }
                _ => Some(RetiredRuntime::Runtime(runtime)),
            }
        };
        if let Some(retired) = retired {
            self.core.retired.borrow_mut().push(retired);
        }
    }
}

impl OwnerCore {
    /// Completion effects can change sources through retained capabilities.
    /// Visit the finite resident identity snapshot with no registry borrow held.
    fn refresh_resident_deadlines(self: &Rc<Self>, first: &mut FirstPanic) {
        let ids: smallvec::SmallVec<[UiRuntimeId; 2]> = {
            let state = self.state.borrow();
            state
                .runtimes
                .iter()
                .filter(|entry| !state.closed && matches!(entry.residence, Residence::Resident(_)))
                .map(|entry| entry.id)
                .collect()
        };
        for id in ids {
            let Ok(lease) = RuntimeLease::checkout_runtime(self, id) else {
                continue;
            };
            let incoming = RecoveryState::current(first);
            lease.return_to_owner(first, incoming);
        }
    }

    /// Start the OS drag sessions resident runtimes decided on (ADR-0211 §7).
    ///
    /// Runs once the outermost callback has finished, so no dispatch, borrow,
    /// lease or frame is in progress. Each runtime is checked out only to take
    /// its requests and, later, to hear refusals; it is resident while a
    /// window's start runs, because a backend may run the OS's modal loop
    /// inside the start and deliver this runtime's input and frames from it.
    pub(super) fn enter_pending_os_drags(self: &Rc<Self>, first: &mut FirstPanic) {
        let ids: Vec<_> = {
            let state = self.state.borrow();
            if state.closed || state.claim != DeliveryClaim::Idle {
                return;
            }
            state
                .runtimes
                .iter()
                .filter(|entry| match &entry.residence {
                    Residence::Resident(runtime) => runtime.has_pending_os_drags(),
                    _ => false,
                })
                .map(|entry| entry.id)
                .collect()
        };
        for id in ids {
            let Ok(lease) = RuntimeLease::checkout_runtime(self, id) else {
                continue;
            };
            // A runtime's take runs contained so the others still run; its
            // failure joins `first` only after the lease is returned.
            let mut take_failure = FirstPanic::new();
            let taken = take_failure.contain(|| {
                lease
                    .runtime
                    .as_deref()
                    .expect("BUG: an active lease owns its runtime")
                    .take_os_drag_starts()
            });
            let incoming = RecoveryState::current(first);
            lease.return_to_owner(first, incoming);
            let Some(entries) = taken else {
                first.absorb(take_failure);
                continue;
            };
            let refused = crate::ui_runtime::start_os_drags(entries, first);
            if refused.is_empty() {
                continue;
            }
            // A start's modal loop may have closed the runtime meanwhile; its
            // sessions went with it.
            let Ok(lease) = RuntimeLease::checkout_runtime(self, id) else {
                continue;
            };
            // A runtime's notification runs contained so the others still run.
            first.contain(|| {
                lease
                    .runtime
                    .as_deref()
                    .expect("BUG: an active lease owns its runtime")
                    .os_drags_refused(refused);
            });
            let incoming = RecoveryState::current(first);
            lease.return_to_owner(first, incoming);
        }
        self.drain_retired(first);
    }

    pub(super) fn continue_work(self: &Rc<Self>, effects: &dyn OwnerEffects) {
        let claimed = {
            let mut state = self.state.borrow_mut();
            if state.claim != DeliveryClaim::Idle
                || state.queue.is_empty()
                || state.callback_remaining == 0
            {
                false
            } else {
                state.claim = DeliveryClaim::Executing;
                true
            }
        };
        if claimed {
            self.drive(effects);
        }
    }

    /// Tell the host every demand that differs from the one last delivered for
    /// its presentation. A demand counts as delivered only once the host's hook
    /// returned, so one that failed is offered again by the next work item.
    fn deliver_frame_rate_demands(
        &self,
        effects: &dyn OwnerEffects,
        runtime: UiRuntimeId,
        demands: &[(
            flui_foundation::PresentationId,
            crate::frame_rate_demand::FrameRateDemand,
        )],
        failure: &mut FirstPanic,
    ) {
        // Presentations that left the runtime owe the host nothing more.
        self.state
            .borrow_mut()
            .frame_rate_delivered
            .retain(|address, _| {
                address.ui_runtime_id != runtime
                    || demands.iter().any(|(id, _)| *id == address.presentation_id)
            });
        for &(presentation_id, demand) in demands {
            let address = PresentationAddress {
                ui_runtime_id: runtime,
                presentation_id,
            };
            let delivered = {
                let state = self.state.borrow();
                if state.authorizer(address).is_err() {
                    continue;
                }
                state
                    .frame_rate_delivered
                    .get(&address)
                    .copied()
                    .unwrap_or_default()
            };
            if delivered == demand {
                continue;
            }
            // A frame-rate demand change runs contained so delivery continues.
            if failure
                .contain(|| {
                    effects.frame_rate_demand_changed(address, demand);
                })
                .is_some()
            {
                self.state
                    .borrow_mut()
                    .frame_rate_delivered
                    .insert(address, demand);
            }
        }
    }

    /// Before a presentation is forgotten, tell the host it no longer wants the
    /// high refresh rate, if the host was last told it did.
    pub(super) fn release_frame_rate_demand(
        &self,
        effects: &dyn OwnerEffects,
        address: PresentationAddress,
        failure: &mut FirstPanic,
    ) {
        let delivered = self
            .state
            .borrow_mut()
            .frame_rate_delivered
            .remove(&address);
        if delivered != Some(crate::frame_rate_demand::FrameRateDemand::Active) {
            return;
        }
        // A frame-rate demand release runs contained so the claim is released.
        failure.contain(|| {
            effects.frame_rate_demand_changed(
                address,
                crate::frame_rate_demand::FrameRateDemand::Idle,
            );
        });
    }

    fn drain_retired(&self, first_failure: &mut FirstPanic) {
        loop {
            let retired = std::mem::take(&mut *self.retired.borrow_mut());
            if retired.is_empty() {
                break;
            }
            for value in retired {
                retire_value(value, first_failure);
            }
        }
    }

    /// The popups open in the windows of every UI runtime but `pressed`, by runtime: what a press
    /// that runtime is about to route takes away. Allocates nothing where none is open.
    pub(super) fn popups_elsewhere(&self, pressed: UiRuntimeId) -> Vec<(UiRuntimeId, OpenPopups)> {
        let state = self.state.borrow();
        let others = state.runtimes.iter().filter(|entry| entry.id != pressed);
        others
            .filter_map(|entry| match &entry.residence {
                Residence::Resident(runtime) => {
                    let open = runtime.popups_outside(None);
                    (!open.is_empty()).then_some((entry.id, open))
                }
                _ => None,
            })
            .collect()
    }

    /// Take `popups` away before any work already accepted, which came after the press that closes
    /// them (ADR-0536 §9): each runtime's in a work item of its own, once this one's is back.
    pub(super) fn dismiss_next(&self, popups: Vec<(UiRuntimeId, OpenPopups)>) {
        if popups.is_empty() {
            return;
        }
        let mut state = self.state.borrow_mut();
        if state.closed {
            return;
        }
        for (runtime, open) in popups {
            let work = RuntimeWork::PressedElsewhere(runtime, open);
            state.queue.push_front(OwnerWork::Runtime(work));
        }
    }

    pub(super) fn drive(self: &Rc<Self>, effects: &dyn OwnerEffects) {
        struct ClaimGuard<'a>(&'a OwnerCore);
        impl Drop for ClaimGuard<'_> {
            fn drop(&mut self) {
                self.0.state.borrow_mut().claim = DeliveryClaim::Idle;
            }
        }
        let claim_guard = ClaimGuard(self);
        let mut first_failure = FirstPanic::new();
        let mut completing_stop = false;
        loop {
            let next = {
                let mut state = self.state.borrow_mut();
                if state.callback_remaining == 0 {
                    None
                } else {
                    let next = state.queue.pop_front();
                    if next.is_some() {
                        state.callback_remaining -= 1;
                    } else if state.queue.capacity() > 64 {
                        state.queue.shrink_to(64);
                    }
                    next
                }
            };
            let Some(work) = next else { break };
            let failure = match work {
                OwnerWork::StopRuntimes => {
                    let ids: Vec<_> = self
                        .state
                        .borrow()
                        .runtimes
                        .iter()
                        .map(|entry| entry.id)
                        .collect();
                    let mut first = FirstPanic::new();
                    for id in ids {
                        let work = RuntimeWork::Runtime(id, super::RuntimeOperation::Stop);
                        let Ok(mut lease) = RuntimeLease::checkout(self, &work) else {
                            continue;
                        };
                        let address = work.report_address(
                            lease
                                .runtime
                                .as_deref()
                                .expect("BUG: stop owns runtime lease"),
                        );
                        // Stopping runtime work runs contained so the lease is returned.
                        let mut failure = FirstPanic::new();
                        failure.contain(|| {
                            work.run(
                                self,
                                lease
                                    .runtime
                                    .as_deref_mut()
                                    .expect("BUG: stop owns runtime lease"),
                                effects,
                            );
                        });
                        if let Some(payload) = failure.held() {
                            lease
                                .runtime
                                .as_deref_mut()
                                .expect("BUG: stop owns runtime lease")
                                .report_contained_panic(address, payload, failure.held_location());
                        }
                        let incoming = if first.is_held() {
                            RecoveryState::PreservingFailure
                        } else {
                            RecoveryState::current(&first_failure)
                        };
                        lease.return_to_owner(&mut failure, incoming);
                        first.absorb(failure);
                    }
                    // The runtimes-stopped notification runs contained after the stop.
                    let recovery = RecoveryState::current(&first);
                    first.contain(|| {
                        effects.runtimes_stopped(recovery);
                    });
                    // Terminal notification must finish accepted reentry within
                    // this callback's budget before resuming its first failure.
                    completing_stop |= first.is_held();
                    first
                }
                OwnerWork::Install(install) => {
                    self.state.borrow_mut().claim = DeliveryClaim::Completing;
                    // An installation's commit runs contained so the first failure is kept.
                    let mut commit_failure = FirstPanic::new();
                    let recovery = RecoveryState::current(&first_failure);
                    match commit_failure.contain(|| install.commit(recovery)) {
                        None => commit_failure,
                        Some(None) => FirstPanic::new(),
                        Some(Some(super::CommittedInstall { initial, receipt })) => {
                            self.state.borrow_mut().claim = DeliveryClaim::Executing;
                            let address = initial.address;
                            let work = RuntimeWork::Initialize(initial);
                            let mut first = FirstPanic::new();
                            // A window installed covered owes its surface from the start.
                            let mut owed = Vec::new();
                            let outcome = match RuntimeLease::checkout(self, &work) {
                                Ok(mut lease) => {
                                    // Initial runtime work runs contained so the lease is returned.
                                    first.contain(|| {
                                        work.run(
                                            self,
                                            lease
                                                .runtime
                                                .as_deref_mut()
                                                .expect("BUG: initialization owns runtime lease"),
                                            effects,
                                        );
                                    });
                                    if let Some(payload) = first.held() {
                                        lease
                                            .runtime
                                            .as_deref()
                                            .expect("BUG: initialization retains its runtime lease")
                                            .report_contained_panic(
                                                address,
                                                payload,
                                                first.held_location(),
                                            );
                                    }
                                    let failed = first.is_held();
                                    owed = first
                                        .contain(|| {
                                            lease
                                                .runtime
                                                .as_deref()
                                                .expect(
                                                    "BUG: initialization retains its runtime lease",
                                                )
                                                .owed_frame_requests()
                                        })
                                        .unwrap_or_default();
                                    lease.return_to_owner(
                                        &mut first,
                                        RecoveryState::current(&first_failure),
                                    );
                                    if failed || first.is_held() {
                                        super::InitializationOutcome::Failed
                                    } else if self.state.borrow().authorizer(address).is_ok() {
                                        super::InitializationOutcome::Ready
                                    } else {
                                        super::InitializationOutcome::Failed
                                    }
                                }
                                Err(_) => super::InitializationOutcome::Failed,
                            };
                            self.state.borrow_mut().claim = DeliveryClaim::Completing;
                            let recovery = if first.is_held() {
                                RecoveryState::PreservingFailure
                            } else {
                                RecoveryState::current(&first_failure)
                            };
                            // Its receipt is settled contained so the lease is returned.
                            first.contain(|| {
                                receipt.finish(outcome, recovery);
                            });
                            // Its window is asked once installed: a failed one is retired.
                            if outcome == super::InitializationOutcome::Ready {
                                deliver_owed_frames(owed, &mut first);
                            }
                            first
                        }
                    }
                }
                OwnerWork::Runtime(work) => {
                    // ADR-0258 §1: a panic in the operation is reported and
                    // contained, and the FIFO tail runs, unless it closes the
                    // last UI runtime (§2), which ends the turn as terminal.
                    let terminal = self.state.borrow().closes_last_runtime(&work);
                    let frame = match &work {
                        RuntimeWork::Frame(_, frame) => Some(*frame),
                        _ => None,
                    };
                    self.state.borrow_mut().claim = DeliveryClaim::Executing;
                    let Ok(mut lease) = RuntimeLease::checkout(self, &work) else {
                        continue;
                    };
                    let address = work.report_address(
                        lease
                            .runtime
                            .as_deref()
                            .expect("BUG: active lease owns runtime"),
                    );
                    // Queued runtime work runs contained so the lease is returned.
                    let mut failure = FirstPanic::new();
                    failure.contain(|| {
                        work.run(
                            self,
                            lease
                                .runtime
                                .as_deref_mut()
                                .expect("BUG: active lease owns its runtime"),
                            effects,
                        );
                    });
                    let runtime = lease
                        .runtime
                        .as_deref()
                        .expect("BUG: active lease retains its runtime until return");
                    let id = runtime.id();
                    if let Some(payload) = failure.held() {
                        runtime.report_contained_panic(address, payload, failure.held_location());
                    }
                    // A host that shut down during the operation ended the loop:
                    // its failure is terminal too.
                    let contained = failure.is_held() && !terminal && !self.state.borrow().closed;
                    let healthy = !failure.is_held() && !first_failure.is_held();
                    let frontiers = if healthy {
                        failure
                            .contain(|| runtime.take_text_sizing_frontiers())
                            .unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    // An unhealthy item observes nothing, and what it did not
                    // observe it must not forget: the delivered records stay
                    // until a healthy item replaces them or the presentation
                    // retires.
                    let demands =
                        if healthy && !failure.is_held() && effects.tracks_frame_rate_demand() {
                            failure.contain(|| runtime.frame_rate_demands())
                        } else {
                            None
                        };
                    // A contained failure leaves the owed frames to ask for as they
                    // are: a covered window still gets its frame. A terminal one
                    // asks nothing more.
                    let owed = if terminal || self.state.borrow().closed {
                        Vec::new()
                    } else {
                        failure
                            .contain(|| runtime.owed_frame_requests())
                            .unwrap_or_default()
                    };
                    lease.return_to_owner(&mut failure, RecoveryState::current(&first_failure));
                    self.state.borrow_mut().claim = DeliveryClaim::Completing;
                    if let Some(demands) = demands {
                        self.deliver_frame_rate_demands(effects, id, &demands, &mut failure);
                    }
                    deliver_owed_frames(owed, &mut failure);
                    // An answer given before this loop ends runs the frame again at once.
                    let answering =
                        (!frontiers.is_empty()).then(|| AnsweringDelivery::new(address, frame));
                    for work in frontiers {
                        let answering = answering.as_ref().expect("BUG: made for these frontiers");
                        let frontier = answering.frontier(self, work);
                        if failure.is_held()
                            || self.state.borrow().authorizer(frontier.address()).is_err()
                        {
                            // A dropped sizing frontier runs contained so the first failure is kept.
                            failure.contain(|| drop(frontier));
                            continue;
                        }
                        // A text-sizing delivery runs contained so the claim is released.
                        let recovery = RecoveryState::current(&first_failure);
                        failure.contain(|| {
                            if let Some(frontier) = effects.text_sizing(frontier, recovery) {
                                let _ = frontier.settle(
                                    crate::ui_runtime::TextSizingSettlement::Unavailable,
                                    effects,
                                );
                            }
                        });
                    }
                    // The operation's own panic, reported above, is the first
                    // failure: contained, its payload is discarded (ADR-0281 §2).
                    if contained {
                        drop(std::mem::take(&mut failure));
                    }
                    failure
                }
            };
            first_failure.absorb(failure);
            self.state.borrow_mut().claim = DeliveryClaim::Completing;
            self.drain_retired(&mut first_failure);
            // after_turn host code runs contained so the turn still ends.
            let recovery = RecoveryState::current(&first_failure);
            first_failure.contain(|| {
                effects.after_turn(recovery);
            });
            self.refresh_resident_deadlines(&mut first_failure);
            self.drain_retired(&mut first_failure);
            if first_failure.is_held() && !completing_stop {
                self.state.borrow_mut().callback_remaining = 0;
                break;
            }
        }
        drop(claim_guard);
        // What is left is terminal or a host hook's: it leaves the turn.
        first_failure.resume();
    }

    pub(super) fn post_continuation(
        &self,
        effects: &dyn OwnerEffects,
        first_failure: &mut FirstPanic,
    ) {
        let sequence = {
            let mut state = self.state.borrow_mut();
            if state.queue.is_empty() || state.continuation.is_some() {
                return;
            }
            // Exhaustion permanently refuses another sequence rather than issuing
            // an old acknowledgement identity. Existing work stays in the FIFO.
            let Some(sequence) = state.next_continuation.checked_add(1) else {
                return;
            };
            state.next_continuation = sequence;
            state.continuation = Some(sequence);
            sequence
        };
        // A host's continuation request runs contained; a failed post is
        // refused, and its panic joins `first_failure` after that.
        let mut post_failure = FirstPanic::new();
        let posted = post_failure.contain(|| effects.request_continuation());
        if posted != Some(true) {
            let mut state = self.state.borrow_mut();
            if state.continuation == Some(sequence) {
                state.continuation = None;
            }
        }
        first_failure.absorb(post_failure);
    }
}

/// Ask each window for the frame its presentation owes its surface, or withdraw
/// the instant asked before (ADR-0389), with no runtime checked out: a delivery
/// runs the host's window code. Each runs contained, so one host's panic costs
/// no other window its request and leaves its own to be offered again.
fn deliver_owed_frames(
    requests: Vec<crate::ui_runtime::OwedFrameRequest>,
    failure: &mut FirstPanic,
) {
    for request in requests {
        failure.contain(|| request.deliver());
    }
}
