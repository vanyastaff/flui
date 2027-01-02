//! Terminal clock withdrawal precedes cancellation and opaque retirement.

use std::rc::Rc;

use super::{AnimationRegistration, AnimationRegistry, RegisteredChild, RegisteredController};
use crate::animation::{Retirement, Terminal};
use crate::controller::ValuePublication;
use flui_foundation::panic::RecoveryScope;

struct OutgoingRegistry {
    controllers: Vec<(usize, RegisteredController)>,
    children: Vec<RegisteredChild>,
    requester: Option<Rc<dyn Fn()>>,
}

/// Cancellation delivery after a registry and its descendants are closed.
///
/// Preparation withdraws every seat and closes every kernel before any
/// callback. No registry borrow survives. Finish after the presentation's other
/// capabilities are withdrawn. Drop also completes accepted cancellation;
/// during unwind the incoming failure stays first and captures are dropped (ADR-0281).
#[must_use = "finish cancellation after withdrawing presentation authority"]
pub struct AnimationRegistryRetirement {
    recovery: Option<Retirement>,
    publications: Vec<Terminal<ValuePublication>>,
    outgoing: Vec<Terminal<OutgoingRegistry>>,
}

impl std::fmt::Debug for AnimationRegistryRetirement {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AnimationRegistryRetirement")
            .finish_non_exhaustive()
    }
}

impl AnimationRegistry {
    /// See
    /// [`AnimationRegistryDriver::prepare_close`](super::AnimationRegistryDriver::prepare_close).
    pub(crate) fn prepare_close(&self) -> AnimationRegistryRetirement {
        let mut retirement = AnimationRegistryRetirement {
            recovery: None,
            publications: Vec::new(),
            outgoing: Vec::new(),
        };
        let mut recovery = Retirement::new();
        recovery.run(|| self.withdraw(&mut retirement));
        retirement.recovery = Some(recovery);
        retirement
    }

    fn withdraw(&self, retirement: &mut AnimationRegistryRetirement) {
        self.invalidate_walks();
        let (outgoing, parent) = {
            let mut inner = self.inner.borrow_mut();
            if inner.closed {
                return;
            }
            inner.closed = true;
            inner.active_slots.clear();
            let mut controllers: Vec<(usize, RegisteredController)> =
                std::mem::take(&mut inner.controllers).into_iter().collect();
            controllers.sort_unstable_by_key(|(_, r)| r.slot);
            (
                Terminal::new(OutgoingRegistry {
                    controllers,
                    children: std::mem::take(&mut inner.children),
                    requester: inner.request_frame.take(),
                }),
                inner.parent.take(),
            )
        };
        // `self` and outgoing child custody keep the removed registries strong;
        // detaching these framework links cannot destroy a last user capture.
        if let Some(parent) = parent
            && let Some(owner) = parent.owner.upgrade()
        {
            AnimationRegistry { inner: owner }.detach_child(&parent);
        }
        for (key, registered) in &outgoing.controllers {
            registered
                .controller
                .remove_frame_route(&AnimationRegistration {
                    owner: Rc::downgrade(&self.inner),
                    slot: registered.slot,
                    key: *key,
                });
            if let Some(publication) = registered.controller.prepare_dispose() {
                retirement.publications.push(Terminal::new(publication));
            }
        }
        for child in &outgoing.children {
            child.child.withdraw(retirement);
        }
        retirement.outgoing.push(outgoing);
    }
}

impl AnimationRegistryRetirement {
    /// Deliver accepted cancellations and retire outgoing ownership.
    ///
    /// # Panics
    /// Resumes the first preparation, callback or capture retirement failure
    /// after delivering the healthy tail.
    pub fn finish(mut self) {
        let mut recovery = self
            .recovery
            .take()
            .expect("BUG: registry retirement owns recovery");
        self.deliver(&mut recovery.scope());
        recovery.finish();
    }

    /// Publish under the enclosing framework owner's first-failure custody.
    #[expect(
        clippy::missing_panics_doc,
        reason = "failures go into `recovery`; the only `expect` is the invariant that `recovery` is held until `self` is consumed"
    )]
    pub fn publish_with(mut self, recovery: &mut RecoveryScope<'_>) {
        let prepared = self
            .recovery
            .take()
            .expect("BUG: registry retirement owns recovery");
        recovery.run(|| prepared.finish());
        self.deliver(recovery);
    }

    fn deliver(&mut self, recovery: &mut RecoveryScope<'_>) {
        for publication in self.publications.drain(..) {
            recovery.run_with(|scope| publication.into_inner().publish(scope));
        }
        for outgoing in self.outgoing.drain(..) {
            // Separate opaque owners: one destructor failure cannot drop the
            // remaining aggregate before first-failure custody takes control.
            let OutgoingRegistry {
                controllers,
                children,
                requester,
            } = outgoing.into_inner();
            for (_, controller) in controllers {
                recovery.retire(Terminal::new(controller));
            }
            for child in children {
                recovery.retire(Terminal::new(child));
            }
            recovery.retire(Terminal::new(requester));
        }
    }
}

impl Drop for AnimationRegistryRetirement {
    fn drop(&mut self) {
        let Some(mut recovery) = self.recovery.take() else {
            return;
        };
        if std::thread::panicking() {
            // An unwinding failure owns priority over a preparation failure.
            let outgoing = std::mem::replace(&mut recovery, Retirement::new());
            drop(outgoing);
        }
        self.deliver(&mut recovery.scope());
        recovery.finish();
    }
}
