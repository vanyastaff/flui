//! [`SharedListenable`]: a value and the listener list that tells its readers, in the
//! one `Rc` allocation the value is shared through (ADR-0423 §1).

use std::fmt;
use std::ops::Deref;
use std::rc::{Rc, Weak};

use super::channel::{ListenerStorage, NotificationCallback, Notifier};
use super::{Listenable, ListenerCallback, ListenerObserver, SubscribedChannel, Subscription};
use crate::panic::PanicRecovery;
use crate::sequence::ListenerId;

/// A value shared through one `Rc` that holds its own listener list, made by
/// [`SharedListenable::new`].
///
/// A [`ChangeNotifier`](super::ChangeNotifier) allocates its list apart from
/// its owner the first time it is listened to, so that a [`Subscription`]
/// can hold the list weakly. A hosted value's subscriptions hold the value's
/// own allocation instead, by the weak reference `new` keeps in it, so the
/// list costs no allocation of its own. The layout is this crate's: a
/// subscription detaches from the list of the allocation it holds, and no
/// code of the value runs to find it.
///
/// A delivery runs as a [`ChangeNotifier`](super::ChangeNotifier)'s does: in
/// registration order, each listener contained, a listener detached
/// mid-round skipped, and the first panic resumed after the round
/// (ADR-0287). The allocation is kept alive for the round.
///
/// A `SharedListenable` moved out of its `Rc` (`Rc::into_inner`, `Rc::try_unwrap`) is
/// orphaned: the subscriptions made while it was shared can no longer reach
/// it. That is the only way out of the allocation: the weak reference the
/// value keeps to it makes `Rc::get_mut` refuse, so no `&mut` reaches a
/// shared value to swap or replace it. A `listen` or `notify` on an orphan is
/// a defect of its caller and panics in a debug build. A release build warns
/// and stays consistent: `listen` drops the listener and hands out an
/// [`inert`](Subscription::inert) subscription, and `notify` delivers nothing
/// and drops every listener the value still holds.
///
/// ```
/// use std::{cell::Cell, rc::Rc};
///
/// use flui_foundation::{SharedListenable, Listenable};
///
/// let level = SharedListenable::new(Cell::new(0_u32));
/// let seen = Rc::new(Cell::new(0));
/// let _listening = level.listen({
///     let (level, seen) = (Rc::downgrade(&level), Rc::clone(&seen));
///     Rc::new(move || {
///         if let Some(level) = level.upgrade() {
///             seen.set(level.get());
///         }
///     })
/// });
/// level.set(3);
/// level.notify();
/// assert_eq!(seen.get(), 3);
/// ```
pub struct SharedListenable<T> {
    listeners: ListenerStorage<()>,
    /// The allocation this value lives in: what a subscription detaches
    /// through. Dead once the value left it.
    this: Weak<SharedListenable<T>>,
    value: T,
}

impl<T: 'static> SharedListenable<T> {
    /// `value` with an empty listener list, in one `Rc` allocation.
    pub fn new(value: T) -> Rc<Self> {
        Rc::new_cyclic(|this| Self {
            listeners: ListenerStorage::new(false),
            this: this.clone(),
            value,
        })
    }

    /// Calls every listener, in registration order, then resumes the first
    /// panic one of them raised.
    ///
    /// The caller commits what the listeners read before it calls this
    /// (ADR-0287 §1). A listener may notify again: that call delivers its
    /// own round before the rest of this one.
    ///
    /// # Panics
    ///
    /// In a debug build, on a value moved out of its `Rc`, after it dropped
    /// the listeners it held; a release build warns and delivers nothing.
    #[track_caller]
    pub fn notify(&self) {
        // Kept for the round: a listener that drops the last outside owner
        // leaves this list alive until the round ends.
        let Some(held) = self.this.upgrade() else {
            self.listeners.release_all();
            orphan_used("notify");
            return;
        };
        // A round nested in one that already caught a panic inherits that
        // failure through `deliver`'s latch on the list, so its own panic is
        // dropped and it returns to the listener that called it.
        let mut recovery = PanicRecovery::new();
        {
            let mut scope = recovery.scope();
            Notifier::<()>::deliver(&self.listeners, &(), None, &mut scope, None::<fn()>, None);
            scope.retire(held);
        }
        recovery.finish();
    }

    /// How many listeners the list holds: one per live subscription, as
    /// [`ChangeNotifier::len`](super::ChangeNotifier::len) counts them.
    #[must_use]
    pub fn listener_count(&self) -> usize {
        self.listeners.len()
    }

    /// Admits `listener`, or drops it and hands out an inert subscription
    /// when the value is orphaned: no subscription could detach it.
    #[track_caller]
    fn admit(&self, listener: NotificationCallback<()>) -> Subscription {
        if self.this.strong_count() == 0 {
            drop(listener);
            orphan_used("listen");
            return Subscription::inert();
        }
        let id = self.listeners.admit(listener);
        let channel: Weak<dyn SubscribedChannel> = self.this.clone();
        Subscription::for_channel(channel, id)
    }
}

/// Reports a `listen` or `notify` on a [`SharedListenable`] moved out of its `Rc`,
/// once the value has done what it does in a release build: no listener of
/// it would ever be told again, so the misuse must not pass quietly.
#[cold]
#[track_caller]
fn orphan_used(operation: &'static str) {
    #[cfg(debug_assertions)]
    panic!(
        "BUG: SharedListenable::{operation} on a value moved out of the Rc that SharedListenable::new made: \
         its subscriptions cannot reach it, so it tells no listener"
    );
    #[cfg_attr(
        debug_assertions,
        expect(
            unreachable_code,
            reason = "the `panic!` above diverges in debug builds; the release-only warning is reachable"
        )
    )]
    {
        tracing::warn!(
            target: "flui.notifier",
            operation,
            "SharedListenable used after it was moved out of its Rc: it tells no listener"
        );
    }
}

impl<T> Deref for SharedListenable<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.value
    }
}

impl<T: 'static> SubscribedChannel for SharedListenable<T> {
    fn detach_listener(&self, id: ListenerId) {
        self.listeners.detach_listener(id);
    }
}

impl<T: 'static> Listenable for SharedListenable<T> {
    fn listen_with_recovery(&self, relay: ListenerObserver) -> Subscription {
        self.admit(NotificationCallback::relay(Rc::new(
            move |(): &(), recovery: &mut crate::panic::RecoveryScope<'_>| relay(recovery),
        )))
    }

    fn listen(&self, listener: ListenerCallback) -> Subscription {
        self.admit(NotificationCallback::plain(listener))
    }
}

impl<T: fmt::Debug> fmt::Debug for SharedListenable<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SharedListenable")
            .field("value", &self.value)
            .field("listeners", &self.listeners.len())
            .field("shared", &(self.this.strong_count() > 0))
            .finish()
    }
}
