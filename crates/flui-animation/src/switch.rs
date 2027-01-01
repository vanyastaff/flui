//! `AnimationSwitch` - switches between animations when values cross.

use crate::animation::{Animation, Retirement, Terminal};
use crate::channels::{Channels, Withdrawn};
use crate::status::AnimationStatus;
use flui_foundation::panic::RecoveryScope;
use flui_foundation::{Listenable, ListenerCallback, ListenerId, Notifier};
use std::cell::RefCell;
use std::fmt;
use std::rc::{Rc, Weak};

/// The mode for determining when to switch animations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SwitchMode {
    /// Switch when the next animation's value becomes less than or equal to current.
    Minimize,
    /// Switch when the next animation's value becomes greater than or equal to current.
    Maximize,
}

/// An animation that switches between two animations when their values cross.
///
/// This animation starts by proxying one animation, but when the value of that
/// animation crosses the value of the second (either because the second is going
/// in the opposite direction, or because one overtakes the other), the animation
/// switches to proxying the second animation.
///
/// This is useful for implementing "train hopping" behavior where an animation
/// can seamlessly transition from one train to another.
///
/// # Examples
///
/// ```
/// use flui_animation::{AnimationSwitch, AnimationController, Animation};
/// use std::rc::{Rc, Weak};
/// use std::time::Duration;
///
///
/// let controller1 = Rc::new(AnimationController::builder(Duration::from_millis(300)).build());
/// let controller2 = Rc::new(AnimationController::builder(Duration::from_millis(300)).build());
///
/// // Set different values
/// controller1.set_value(0.8);
/// controller2.set_value(0.3);
///
/// let switch = AnimationSwitch::new(
///     controller1.clone() as Rc<dyn Animation<f64>>,
///     Some(controller2.clone() as Rc<dyn Animation<f64>>),
/// );
///
/// // Initially uses controller1's value
/// assert_eq!(switch.value(), 0.8);
///
/// // When controller1's value falls below controller2's value,
/// // the switch will automatically switch to controller2
/// ```
pub struct AnimationSwitch {
    owner: Rc<SwitchOwner>,
}

/// The switch's own listener channels live beside, not inside, its parent
/// state: `current` changes on a train-hop, so registrations cannot be
/// delegated to it.
struct SwitchOwner {
    inner: Terminal<Rc<RefCell<AnimationSwitchInner>>>,
    channels: Channels,
}

impl SwitchOwner {
    fn reject_status<T>(&self, callback: T) {
        let mut recovery = Retirement::new();
        self.channels.inherit_failure(&mut recovery.scope());
        recovery.retire(Terminal::new(callback));
        recovery.finish();
    }

    fn withdraw_status(
        &self,
        id: ListenerId,
        recovery: &mut RecoveryScope<'_>,
    ) -> Option<Withdrawn<AnimationStatus>> {
        self.channels.take_status(id, recovery)
    }
}

impl Drop for SwitchOwner {
    fn drop(&mut self) {
        let mut recovery = Retirement::new();
        self.channels.inherit_failure(&mut recovery.scope());
        let inner = self.inner.withdraw();
        let channels = self.channels.withdraw();
        dispose_switch(&inner, &channels, &mut recovery.scope());
        recovery.retire(inner);
        recovery.retire(channels);
        recovery.finish();
    }
}

struct AnimationSwitchInner {
    /// The currently active animation.
    current: Terminal<Rc<dyn Animation<f64>>>,
    /// The next animation to potentially switch to.
    next: Option<Terminal<Rc<dyn Animation<f64>>>>,
    /// The mode for determining when to switch.
    mode: Option<SwitchMode>,
    /// Callback when switched.
    on_switched: Option<Terminal<Rc<dyn Fn()>>>,
    /// Last reported status.
    last_status: Option<AnimationStatus>,
    /// The value relays' subscriptions, for cleanup on the hops.
    current_listener: Option<flui_foundation::Subscription>,
    next_listener: Option<flui_foundation::Subscription>,
    current_status_subscription: Option<Terminal<flui_foundation::Subscription>>,
    disposed: bool,
}

fn detach_parents(
    value_listener: Option<flui_foundation::Subscription>,
    status_subscription: Option<Terminal<flui_foundation::Subscription>>,
    next_listener: Option<flui_foundation::Subscription>,
    retirement: &mut RecoveryScope<'_>,
) {
    if let Some(listener) = value_listener {
        retirement.run(|| listener.detach());
    }
    cancel_status_subscription(status_subscription, retirement);
    if let Some(listener) = next_listener {
        retirement.run(|| listener.detach());
    }
}

fn cancel_status_subscription(
    subscription: Option<Terminal<flui_foundation::Subscription>>,
    recovery: &mut RecoveryScope<'_>,
) {
    if let Some(subscription) = subscription {
        subscription.into_inner().detach_with_recovery(recovery);
    }
}

impl Drop for AnimationSwitchInner {
    fn drop(&mut self) {
        self.disposed = true;
        self.mode = None;
        let current = self.current.withdraw();
        let next = self.next.take();
        let callback = self.on_switched.take();
        let listener = self.current_listener.take();
        let status_subscription = self.current_status_subscription.take();
        let next_listener = self.next_listener.take();
        let mut retirement = Retirement::new();
        detach_parents(
            listener,
            status_subscription,
            next_listener,
            &mut retirement.scope(),
        );
        retirement.retire(callback);
        retirement.retire(current);
        retirement.retire(next);
        retirement.finish();
    }
}

impl AnimationSwitch {
    /// Creates a new animation switch.
    ///
    /// If `next` is `None`, this animation will just proxy `current` and never switch.
    /// If both animations have the same initial value, the switch immediately
    /// switches to `next` without calling the `on_switched` callback.
    ///
    /// # Arguments
    ///
    /// * `current` - The initial animation to proxy
    /// * `next` - The animation to switch to when values cross (optional)
    #[must_use]
    pub fn new(current: Rc<dyn Animation<f64>>, next: Option<Rc<dyn Animation<f64>>>) -> Self {
        let current = Terminal::new(current);
        let next = next.map(Terminal::new);

        let (actual_current, actual_next, mode) = if let Some(ref next_anim) = next {
            let current_value = current.value();
            let next_value = next_anim.value();

            if current_value == next_value {
                (Terminal::new(Rc::clone(next_anim.get())), None, None)
            } else {
                let mode = if current_value > next_value {
                    SwitchMode::Maximize
                } else {
                    SwitchMode::Minimize
                };
                (current, next, Some(mode))
            }
        } else {
            (current, None, None)
        };

        let initial_status = actual_current.status();
        let inner = AnimationSwitchInner {
            current: actual_current,
            next: actual_next,
            mode,
            on_switched: None,
            last_status: Some(initial_status),
            current_listener: None,
            next_listener: None,
            current_status_subscription: None,
            disposed: false,
        };

        let this = Self {
            owner: Rc::new(SwitchOwner {
                inner: Terminal::new(Rc::new(RefCell::new(inner))),
                channels: Channels::new(),
            }),
        };

        // Set up listeners
        this.setup_listeners();

        this
    }

    /// Sets a callback to be called when this animation switches to the next animation.
    ///
    /// This is not called if the two animations have the same initial value.
    #[must_use]
    pub fn on_switched<F>(self, callback: F) -> Self
    where
        F: Fn() + 'static,
    {
        let old = {
            let mut inner = self.owner.inner.borrow_mut();
            inner.on_switched.replace(Terminal::new(Rc::new(callback)))
        };
        drop(old);
        self
    }

    /// Returns the currently active animation.
    #[must_use]
    pub fn current(&self) -> Rc<dyn Animation<f64>> {
        Rc::clone(self.owner.inner.borrow().current.get())
    }

    /// Builds the status forwarder that re-emits the current animation's
    /// status transitions through the switch's own status channel.
    fn make_status_callback(
        inner_weak: &Weak<RefCell<AnimationSwitchInner>>,
        statuses: &Rc<Notifier<AnimationStatus>>,
    ) -> crate::StatusObserver {
        let inner_weak = Weak::clone(inner_weak);
        let statuses = Rc::downgrade(statuses);
        Rc::new(move |status, recovery| {
            if let Some(state) = inner_weak.upgrade() {
                let mut inner = state.borrow_mut();
                if inner.disposed {
                    return;
                }
                if inner.last_status != Some(status) {
                    inner.last_status = Some(status);
                    drop(inner);
                    if let Some(statuses) = statuses.upgrade() {
                        statuses.notify_with_recovery(&status, recovery);
                    }
                }
            }
        })
    }

    /// Sets up listeners on the current and next animations.
    fn setup_listeners(&self) {
        let inner_weak = Rc::downgrade(&self.owner.inner);
        let notifier = Rc::clone(self.owner.channels.values());
        let status_callback =
            Self::make_status_callback(&inner_weak, self.owner.channels.statuses());
        let status_callback_for_handler = Rc::clone(&status_callback);

        let make_value_handler = move |source: Weak<dyn Animation<f64>>| {
            let inner_weak = Weak::clone(&inner_weak);
            let notifier = Rc::clone(&notifier);
            let status_callback_for_handler = Rc::clone(&status_callback_for_handler);
            move |recovery: &mut RecoveryScope<'_>| {
                if let Some(state) = inner_weak.upgrade() {
                    let (current, next, mode) = {
                        let inner = state.borrow();
                        if inner.disposed {
                            return;
                        }
                        (Rc::clone(&inner.current), inner.next.clone(), inner.mode)
                    };
                    // Parent methods are user code and may re-enter this switch.
                    let should_switch = if let (Some(mode), Some(next)) = (mode, &next) {
                        let current_value = current.value();
                        let next_value = next.value();

                        match mode {
                            SwitchMode::Minimize => next_value <= current_value,
                            SwitchMode::Maximize => next_value >= current_value,
                        }
                    } else {
                        false
                    };
                    let mut inner = state.borrow_mut();
                    if inner.disposed || !Rc::ptr_eq(inner.current.get(), &current) {
                        return;
                    }

                    // On switch, rebind all listener bookkeeping so the ids stored
                    // in `inner` always describe live registrations on `current`:
                    //  - the old current's value + status listeners are removed
                    //    (it may be externally alive long after the hop);
                    //  - the promoted next's value listener becomes the current one;
                    //  - a fresh status listener is attached to the new current.
                    let mut callback = None;
                    let mut rebind = None;
                    if should_switch && let Some(next) = inner.next.take() {
                        let old_current =
                            std::mem::replace(&mut inner.current, Terminal::new(Rc::clone(&next)));
                        inner.mode = None;
                        let old_value_listener = inner.current_listener.take();
                        let old_status_subscription = inner.current_status_subscription.take();
                        inner.current_listener = inner.next_listener.take();
                        callback.clone_from(&inner.on_switched);
                        rebind = Some((
                            old_current,
                            old_value_listener,
                            old_status_subscription,
                            next,
                        ));
                    }
                    let should_notify = rebind.is_some()
                        || source
                            .upgrade()
                            .is_some_and(|src| Rc::ptr_eq(inner.current.get(), &src));
                    // Release the lock before touching other animations' listener
                    // registries or running user callbacks.
                    drop(inner);

                    if let Some((
                        old_current,
                        old_value_listener,
                        old_status_subscription,
                        new_current,
                    )) = rebind
                    {
                        if let Some(listener) = old_value_listener {
                            recovery.run(|| listener.detach());
                        }
                        // The old current releases only under this delivery's
                        // containment (it may be externally alive long after).
                        recovery.retire(old_current);
                        cancel_status_subscription(old_status_subscription, recovery);
                        let mut subscription = None;
                        recovery.run(|| {
                            subscription =
                                Some(Terminal::new(new_current.listen_status_with_recovery(
                                    Rc::clone(&status_callback_for_handler),
                                )));
                        });
                        let admitted = if subscription.is_some() {
                            let mut inner = state.borrow_mut();
                            if !inner.disposed && Rc::ptr_eq(inner.current.get(), &new_current) {
                                inner.current_status_subscription = subscription.take();
                                true
                            } else {
                                false
                            }
                        } else {
                            false
                        };
                        if admitted {
                            let mut status = None;
                            recovery.run(|| {
                                status = Some(new_current.status());
                            });
                            if let Some(status) = status {
                                status_callback_for_handler(status, recovery);
                            }
                        }
                        cancel_status_subscription(subscription, recovery);
                    }
                    if let Some(callback) = callback {
                        recovery.run(&**callback);
                        recovery.retire(callback);
                    }

                    // Notify listeners only when the active animation ticked or
                    // a crossover just promoted `next` into `current`, and only
                    // if `on_switched` did not dispose or drop this switch.
                    if should_notify && !state.borrow().disposed {
                        notifier.notify_listeners_with_recovery(recovery);
                    }
                }
            }
        };

        let (current, next) = {
            let inner = self.owner.inner.borrow_mut();
            (
                Terminal::new(Rc::clone(inner.current.get())),
                inner.next.clone(),
            )
        };
        let current_listener =
            current.listen_with_recovery(Rc::new(make_value_handler(Rc::downgrade(&current))));
        self.admit_value_subscription(&current, current_listener);
        if let Some(next) = next.as_ref() {
            let next_listener =
                next.listen_with_recovery(Rc::new(make_value_handler(Rc::downgrade(next))));
            self.admit_value_subscription(next, next_listener);
        }
        let status_parent = Terminal::new(self.current());
        let mut subscription = Some(Terminal::new(
            status_parent.listen_status_with_recovery(status_callback),
        ));
        let previous = {
            let mut inner = self.owner.inner.borrow_mut();
            if !inner.disposed && Rc::ptr_eq(inner.current.get(), &status_parent) {
                std::mem::replace(&mut inner.current_status_subscription, subscription.take())
            } else {
                None
            }
        };
        let mut recovery = Retirement::new();
        cancel_status_subscription(previous, &mut recovery.scope());
        cancel_status_subscription(subscription, &mut recovery.scope());
        recovery.finish();
    }

    fn admit_value_subscription(
        &self,
        parent: &Rc<dyn Animation<f64>>,
        subscription: flui_foundation::Subscription,
    ) {
        let (admitted, refused) = {
            let mut inner = self.owner.inner.borrow_mut();
            if inner.disposed {
                (None, Some(subscription))
            } else if Rc::ptr_eq(inner.current.get(), parent) {
                (inner.current_listener.replace(subscription), None)
            } else if inner
                .next
                .as_ref()
                .is_some_and(|next| Rc::ptr_eq(next.get(), parent))
            {
                (inner.next_listener.replace(subscription), None)
            } else {
                (None, Some(subscription))
            }
        };
        match (admitted, refused) {
            (Some(old), _) => old.detach(),
            (None, Some(subscription)) => drop(subscription),
            (None, None) => {}
        }
    }

    /// Disposes of this animation switch, cleaning up listeners.
    pub fn dispose(&self) {
        let mut retirement = Retirement::new();
        self.owner.channels.inherit_failure(&mut retirement.scope());
        dispose_switch(
            &self.owner.inner,
            &self.owner.channels,
            &mut retirement.scope(),
        );
        retirement.finish();
    }
}

fn dispose_switch(
    owner_inner: &Rc<RefCell<AnimationSwitchInner>>,
    channels: &Channels,
    retirement: &mut RecoveryScope<'_>,
) {
    let (current, next, value_listener, status_subscription, next_listener, callback) = {
        let mut inner = owner_inner.borrow_mut();
        if inner.disposed {
            return;
        }
        inner.disposed = true;
        inner.mode = None;
        (
            Terminal::new(Rc::clone(inner.current.get())),
            inner.next.take(),
            inner.current_listener.take(),
            inner.current_status_subscription.take(),
            inner.next_listener.take(),
            inner.on_switched.take(),
        )
    };
    detach_parents(
        value_listener,
        status_subscription,
        next_listener,
        retirement,
    );
    channels.dispose().retire_statuses_first(retirement);
    retirement.retire(callback);
    retirement.retire(current);
    retirement.retire(next);
}

impl Clone for AnimationSwitch {
    fn clone(&self) -> Self {
        Self {
            owner: Rc::clone(&self.owner),
        }
    }
}

impl Animation<f64> for AnimationSwitch {
    #[inline]
    fn value(&self) -> f64 {
        self.current().value()
    }

    #[inline]
    fn status(&self) -> AnimationStatus {
        self.current().status()
    }

    fn is_animating(&self) -> bool {
        let parent = {
            let inner = self.owner.inner.borrow();
            if inner.disposed {
                return false;
            }
            Rc::clone(&inner.current)
        };
        parent.is_animating()
    }

    /// Registers on the switch's own registry (NOT the current animation):
    /// `current` changes on a train-hop, so a delegated id would later be
    /// removed against the wrong animation. The internal per-current
    /// forwarder re-emits the active animation's transitions here.
    fn listen_status_with_recovery(
        &self,
        observer: crate::StatusObserver,
    ) -> flui_foundation::Subscription {
        if self.owner.inner.borrow().disposed {
            self.owner.reject_status(observer);
            return flui_foundation::Subscription::inert();
        }
        let id = self.owner.channels.add_status(observer);
        flui_foundation::Subscription::for_source(&self.owner, id, SwitchOwner::withdraw_status)
    }
}

impl Listenable for AnimationSwitch {
    fn listen(&self, listener: ListenerCallback) -> flui_foundation::Subscription {
        self.owner.channels.listen(listener)
    }
    fn listen_with_recovery(
        &self,
        relay: flui_foundation::ListenerObserver,
    ) -> flui_foundation::Subscription {
        self.owner.channels.listen_with_recovery(relay)
    }
}

impl fmt::Debug for AnimationSwitch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (current, has_next) = {
            let inner = self.owner.inner.borrow();
            (
                Terminal::new(Rc::clone(inner.current.get())),
                inner.next.is_some(),
            )
        };
        f.debug_struct("AnimationSwitch")
            .field("value", &current.value())
            .field("status", &current.status())
            .field("has_next", &has_next)
            .finish_non_exhaustive()
    }
}
