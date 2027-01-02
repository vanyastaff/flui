//! The owner of a controller's registration on a frame registry.

use crate::animation::{Retirement, Terminal};
use crate::{
    AnimationController, AnimationRegistration, AnimationRegistrationError, AnimationRegistry,
};
use flui_foundation::panic::RecoveryScope;

enum Seat {
    Bound {
        animation_registry: AnimationRegistry,
        registration: AnimationRegistration,
    },
    Unbound,
    Retired,
}

/// An animation controller together with the registry seat that drives it.
///
/// Clones obtained through `controller()` observe the same controller, while
/// this value owns its lifetime. Dropping it unregisters before cancellation.
#[must_use = "dropping a DrivenController cancels its animation"]
pub struct DrivenController {
    controller: AnimationController,
    seat: Seat,
}

/// Logical closure is committed before this custody invokes or retires code.
pub(crate) struct DrivenRetirement {
    controller: Terminal<AnimationController>,
    publication: Option<crate::controller::ValuePublication>,
    registry: Terminal<Option<AnimationRegistry>>,
}

impl DrivenRetirement {
    pub(crate) fn publish(self, recovery: &mut RecoveryScope<'_>) {
        if let Some(registry) = self.registry.into_inner() {
            self.controller
                .retire_registry_with_delivery(Terminal::new(registry), recovery);
        }
        if let Some(publication) = self.publication {
            publication.publish(recovery);
        }
        recovery.retire(self.controller);
    }
}

impl DrivenController {
    pub(crate) fn new(
        controller: AnimationController,
        animation_registry: Option<&AnimationRegistry>,
    ) -> Self {
        let mut driven = Self {
            controller,
            seat: Seat::Unbound,
        };
        if let Err(error) = driven.rebind(animation_registry) {
            tracing::error!(%error, "animation controller has no clock");
        }
        driven
    }

    /// The controller observed and driven by this owner.
    #[must_use]
    pub const fn controller(&self) -> &AnimationController {
        &self.controller
    }

    /// Whether this owner currently holds a registry seat.
    #[must_use]
    pub fn is_bound(&self) -> bool {
        matches!(&self.seat, Seat::Bound { registration, .. } if registration.is_registered())
    }

    /// Move to another registry, preserving the last sampled run elapsed time.
    /// Rebinding to the same registry is a no-op; a retired owner stays retired.
    ///
    /// # Errors
    /// Returns permanent registration exhaustion after releasing the old seat. Returns
    /// [`AnimationRegistrationError::Closed`] when `animation_registry`'s presentation has closed.
    pub fn rebind(
        &mut self,
        animation_registry: Option<&AnimationRegistry>,
    ) -> Result<(), AnimationRegistrationError> {
        let mut recovery = Retirement::new();
        let (publication, result) = self.prepare_rebind(animation_registry);
        publication.publish(&mut recovery.scope());
        recovery.finish();
        result
    }

    pub(crate) fn prepare_rebind(
        &mut self,
        animation_registry: Option<&AnimationRegistry>,
    ) -> (DrivenRetirement, Result<(), AnimationRegistrationError>) {
        if self.controller.is_disposed() {
            return (self.prepare_dispose(), Ok(()));
        }
        if matches!(self.seat, Seat::Retired) {
            return (
                DrivenRetirement {
                    controller: Terminal::new(self.controller.clone()),
                    publication: None,
                    registry: Terminal::new(None),
                },
                Ok(()),
            );
        }
        if let (
            Seat::Bound {
                animation_registry: old,
                ..
            },
            Some(new),
        ) = (&self.seat, animation_registry)
            && old.is_same(new)
        {
            return (
                DrivenRetirement {
                    controller: Terminal::new(self.controller.clone()),
                    publication: None,
                    registry: Terminal::new(None),
                },
                Ok(()),
            );
        }
        let admission = animation_registry.map(|animation_registry| {
            animation_registry
                .try_register_resuming(&self.controller, self.controller.last_elapsed())
                .map(|registration| Seat::Bound {
                    animation_registry: animation_registry.clone(),
                    registration,
                })
        });
        let (next, result) = match admission {
            Some(Ok(seat)) => (seat, Ok(())),
            Some(Err(error)) => (Seat::Unbound, Err(error)),
            None => (Seat::Unbound, Ok(())),
        };
        let outgoing = std::mem::replace(&mut self.seat, next);
        let outgoing_registry = match outgoing {
            Seat::Bound {
                animation_registry,
                registration,
            } => {
                animation_registry.unregister(&registration);
                Some(animation_registry)
            }
            Seat::Unbound | Seat::Retired => None,
        };
        (
            DrivenRetirement {
                controller: Terminal::new(self.controller.clone()),
                publication: Some(self.controller.prepare_clock_bound(self.is_bound())),
                registry: Terminal::new(outgoing_registry),
            },
            result,
        )
    }

    /// Release the registry seat, then dispose the controller. Idempotent.
    /// Callouts run only after this owner has committed its retired state.
    pub fn dispose(&mut self) {
        if matches!(self.seat, Seat::Retired) {
            return;
        }
        let mut recovery = Retirement::new();
        self.dispose_with_recovery(&mut recovery.scope());
        crate::refusal::finish_reporting(
            recovery,
            "controller disposal",
            self.controller.debug_label(),
        );
    }

    pub(crate) fn dispose_with_recovery(&mut self, recovery: &mut RecoveryScope<'_>) {
        self.prepare_dispose().publish(recovery);
    }

    pub(crate) fn prepare_dispose(&mut self) -> DrivenRetirement {
        let outgoing = std::mem::replace(&mut self.seat, Seat::Retired);
        let outgoing_registry = match outgoing {
            Seat::Bound {
                animation_registry,
                registration,
            } => {
                // The owning controller remains strong here. Removing its
                // registry clone and weak route cannot retire user captures.
                animation_registry.unregister(&registration);
                Some(animation_registry)
            }
            Seat::Unbound | Seat::Retired => None,
        };
        DrivenRetirement {
            controller: Terminal::new(self.controller.clone()),
            publication: self.controller.prepare_dispose(),
            registry: Terminal::new(outgoing_registry),
        }
    }
}

impl AsRef<AnimationController> for DrivenController {
    fn as_ref(&self) -> &AnimationController {
        self.controller()
    }
}

impl Drop for DrivenController {
    fn drop(&mut self) {
        self.dispose();
    }
}

impl std::fmt::Debug for DrivenController {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DrivenController")
            .field("controller", &self.controller)
            .field("bound", &self.is_bound())
            .field("retired", &matches!(self.seat, Seat::Retired))
            .finish()
    }
}
