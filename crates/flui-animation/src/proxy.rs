//! `ProxyAnimation` - wraps another animation, allowing hot-swapping.

use crate::animation::{Animation, ParentSubscription, Retirement, Terminal, link_parent};
use crate::channels::{Channels, Withdrawn};
use crate::status::AnimationStatus;
use flui_foundation::panic::RecoveryScope;
use flui_foundation::{Listenable, ListenerCallback, ListenerId};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fmt;
use std::rc::Rc;

/// An animation that can be hot-swapped for another animation.
///
/// `ProxyAnimation` forwards all calls to its parent animation, but allows
/// the parent to be changed dynamically. This is useful when you need to
/// change the animation being used without recreating the entire widget tree.
///
/// # Examples
///
/// ```
/// use flui_animation::{ProxyAnimation, AnimationController, Animation};
/// use std::rc::Rc;
/// use std::time::Duration;
///
/// let controller1 = Rc::new(AnimationController::builder(Duration::from_millis(300)).build());
///
/// let proxy = ProxyAnimation::new(controller1.clone() as Rc<dyn Animation<f64>>);
///
/// // Later, swap to a different animation
/// let controller2 = Rc::new(AnimationController::builder(Duration::from_millis(500)).build());
/// proxy.set_parent(controller2 as Rc<dyn Animation<f64>>);
/// ```
#[derive(Clone)]
pub struct ProxyAnimation<T>
where
    T: Clone + 'static,
{
    inner: Rc<ProxyOwner<T>>,
}

struct ProxyOwner<T: Clone + 'static> {
    parent: RefCell<Terminal<Rc<dyn Animation<T>>>>,
    channels: Channels,
    parent_sub: RefCell<Terminal<Rc<ParentSubscription>>>,
    status_sub: RefCell<Terminal<flui_foundation::Subscription>>,
    delivering: Cell<bool>,
    pending: RefCell<VecDeque<ProxyDelivery<T>>>,
    retired: RefCell<Vec<Terminal<Withdrawn<AnimationStatus>>>>,
}

enum ProxyDelivery<T: Clone + 'static> {
    Retire {
        parent: Terminal<Rc<dyn Animation<T>>>,
        previous: Terminal<Rc<dyn Animation<T>>>,
        value_sub: Terminal<Rc<ParentSubscription>>,
        status_sub: Terminal<flui_foundation::Subscription>,
    },
    Value,
    Status(AnimationStatus, Vec<ListenerId>),
}

impl<T: Clone + 'static> Drop for ProxyOwner<T> {
    fn drop(&mut self) {
        let mut retirement = Retirement::new();
        self.channels.inherit_failure(&mut retirement.scope());
        let parent = self.parent.get_mut().withdraw();
        let channels = self.channels.withdraw();
        let value_sub = self.parent_sub.get_mut().withdraw();
        let status_sub = self.status_sub.get_mut().withdraw();
        let pending = self.pending.get_mut().drain(..).collect::<Vec<_>>();
        let retired = std::mem::take(self.retired.get_mut());
        let disposed = channels.dispose();
        value_sub.detach(&mut retirement.scope());
        status_sub
            .into_inner()
            .detach_with_recovery(&mut retirement.scope());
        retirement.retire(value_sub);
        retirement.retire(parent);
        for delivery in pending {
            retirement.retire(delivery);
        }
        for callback in retired {
            retirement.retire(callback);
        }
        disposed.retire_statuses_first(&mut retirement.scope());
        retirement.retire(channels);
        retirement.finish();
    }
}

impl<T> ProxyAnimation<T>
where
    T: Clone + 'static,
{
    /// Create a new proxy animation.
    ///
    /// # Arguments
    ///
    /// * `parent` - The initial parent animation
    #[must_use]
    pub fn new(parent: Rc<dyn Animation<T>>) -> Self {
        let parent = Terminal::new(parent);
        let channels = Channels::new();
        let parent_sub = link_parent(&parent, channels.values());
        let status_sub =
            crate::animation::link_parent_status(&parent, channels.statuses(), |status| status);
        Self {
            inner: Rc::new(ProxyOwner {
                parent: RefCell::new(parent),
                channels,
                parent_sub: RefCell::new(Terminal::new(parent_sub)),
                status_sub: RefCell::new(Terminal::new(status_sub)),
                delivering: Cell::new(false),
                pending: RefCell::new(VecDeque::new()),
                retired: RefCell::new(Vec::new()),
            }),
        }
    }

    /// Get the current parent animation.
    #[inline]
    #[must_use]
    pub fn parent(&self) -> Rc<dyn Animation<T>> {
        Rc::clone(self.inner.parent.borrow().get())
    }

    /// Set a new parent animation.
    ///
    /// Value listeners are always notified (the value type has no equality
    /// bound, so the proxy cannot compare old vs. new). Status listeners are
    /// notified only when the status actually differs across the swap.
    pub fn set_parent(&self, new_parent: Rc<dyn Animation<T>>) {
        let mut retirement = Retirement::new();
        self.inner.channels.inherit_failure(&mut retirement.scope());
        let new_parent = Terminal::new(new_parent);
        // Subscribe to the new parent first, then swap; replacing the stored
        // subscriptions drops the old ones, which removes the value listener
        // and status forwarder from the previous parent.
        let mut new_sub = None;
        retirement.scope().run(|| {
            new_sub = Some(Terminal::new(link_parent(
                &new_parent,
                self.inner.channels.values(),
            )));
        });
        let mut new_status_sub = None;
        if new_sub.is_some() {
            retirement.scope().run(|| {
                new_status_sub = Some(Terminal::new(crate::animation::link_parent_status(
                    &new_parent,
                    self.inner.channels.statuses(),
                    |status| status,
                )));
            });
        }
        let mut new_status = None;
        if new_status_sub.is_some() {
            retirement.scope().run(|| {
                new_status = Some(new_parent.status());
            });
        }
        let (new_sub, new_status_sub, new_status) = match (new_sub, new_status_sub, new_status) {
            (Some(sub), Some(status_sub), Some(status)) => (sub, status_sub, status),
            (sub, status_sub, _) => {
                let scope = &mut retirement.scope();
                if let Some(sub) = sub {
                    sub.detach(scope);
                    scope.retire(sub);
                }
                if let Some(sub) = status_sub {
                    sub.into_inner().detach_with_recovery(scope);
                }
                scope.retire(new_parent);
                retirement.finish();
                return;
            }
        };
        // Re-read the active parent after new-parent setup so a re-entrant
        // `set_parent` inside `link_parent` or `status()` does not compare
        // against a stale pre-reentry status.
        let previous_parent = Terminal::new(self.parent());
        let mut old_status = None;
        retirement.scope().run(|| {
            old_status = Some(previous_parent.status());
        });
        // If `previous_parent.status()` re-entrantly swapped the parent,
        // `old_status` belongs to the pre-reentry parent rather than the
        // currently active one; clear it so listeners receive `new_status`.
        if !Rc::ptr_eq(&*self.inner.parent.borrow(), &previous_parent) {
            old_status = None;
        }
        let old_parent = std::mem::replace(&mut *self.inner.parent.borrow_mut(), new_parent);
        let old_parent_sub = std::mem::replace(&mut *self.inner.parent_sub.borrow_mut(), new_sub);
        let old_status_sub =
            std::mem::replace(&mut *self.inner.status_sub.borrow_mut(), new_status_sub);
        // Admission includes outgoing ownership before any parent teardown can
        // re-enter. Nested swaps append after this commit's notifications.
        let mut pending = self.inner.pending.borrow_mut();
        pending.push_back(ProxyDelivery::Retire {
            parent: old_parent,
            previous: previous_parent,
            value_sub: old_parent_sub,
            status_sub: old_status_sub,
        });
        pending.push_back(ProxyDelivery::Value);
        if old_status != Some(new_status) {
            let snapshot = self.inner.channels.statuses().listener_ids();
            pending.push_back(ProxyDelivery::Status(new_status, snapshot));
        }
        drop(pending);
        self.drain(&mut retirement.scope());
        retirement.finish();
    }

    fn drain(&self, retirement: &mut RecoveryScope<'_>) {
        struct DeliveringGuard<'a>(&'a Cell<bool>);
        impl Drop for DeliveringGuard<'_> {
            fn drop(&mut self) {
                self.0.set(false);
            }
        }
        if self.inner.delivering.replace(true) {
            return;
        }
        let _guard = DeliveringGuard(&self.inner.delivering);
        loop {
            let delivery = self.inner.pending.borrow_mut().pop_front();
            let had_delivery = delivery.is_some();
            if let Some(delivery) = delivery {
                match delivery {
                    ProxyDelivery::Retire {
                        parent,
                        previous,
                        value_sub,
                        status_sub,
                    } => {
                        value_sub.detach(retirement);
                        status_sub.into_inner().detach_with_recovery(retirement);
                        retirement.retire(value_sub);
                        retirement.retire(parent);
                        retirement.retire(previous);
                    }
                    ProxyDelivery::Value => retirement.run_with(|recovery| {
                        self.inner
                            .channels
                            .values()
                            .notify_listeners_with_recovery(recovery);
                    }),
                    ProxyDelivery::Status(status, callbacks) => {
                        retirement.run_with(|recovery| {
                            self.inner
                                .channels
                                .statuses()
                                .notify_selected_with_recovery(&status, &callbacks, recovery);
                        });
                    }
                }
            }
            // Retiring a status callback can drop a capture that detaches
            // another status subscription while `delivering` is still true,
            // pushing into `retired` again. Drain until empty before leaving.
            loop {
                let retired = std::mem::take(&mut *self.inner.retired.borrow_mut());
                if retired.is_empty() {
                    break;
                }
                for callback in retired {
                    retirement.retire(callback);
                }
            }
            if !had_delivery && self.inner.pending.borrow().is_empty() {
                break;
            }
        }
    }
}

impl<T> Animation<T> for ProxyAnimation<T>
where
    T: Clone + 'static,
{
    #[inline]
    fn value(&self) -> T {
        self.parent().value()
    }

    #[inline]
    fn status(&self) -> AnimationStatus {
        self.parent().status()
    }

    fn is_animating(&self) -> bool {
        self.parent().is_animating()
    }

    fn listen_status_with_recovery(
        &self,
        observer: crate::StatusObserver,
    ) -> flui_foundation::Subscription {
        let id = self.inner.channels.add_status(observer);
        flui_foundation::Subscription::for_source(&self.inner, id, ProxyOwner::withdraw_status)
    }
}

impl<T: Clone + 'static> ProxyOwner<T> {
    fn withdraw_status(
        &self,
        id: ListenerId,
        recovery: &mut RecoveryScope<'_>,
    ) -> Option<Withdrawn<AnimationStatus>> {
        if self.delivering.get() {
            // A delivery round is draining: its tail retires the capture.
            if let Some(callback) = self.channels.statuses().take_callback(id) {
                self.retired.borrow_mut().push(Terminal::new(callback));
            }
            None
        } else {
            self.channels.take_status(id, recovery)
        }
    }
}

impl<T> Listenable for ProxyAnimation<T>
where
    T: Clone + 'static,
{
    fn listen(&self, listener: ListenerCallback) -> flui_foundation::Subscription {
        self.inner.channels.listen(listener)
    }
    fn listen_with_recovery(
        &self,
        relay: flui_foundation::ListenerObserver,
    ) -> flui_foundation::Subscription {
        self.inner.channels.listen_with_recovery(relay)
    }
}

impl<T> fmt::Debug for ProxyAnimation<T>
where
    T: Clone + 'static,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProxyAnimation")
            .field("parent", &self.parent())
            .finish_non_exhaustive()
    }
}
