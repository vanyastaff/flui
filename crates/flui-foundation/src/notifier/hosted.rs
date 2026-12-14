//! [`HostedNotifier`]: a listener list that lives inside the `Rc` allocation
//! of the value it belongs to (ADR-0423 §1).

use std::fmt;
use std::rc::{Rc, Weak};

use super::channel::{ListenerStorage, NotificationCallback, Notifier};
use super::{Listenable, ListenerCallback, ListenerObserver, SubscribedChannel, Subscription};
use crate::panic::PanicRecovery;
use crate::sequence::ListenerId;

/// A value shared through one `Rc` that holds its own listener list, made
/// by [`HostedNotifier::host`].
///
/// [`notifier`](Self::notifier) returns the notifier `host` handed to the
/// value's constructor; `host` checks it once the value exists.
pub trait NotifierHost: 'static {
    /// The notifier [`HostedNotifier::host`] made for this value.
    fn notifier(&self) -> &HostedNotifier;
}

impl<H: NotifierHost> SubscribedChannel for H {
    fn detach_listener(&self, id: ListenerId) {
        self.notifier().storage.detach_listener(id);
    }
}

/// A listener list held inline in the allocation of the value it notifies
/// for, so a shared value and its listeners cost that one allocation and
/// each listener's own callback.
///
/// A [`ChangeNotifier`](super::ChangeNotifier) allocates its list apart from
/// its owner the first time it is listened to, so that a [`Subscription`]
/// can hold the list weakly. A hosted notifier's subscriptions hold the
/// value instead, by the weak reference [`host`](Self::host) makes while it
/// builds the value, so the list needs no allocation of its own; it is not
/// `Clone`, since a clone would be a second list for one host.
///
/// A delivery runs as a [`ChangeNotifier`](super::ChangeNotifier)'s does:
/// in registration order, each listener contained, a listener detached
/// mid-round skipped, and the first panic resumed after the round
/// (ADR-0287). The host is kept alive for the round.
///
/// ```
/// use std::{cell::Cell, rc::Rc};
///
/// use flui_foundation::{HostedNotifier, Listenable, NotifierHost};
///
/// struct Level {
///     notifier: HostedNotifier,
///     value: Cell<u32>,
/// }
///
/// impl NotifierHost for Level {
///     fn notifier(&self) -> &HostedNotifier {
///         &self.notifier
///     }
/// }
///
/// let level = HostedNotifier::host(|notifier| Level {
///     notifier,
///     value: Cell::new(0),
/// });
/// let seen = Rc::new(Cell::new(0));
/// let _listening = level.notifier.listen({
///     let (level, seen) = (Rc::downgrade(&level), Rc::clone(&seen));
///     Rc::new(move || {
///         if let Some(level) = level.upgrade() {
///             seen.set(level.value.get());
///         }
///     })
/// });
/// level.value.set(3);
/// level.notifier.notify();
/// assert_eq!(seen.get(), 3);
/// ```
pub struct HostedNotifier {
    storage: ListenerStorage<()>,
    /// The value this list lives in: what a subscription detaches through.
    host: Weak<dyn SubscribedChannel>,
}

impl HostedNotifier {
    /// Builds a value with `make`, which receives the value's notifier and
    /// stores it, in one `Rc` allocation.
    ///
    /// # Panics
    ///
    /// When the value's [`NotifierHost::notifier`] returns another notifier
    /// than the one `make` received: its subscriptions would detach from a
    /// list they are not on.
    pub fn host<H: NotifierHost>(make: impl FnOnce(Self) -> H) -> Rc<H> {
        let hosted = Rc::new_cyclic(|this: &Weak<H>| {
            let host: Weak<dyn SubscribedChannel> = this.clone();
            make(Self {
                storage: ListenerStorage::new(false),
                host,
            })
        });
        assert!(
            std::ptr::addr_eq(hosted.notifier().host.as_ptr(), Rc::as_ptr(&hosted)),
            "BUG: a NotifierHost returns the notifier HostedNotifier::host made for it"
        );
        hosted
    }

    /// Calls every listener, in registration order, then resumes the first
    /// panic one of them raised.
    ///
    /// The caller commits what the listeners read before it calls this
    /// (ADR-0287 §1). A listener may notify again: that call delivers its
    /// own round before the rest of this one.
    pub fn notify(&self) {
        // Kept for the round: a listener that drops the host's last outside
        // owner leaves this list alive until the round ends.
        let held = self.host.upgrade();
        let mut recovery = PanicRecovery::new();
        if self.storage.failed() {
            recovery.inherit_failure();
        }
        {
            let mut scope = recovery.scope();
            Notifier::<()>::deliver(&self.storage, &(), None, &mut scope, || {});
            scope.retire(held);
        }
        recovery.finish();
    }

    fn subscription(&self, id: ListenerId) -> Subscription {
        Subscription::for_channel(self.host.clone(), id)
    }
}

impl Listenable for HostedNotifier {
    fn listen_with_recovery(&self, relay: ListenerObserver) -> Subscription {
        let id = self.storage.admit(NotificationCallback::relay(Rc::new(
            move |(): &(), recovery: &mut crate::panic::RecoveryScope<'_>| relay(recovery),
        )));
        self.subscription(id)
    }

    fn listen(&self, listener: ListenerCallback) -> Subscription {
        let id = self.storage.admit(NotificationCallback::plain(listener));
        self.subscription(id)
    }
}

impl fmt::Debug for HostedNotifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostedNotifier")
            .field("listeners", &self.storage.len())
            .finish_non_exhaustive()
    }
}
