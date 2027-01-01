use std::rc::Rc;

use flui_foundation::PresentationAddress;

use super::{
    Delivery, DeliveryClaim, InstallPayload, OwnerEffects, OwnerHost, OwnerWork, PreparedInstall,
    PublicationError, RecoveryState,
};

/// Initial observations for a newly published presentation. The owner applies
/// these under one runtime lease before reporting installation completion.
#[derive(Debug)]
pub struct InstallInitialization {
    /// The membership just committed by the native half.
    pub address: PresentationAddress,
    /// Native observations sampled after callback registration.
    pub observations: Vec<super::WindowObservation>,
    /// Initial runtime lifecycle, when installing a new runtime.
    /// `None` synchronizes presentations with the runtime's existing lifecycle.
    pub lifecycle: Option<flui_scheduler::AppLifecycleState>,
}

/// Result of executing a published presentation's initialization.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(clippy::exhaustive_enums, reason = "initialization completes or fails")]
pub enum InitializationOutcome {
    /// Every initial observation completed.
    Ready,
    /// Initialization failed, or the membership was withdrawn before checkout.
    Failed,
}

/// The native half of a window that waits in the owner's queue for its installation
/// (ADR-0635 §1).
///
/// The queue owns it beside the [`PreparedInstall`], and each step consumes it, so a window is
/// installed or cancelled once. The value may also be dropped with no step run, by an unwind or by
/// an owner dropped with work in its queue: it answers whoever waits for the installation then too.
///
/// It reaches its host weakly. The host owns the owner and the owner this queue, so a strong
/// reference would keep a closed host alive.
pub trait NativeInstall {
    /// Publish both halves. No runtime is checked out and the owner's registry is not borrowed.
    /// `None` if the installation is refused, and the half answers that itself.
    fn commit(
        self: Box<Self>,
        prepared: PreparedInstall,
        recovery: RecoveryState,
    ) -> Option<CommittedInstall>;
    /// The host closed before this installation's turn. Runs contained, so that the next one is
    /// cancelled whatever this one does. The host may be in its destructor: nothing of it is
    /// reached.
    fn cancel(self: Box<Self>, prepared: PreparedInstall, recovery: RecoveryState);
}

/// A window whose halves are published, and what the owner owes it next.
pub struct CommittedInstall {
    /// What the owner applies to the presentation first.
    pub initial: InstallInitialization,
    /// Settled once the initialization has ended.
    pub receipt: Box<dyn InstallReceipt>,
}

/// What is still owed to an installation that is published and not yet initialized.
///
/// Dropped instead of finished, it answers that the initialization failed.
pub trait InstallReceipt {
    /// The initialization ended so, and its runtime is back in the owner.
    fn finish(self: Box<Self>, outcome: InitializationOutcome, recovery: RecoveryState);
}

/// Both halves of an installation that waits for its turn.
pub(super) struct QueuedInstall {
    /// Dropped first: whoever waits is answered before the proposal is destroyed.
    native: Box<dyn NativeInstall>,
    prepared: PreparedInstall,
}

impl QueuedInstall {
    pub(super) fn commit(self, recovery: RecoveryState) -> Option<CommittedInstall> {
        self.native.commit(self.prepared, recovery)
    }

    pub(super) fn cancel(self, recovery: RecoveryState) {
        self.native.cancel(self.prepared, recovery);
    }
}

/// An installation that did not join the queue, both halves returned.
pub struct RefusedQueuedInstall {
    /// Why it was not admitted.
    pub error: PublicationError,
    /// The logical half, unpublished.
    pub prepared: PreparedInstall,
    /// The native half, with no step run.
    pub native: Box<dyn NativeInstall>,
}

impl std::fmt::Debug for CommittedInstall {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommittedInstall")
            .field("initial", &self.initial)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for RefusedQueuedInstall {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RefusedQueuedInstall")
            .field("error", &self.error)
            .field("prepared", &self.prepared)
            .finish_non_exhaustive()
    }
}

impl OwnerHost {
    /// Admit the publication of both halves of a window to the common owner FIFO.
    /// [`NativeInstall::commit`] runs in its turn, with no runtime checked out.
    ///
    /// # Errors
    /// Returns both halves on a foreign owner, a closed authorizer or host, or an active
    /// publication.
    pub fn queue_install(
        &self,
        prepared: PreparedInstall,
        native: Box<dyn NativeInstall>,
        effects: &dyn OwnerEffects,
    ) -> Result<Delivery, RefusedQueuedInstall> {
        let refuse = |error, prepared, native| {
            Err(RefusedQueuedInstall {
                error,
                prepared,
                native,
            })
        };
        if !prepared.owner.ptr_eq(&Rc::downgrade(&self.core)) {
            return refuse(PublicationError::ForeignOwner, prepared, native);
        }
        let Ok(callback) = self.core.begin_callback(effects) else {
            return refuse(PublicationError::Busy, prepared, native);
        };
        let starts = {
            let mut state = self.core.state.borrow_mut();
            let refusal = if state.closed {
                Some(PublicationError::Closed)
            } else {
                prepared
                    .authorizer()
                    .and_then(|address| state.authorizer(address).err())
            };
            if let Some(error) = refusal {
                drop(state);
                return refuse(error, prepared, native);
            }
            state
                .queue
                .push_back(OwnerWork::Install(QueuedInstall { native, prepared }));
            if state.claim == DeliveryClaim::Idle && state.callback_remaining != 0 {
                state.claim = DeliveryClaim::Completing;
                true
            } else {
                false
            }
        };
        if starts {
            self.core.drive(effects);
        }
        drop(callback);
        Ok(if starts {
            Delivery::Driven
        } else {
            Delivery::Queued
        })
    }
}

impl PreparedInstall {
    /// The presentation whose membership admits this one: none for a runtime of its own.
    fn authorizer(&self) -> Option<PresentationAddress> {
        match self.payload.as_ref()? {
            InstallPayload::Runtime(_) => None,
            InstallPayload::Presentation { authorizer, .. } => Some(*authorizer),
        }
    }
}
