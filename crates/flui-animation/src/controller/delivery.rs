//! Committed controller delivery debt and its reentrant FIFO drain.

use super::{
    AnimationController, AnimationControllerInner, AnimationStatus, ControllerDelivery,
    RetiredSources, RetirementAction, RunDelivery, Terminal, ValueChange,
};
use flui_foundation::panic::{FailureClass, RecoveryScope};

struct DeliveringGuard<'a>(&'a std::cell::RefCell<super::AnimationControllerInner>);

impl Drop for DeliveringGuard<'_> {
    fn drop(&mut self) {
        self.0.borrow_mut().delivering = false;
    }
}

impl AnimationController {
    /// Logical teardown has already committed. Physical custody waits for the
    /// active value, status, continuation or waiter round to finish catching its
    /// first failure. An idle controller owns and drains this cleanup itself.
    pub(crate) fn retire_with_delivery(
        &self,
        action: impl FnOnce(&mut RecoveryScope<'_>) + 'static,
        recovery: &mut RecoveryScope<'_>,
    ) {
        let action = Terminal::new(Box::new(action) as RetirementAction);
        self.enqueue_and_drain(ControllerDelivery::RetireOwned(action), recovery);
    }

    /// A registry has a known custody type, so waiting for the same delivery
    /// round does not require allocating an erased cleanup closure.
    pub(crate) fn retire_registry_with_delivery(
        &self,
        registry: Terminal<crate::AnimationRegistry>,
        recovery: &mut RecoveryScope<'_>,
    ) {
        self.enqueue_and_drain(ControllerDelivery::RetireRegistry(registry), recovery);
    }

    fn enqueue_and_drain(&self, delivery: ControllerDelivery, recovery: &mut RecoveryScope<'_>) {
        let mut inner = self.inner.borrow_mut();
        if !inner.delivering && inner.pending_delivery.is_empty() {
            inner.delivering = true;
            drop(inner);
            let _delivering = DeliveringGuard(&self.inner);
            match delivery {
                ControllerDelivery::RetireRegistry(registry) => {
                    recovery.retire_classified(FailureClass::Delivery, registry);
                }
                ControllerDelivery::RetireOwned(action) => {
                    if recovery.has_failure() {
                        recovery.retire(action);
                    } else {
                        recovery.run_classified(FailureClass::Unknown, |recovery| {
                            action.into_inner()(recovery);
                        });
                    }
                }
                other => {
                    self.inner.borrow_mut().pending_delivery.push_back(other);
                }
            }
            let needs_drain = {
                let inner = self.inner.borrow();
                !inner.pending_delivery.is_empty() || (inner.ownership_unheard && !inner.disposed)
            };
            if needs_drain {
                self.drain_delivery_unguarded(recovery);
            }
            return;
        }
        inner.pending_delivery.push_back(delivery);
        let drain = !inner.delivering;
        inner.delivering = true;
        drop(inner);
        if drain {
            self.drain_delivery(recovery);
        }
    }

    /// Commit delivery debt without invoking or retiring user code. Grouped
    /// admissions publish only after every participating owner is installed.
    pub(super) fn enqueue_delivery(
        status: AnimationStatus,
        value_change: ValueChange,
        delivery: Option<RunDelivery>,
        retired: RetiredSources,
        mut inner: std::cell::RefMut<'_, AnimationControllerInner>,
    ) -> bool {
        #[cfg(feature = "diagnostics")]
        if let Some(transition) =
            super::diagnostics::Transition::capture(&mut inner, delivery.as_ref())
        {
            inner
                .pending_delivery
                .push_back(ControllerDelivery::Diagnostic(transition));
        }
        inner.enqueue_status_change(status);
        if let Some(delivery) = delivery {
            inner
                .pending_delivery
                .push_back(ControllerDelivery::Run(Terminal::new(delivery)));
        }
        if !retired.is_empty() {
            inner
                .pending_delivery
                .push_back(ControllerDelivery::Retire(retired));
        }
        if inner.settle_pending {
            inner.settle_pending = false;
            let generation = inner.run_generation;
            inner
                .pending_delivery
                .push_back(ControllerDelivery::SettleRun(generation));
        }
        // A reader of `is_animating()` hears every change of it through the
        // value channel by the end of the round; a disposed controller ends
        // the answer silently (ADR-0425 §2, ADR-0177).
        if value_change == ValueChange::Notify {
            inner.heard_animating = inner.run.is_some();
            inner.ownership_unheard = false;
        } else if !inner.disposed && inner.run.is_some() != inner.heard_animating {
            inner.ownership_unheard = true;
        }
        let drain = !inner.delivering;
        inner.delivering = true;
        drop(inner);
        drain
    }

    pub(super) fn publish_delivery(
        &self,
        value_change: ValueChange,
        drain: bool,
        retirement: &mut RecoveryScope<'_>,
    ) {
        let _delivering = drain.then(|| DeliveringGuard(&self.inner));
        retirement.run_classified(FailureClass::Delivery, |retirement| {
            if value_change == ValueChange::Notify {
                self.notify_value_listeners_recorded(retirement);
            }
            if drain {
                let needs_drain = {
                    let inner = self.inner.borrow();
                    !inner.pending_delivery.is_empty()
                        || (inner.ownership_unheard && !inner.disposed)
                };
                if needs_drain {
                    self.drain_delivery_unguarded(retirement);
                }
            }
        });
    }

    /// One round of the value channel after `heard_animating` and
    /// `ownership_unheard` have already been committed under the caller's
    /// state borrow (ADR-0425 §2).
    fn notify_value_listeners_recorded(&self, retirement: &mut RecoveryScope<'_>) {
        #[cfg(feature = "diagnostics")]
        {
            let mut profile = None;
            self.inner
                .notifier()
                .notify_listeners_with_recovery_before(retirement, || {
                    // The round already owns its membership and capture custody.
                    // Span creation/entry may add, remove or dispose listeners.
                    profile = Some(crate::observability::ProfileSpan::listeners());
                });
            if let Some(profile) = profile {
                profile.close();
            }
        }
        #[cfg(not(feature = "diagnostics"))]
        {
            self.inner
                .notifier()
                .notify_listeners_with_recovery(retirement);
        }
    }

    /// The outermost caller drains accepted work; reentry only appends to it.
    fn drain_delivery(&self, retirement: &mut RecoveryScope<'_>) {
        let _delivering = DeliveringGuard(&self.inner);
        self.drain_delivery_unguarded(retirement);
    }

    fn drain_delivery_unguarded(&self, retirement: &mut RecoveryScope<'_>) {
        let mut settled = false;
        loop {
            let delivery = {
                let mut inner = self.inner.borrow_mut();
                let yields = settled
                    && matches!(
                        inner.pending_delivery.front(),
                        Some(ControllerDelivery::SettleRun(generation))
                            if inner.accepts_settlement(*generation, &super::SettleReason::Clock)
                    );
                let next = if yields {
                    None
                } else {
                    inner.pending_delivery.pop_front()
                };
                if let Some(delivery) = next {
                    delivery
                } else {
                    // Every exit, the settle yield included, leaves value
                    // listeners holding the live `is_animating()`: an owed
                    // notification runs while the latch is still held, so a
                    // command it starts appends to this drain (ADR-0425 §2).
                    if inner.ownership_unheard && !inner.disposed {
                        inner.heard_animating = inner.run.is_some();
                        inner.ownership_unheard = false;
                        drop(inner);
                        retirement.run_classified(FailureClass::Delivery, |retirement| {
                            self.notify_value_listeners_recorded(retirement);
                        });
                        continue;
                    }
                    return;
                }
            };
            match delivery {
                #[cfg(feature = "diagnostics")]
                ControllerDelivery::Diagnostic(transition) => transition.emit(),
                ControllerDelivery::RequestFrame => {
                    let probe = self.walk_probe();
                    if probe.has_run {
                        let routes = self.inner.borrow().frame_routes.clone();
                        for route in routes {
                            if route.activate_and_requires_sample(&probe) {
                                route.request_frame(retirement);
                            }
                        }
                    }
                }
                ControllerDelivery::SettleRun(generation) => {
                    retirement.run_with(|retirement| {
                        settled |=
                            self.settle_run(generation, super::SettleReason::Clock, retirement);
                    });
                }
                ControllerDelivery::Status(status, listeners) => {
                    // A dispose between the commit and the turn silences the
                    // turn: the channel holds no listeners and delivers no
                    // more, so the per-turn check is what keeps a queued
                    // status from reaching the unusable channel.
                    let (disposed, channel) = {
                        let inner = self.inner.borrow();
                        (inner.disposed, inner.status_channel.clone())
                    };
                    let profile = if disposed || listeners.is_empty() {
                        None
                    } else {
                        Some(crate::observability::ProfileSpan::listeners())
                    };
                    // The channel is cloned out of the state borrow, so a
                    // listener that reenters a set or a mutation can borrow it
                    // again: membership resolves by ticket inside the call,
                    // and the round's retirement keeps the first failure.
                    if !disposed {
                        retirement.run_classified(FailureClass::Delivery, |recovery| {
                            channel.notify_selected_with_recovery(&status, &listeners, recovery);
                        });
                    }
                    if let Some(profile) = profile {
                        profile.close();
                    }
                }
                ControllerDelivery::Run(delivery) => {
                    let profile = crate::observability::ProfileSpan::listeners();
                    retirement.run_classified(FailureClass::Delivery, |_| {
                        delivery.into_inner().deliver();
                    });
                    profile.close();
                }
                ControllerDelivery::Retire(retired) => {
                    retirement.retire_classified(FailureClass::Delivery, retired);
                }
                ControllerDelivery::RetireRegistry(registry) => {
                    retirement.retire_classified(FailureClass::Delivery, registry);
                }
                ControllerDelivery::RetireOwned(action) => {
                    if retirement.has_failure() {
                        retirement.retire(action);
                    } else {
                        retirement.run_classified(FailureClass::Unknown, |recovery| {
                            action.into_inner()(recovery);
                        });
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn delivering_guard_resets_delivering_flag_on_unwind() {
        let controller = AnimationController::builder(Duration::from_millis(100)).build();
        controller.inner.borrow_mut().delivering = true;
        let unwound = flui_foundation::panic::catch(|| {
            let _guard = DeliveringGuard(&controller.inner);
            assert!(controller.inner.borrow().delivering);
            panic!("unwind inside delivery scope");
        });
        let payload = unwound.expect_err("closure panicked");
        drop(payload);
        assert!(
            !controller.inner.borrow().delivering,
            "DeliveringGuard must clear delivering on unwind"
        );
    }
}
