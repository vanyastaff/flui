//! [`Notifier<Arg>`]: an owner-local channel that lends `&Arg` to each listener.
//!
//! A delivery snapshots the registrations under a borrow, releases it, and calls
//! them in registration order. A listener removed by an earlier one in the same
//! delivery is skipped, a dispose stops the tail, and a listener's panic is
//! contained so the rest still run; the first failure is resumed after the
//! round (ADR-0287). [`ChangeNotifier`](super::ChangeNotifier) is a
//! `Notifier<()>` with its own use-after-dispose message.

use crate::panic::RecoveryScope;
use std::{
    any::Any,
    cell::{Cell, OnceCell, RefCell},
    fmt,
    rc::Rc,
};

use crate::notifier::{ListenerCallback, ListenerObserver};
use crate::panic::PanicRecovery;
use crate::sequence::IdMint;
use crate::sequence::ListenerId;
use smallvec::SmallVec;

/// A listener callback that borrows its argument for the duration of the call.
pub type NotifierCallback<Arg> = Rc<dyn Fn(&Arg) + 'static>;

/// A callback that runs inside the notifying delivery's [`RecoveryScope`]: the
/// form a relay registers so the first failure of the whole delivery stays
/// authoritative (for example a custom animation's `listen_status_with_recovery`).
pub type RecoveryCallback<Arg> = Rc<dyn Fn(&Arg, &mut RecoveryScope<'_>)>;

/// A registered callback withdrawn from its channel, for the withdrawing owner
/// to retire through a [`RecoveryScope`] (see [`Notifier::take_callback`]).
///
/// The channel stores this value itself, with no envelope around it: every
/// kind is already one shared closure, so the registration costs the
/// caller's own allocation and nothing more.
pub struct NotificationCallback<Arg>(CallbackKind<Arg>);

/// Every kind holds its closure behind an `Rc`. A delivery's snapshot is a
/// [`share`](NotificationCallback::share) of each registration, so a listener
/// withdrawn while it runs (its own detach, a dispose, an earlier listener's
/// removal) is still owned by the snapshot until the round's tail retires it
/// under containment: its captures are never destroyed during its own call.
enum CallbackKind<Arg> {
    User(NotifierCallback<Arg>),
    Relay(RecoveryCallback<Arg>),
    /// A listener that takes no argument, held as it was given: no adapter
    /// is allocated to drop the argument.
    Plain(ListenerCallback),
    /// A recovery-aware relay that takes no argument, held as it was given:
    /// no adapter closure is allocated on [`ChangeNotifier`](super::ChangeNotifier)
    /// or [`SharedListenable`](super::SharedListenable).
    PlainRelay(ListenerObserver),
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<NotificationCallback<()>>() == 24);

impl<Arg> NotificationCallback<Arg> {
    /// Package a withdrawn user callback for enclosing-owner retirement.
    #[doc(hidden)]
    pub fn user(callback: NotifierCallback<Arg>) -> Self {
        Self(CallbackKind::User(callback))
    }
    /// Package a refused framework relay for enclosing-owner retirement.
    #[doc(hidden)]
    pub fn relay(callback: RecoveryCallback<Arg>) -> Self {
        Self(CallbackKind::Relay(callback))
    }
    /// A listener that takes no argument, registered as given.
    pub(super) fn plain(callback: ListenerCallback) -> Self {
        Self(CallbackKind::Plain(callback))
    }
    /// A recovery-aware relay that takes no argument, registered as given.
    pub(super) fn plain_relay(relay: ListenerObserver) -> Self {
        Self(CallbackKind::PlainRelay(relay))
    }
    /// A second owner of the same closure, for a delivery's snapshot: a
    /// reference count, never an allocation. Not `Clone`, so a withdrawn
    /// callback handed to its owner has exactly the owners the channel made.
    fn share(&self) -> Self {
        Self(match &self.0 {
            CallbackKind::User(callback) => CallbackKind::User(Rc::clone(callback)),
            CallbackKind::Relay(callback) => CallbackKind::Relay(Rc::clone(callback)),
            CallbackKind::Plain(callback) => CallbackKind::Plain(Rc::clone(callback)),
            CallbackKind::PlainRelay(relay) => CallbackKind::PlainRelay(Rc::clone(relay)),
        })
    }
    /// Whether this handle is the sole remaining owner of the callback closure.
    /// Dropping a non-unique handle only decrements the `Rc` count and cannot
    /// invoke user destructors.
    #[inline]
    fn is_unique(&self) -> bool {
        match &self.0 {
            CallbackKind::User(callback) => Rc::strong_count(callback) == 1,
            CallbackKind::Relay(callback) => Rc::strong_count(callback) == 1,
            CallbackKind::Plain(callback) => Rc::strong_count(callback) == 1,
            CallbackKind::PlainRelay(relay) => Rc::strong_count(relay) == 1,
        }
    }
    fn invoke(&self, arg: &Arg, recovery: &mut RecoveryScope<'_>) {
        match &self.0 {
            CallbackKind::User(callback) => callback(arg),
            CallbackKind::Relay(callback) => callback(arg, recovery),
            CallbackKind::Plain(callback) => callback(),
            CallbackKind::PlainRelay(relay) => relay(recovery),
        }
    }
}

impl<Arg> fmt::Debug for NotificationCallback<Arg> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NotificationCallback")
            .finish_non_exhaustive()
    }
}

/// The registrations of one channel, in registration order.
///
/// Identities are minted in ascending order, so the entries are sorted by
/// the order they arrive in: a lookup is a binary search, a delivery walks
/// them as they lie, and a channel with one listener holds it inline, with
/// no table beside it. A withdrawn registration leaves its slot empty until
/// the empty slots outnumber the live ones, so withdrawing every listener of
/// a large channel one at a time is linear in all, not quadratic.
struct Listeners<Arg> {
    slots: SmallVec<[(ListenerId, Option<NotificationCallback<Arg>>); 1]>,
    live: usize,
}

impl<Arg> Default for Listeners<Arg> {
    fn default() -> Self {
        Self {
            slots: SmallVec::new(),
            live: 0,
        }
    }
}

impl<Arg> Listeners<Arg> {
    fn len(&self) -> usize {
        self.live
    }

    fn is_empty(&self) -> bool {
        self.live == 0
    }

    /// Registers `callback` under `id`, which is newer than every identity
    /// this channel holds.
    fn admit(&mut self, id: ListenerId, callback: NotificationCallback<Arg>) {
        debug_assert!(
            self.slots.last().is_none_or(|(last, _)| *last < id),
            "listener ids are monotonic (see mint_id) — a fresh id is never \
             older than a registration"
        );
        self.slots.push((id, Some(callback)));
        self.live += 1;
    }

    fn slot(&self, id: ListenerId) -> Option<usize> {
        self.slots.binary_search_by_key(&id, |(slot, _)| *slot).ok()
    }

    fn contains(&self, id: ListenerId) -> bool {
        self.slot(id)
            .is_some_and(|index| self.slots[index].1.is_some())
    }

    /// Withdraws the registration `id` names and hands its callback out, for
    /// the caller to destroy outside the channel's borrow.
    fn withdraw(&mut self, id: ListenerId) -> Option<NotificationCallback<Arg>> {
        let index = self.slot(id)?;
        let callback = self.slots[index].1.take()?;
        self.live -= 1;
        // Only empty slots are removed here, and an empty slot owns nothing:
        // no destructor runs under the borrow.
        if self.slots.len() - self.live > self.live {
            self.slots.retain(|(_, callback)| callback.is_some());
        }
        Some(callback)
    }

    /// The live registrations, oldest first.
    fn iter(&self) -> impl Iterator<Item = (ListenerId, &NotificationCallback<Arg>)> {
        self.slots
            .iter()
            .filter_map(|(id, callback)| Some((*id, callback.as_ref()?)))
    }

    /// Every live registration, oldest first, leaving the channel empty.
    fn into_callbacks(self) -> impl Iterator<Item = (ListenerId, NotificationCallback<Arg>)> {
        self.slots
            .into_iter()
            .filter_map(|(id, callback)| Some((id, callback?)))
    }
}

/// The physical shared owner, including retirement of the final listener set.
pub(super) struct ListenerStorage<Arg> {
    entries: RefCell<Listeners<Arg>>,
    /// Nested deliveries in progress. A nesting is a frame of the stack, so
    /// it never nears `u32::MAX`; the narrower count keeps the storage, which
    /// every listened-to or observed channel allocates, one word smaller.
    delivery_depth: Cell<u32>,
    failed: Cell<bool>,
    /// What the delivery in progress retires when its outermost round ends.
    /// Made by the first removal or hand-over during a delivery and kept
    /// after it, so a channel nobody removes from mid-delivery holds one
    /// empty slot instead of two lists.
    retiring: RefCell<Option<Box<Retiring<Arg>>>>,
    /// Set when any callback or deferred capture is pushed into `retiring`,
    /// cleared by `take_retiring`. Lets the common delivery path skip a
    /// `RefCell::borrow_mut` on `retiring` when nothing was withdrawn.
    has_retiring: Cell<bool>,
    /// Listener identities: the owner-local mint whose refusal is sticky, so
    /// a listener id is never issued twice.
    next_id: IdMint<ListenerId>,
    /// Monotonic count of listener withdrawals (saturating at `u32::MAX`).
    /// Delivery uses this to skip per-listener membership checks when no
    /// listener was removed during the round.
    withdrawals: Cell<u32>,
    is_disposed: Cell<bool>,
}

impl<Arg> Drop for ListenerStorage<Arg> {
    fn drop(&mut self) {
        // Empty the field before any capture can unwind through its drop glue.
        // Final Rc ownership gives exclusive access without holding a borrow.
        let Retiring {
            removed: mut callbacks,
            deferred,
        } = self
            .retiring
            .get_mut()
            .take()
            .map_or_default(|retiring| *retiring);
        callbacks.extend(std::mem::take(self.entries.get_mut()).into_callbacks());
        retire_callbacks(callbacks);
        drop(deferred);
    }
}

/// What a delivery in progress holds until its outermost round ends.
struct Retiring<Arg> {
    /// Listeners removed during the delivery.
    removed: Vec<(ListenerId, NotificationCallback<Arg>)>,
    /// Captures handed over by [`Notifier::retire_after_delivery`], retired
    /// after the round's own removed listeners.
    deferred: Vec<Box<dyn Any>>,
}

impl<Arg> Default for Retiring<Arg> {
    fn default() -> Self {
        Self {
            removed: Vec::new(),
            deferred: Vec::new(),
        }
    }
}

impl<Arg> ListenerStorage<Arg> {
    /// An empty list, disposed from the start when `disposed` is set.
    pub(super) fn new(disposed: bool) -> Self {
        Self {
            entries: RefCell::new(Listeners::default()),
            delivery_depth: Cell::new(0),
            failed: Cell::new(false),
            retiring: RefCell::new(None),
            has_retiring: Cell::new(false),
            next_id: IdMint::new(),
            withdrawals: Cell::new(0),
            is_disposed: Cell::new(disposed),
        }
    }

    /// Registers `listener` under a fresh identity and returns it.
    pub(super) fn admit(&self, listener: NotificationCallback<Arg>) -> ListenerId {
        let id = self
            .next_id
            .next()
            .expect("BUG: listener identities exhausted");
        self.entries.borrow_mut().admit(id, listener);
        id
    }

    /// The live registrations.
    pub(super) fn len(&self) -> usize {
        self.entries.borrow().len()
    }

    /// Drops every registration, outside the borrow, in registration order.
    pub(super) fn release_all(&self) {
        let taken = std::mem::take(&mut *self.entries.borrow_mut());
        retire_listeners(taken);
    }

    #[inline]
    fn note_withdrawal(&self) {
        self.withdrawals
            .set(self.withdrawals.get().saturating_add(1));
    }

    /// The lists of the delivery in progress, made on first use. The borrow
    /// is held only while a value is pushed: nothing is dropped under it.
    fn retiring(&self) -> std::cell::RefMut<'_, Retiring<Arg>> {
        self.has_retiring.set(true);
        std::cell::RefMut::map(self.retiring.borrow_mut(), |slot| {
            &mut **slot.get_or_insert_with(Box::default)
        })
    }

    /// Takes what the delivery has gathered so far, or `None` when there is
    /// nothing left to retire. The lists are handed out; the slot stays.
    #[expect(
        clippy::type_complexity,
        reason = "the two lists of one delivery, taken together and used once"
    )]
    fn take_retiring(
        &self,
    ) -> Option<(
        Vec<(ListenerId, NotificationCallback<Arg>)>,
        Vec<Box<dyn Any>>,
    )> {
        if !self.has_retiring.get() {
            return None;
        }
        self.has_retiring.set(false);
        let mut slot = self.retiring.borrow_mut();
        let retiring = slot.as_mut()?;
        if retiring.removed.is_empty() && retiring.deferred.is_empty() {
            return None;
        }
        Some((
            std::mem::take(&mut retiring.removed),
            std::mem::take(&mut retiring.deferred),
        ))
    }
}

fn retire_listeners<Arg>(listeners: Listeners<Arg>) {
    retire_callbacks(listeners.into_callbacks().collect());
}

/// Drop callbacks in registration order. If one destructor panics, the rest
/// are still destroyed and the first panic propagates; one that panics during
/// that unwind aborts, as in std (ADR-0281).
fn retire_callbacks<Arg>(mut callbacks: Vec<(ListenerId, NotificationCallback<Arg>)>) {
    callbacks.sort_unstable_by_key(|(id, _)| *id);
    drop(callbacks);
}

/// The channel a [`Subscription`](crate::notifier::Subscription) holds as a
/// weak: the removal of its own listener. Sealed: the only implementations
/// are this crate's listener storages, shared ([`Notifier`]'s) or held inline
/// in a [`SharedListenable`](super::SharedListenable) value, each removing from its own list with
/// no code outside this crate run to find it, so a subscription can only
/// detach through the channel it subscribed on: a [`ListenerId`]'s value
/// never names another channel's registration.
pub(crate) trait SubscribedChannel {
    fn detach_listener(&self, id: ListenerId);
}

impl<Arg: 'static> SubscribedChannel for ListenerStorage<Arg> {
    /// The removal that stays committed on every exit: the entry leaves the
    /// map under its borrow, the callback destroys outside it — through the
    /// delivery's retired list while a notify round is in progress, whose
    /// containment the round's tail provides (ADR-0287).
    fn detach_listener(&self, id: ListenerId) {
        let callback = self.entries.borrow_mut().withdraw(id);
        if let Some(callback) = callback {
            self.note_withdrawal();
            if self.delivery_depth.get() != 0 {
                self.retiring().removed.push((id, callback));
            } else {
                drop(callback);
            }
        }
    }
}

/// A generic, typed, hardened notification channel. See module docs.
///
/// Cloning shares the same underlying listener set, id counter, and disposed
/// flag (`Rc`-backed), so a callback holding its own clone observes disposal
/// performed elsewhere, matching `ChangeNotifier`'s semantics. The shared
/// storage is allocated by the first registration, clone or id a channel
/// hands out, or by its first round with an observer, whose withdrawals the
/// storage holds: a channel nobody listens to or observes costs no
/// allocation, and its disposal is a flag of its own until then.
///
/// Removal, clearing, disposal and final-owner destruction drop callbacks
/// outside the borrow, in registration order. If a destructor panics, the
/// rest are still dropped and the first panic propagates; one that panics
/// while the thread is already unwinding aborts, as in std (ADR-0281).
pub struct Notifier<Arg> {
    storage: OnceCell<Rc<ListenerStorage<Arg>>>,
    /// Whether the channel was disposed before it had storage; the storage
    /// made after that starts disposed. A flag, not storage made disposed, so
    /// that retiring an owner nobody listened to allocates nothing
    /// (`flui-animation`'s `retiring_idle_registry_owners_allocates_nothing`).
    disposed_unshared: Cell<bool>,
}

impl<Arg> Clone for Notifier<Arg> {
    fn clone(&self) -> Self {
        Self {
            storage: OnceCell::from(Rc::clone(self.listeners())),
            disposed_unshared: Cell::new(false),
        }
    }
}

impl<Arg> Default for Notifier<Arg> {
    fn default() -> Self {
        Self::new()
    }
}

impl<Arg> fmt::Debug for Notifier<Arg> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Notifier")
            .field("listeners", &self.len())
            .field("is_disposed", &self.is_disposed())
            .finish_non_exhaustive()
    }
}

impl<Arg> Notifier<Arg> {
    /// Create an empty notifier. It allocates nothing until it is listened
    /// to, cloned or notified with an observer.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            storage: OnceCell::new(),
            disposed_unshared: Cell::new(false),
        }
    }

    /// The shared storage, made now if the channel has none.
    fn listeners(&self) -> &Rc<ListenerStorage<Arg>> {
        self.storage
            .get_or_init(|| Rc::new(ListenerStorage::new(self.disposed_unshared.get())))
    }

    /// The shared storage, if the channel has any: a channel without it has
    /// no listener, no delivery in progress and no failure.
    fn shared(&self) -> Option<&Rc<ListenerStorage<Arg>>> {
        self.storage.get()
    }

    /// Whether `other` is this channel or a clone of it. A clone makes the
    /// storage it shares, so a channel without one has no clone.
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        match (self.shared(), other.shared()) {
            (Some(shared), Some(other)) => Rc::ptr_eq(shared, other),
            _ => std::ptr::eq(self, other),
        }
    }

    /// `pub(crate)` so [`crate::notifier::ChangeNotifier`]'s release-mode
    /// use-after-dispose path can hand out an unregistered id without
    /// tripping this notifier's own (differently-worded) disposed check.
    pub(crate) fn mint_id(&self) -> ListenerId {
        self.listeners()
            .next_id
            .next()
            .expect("BUG: listener identities exhausted")
    }

    /// Whether [`dispose`](Self::dispose) has been called (shared across clones).
    #[must_use]
    #[inline]
    pub fn is_disposed(&self) -> bool {
        self.shared().map_or_else(
            || self.disposed_unshared.get(),
            |storage| storage.is_disposed.get(),
        )
    }

    /// Debug-panics if disposed; release degrades to `tracing::warn!` + no-op.
    /// Returns `true` if the caller should early-return (disposed in release).
    #[inline]
    fn check_disposed(&self) -> bool {
        if self.is_disposed() {
            #[cfg(debug_assertions)]
            panic!("Notifier used after dispose: once dispose() is called the channel is unusable");
            // Unreachable in debug (the panic above diverges); reached only in
            // release, where use-after-dispose degrades to a warn + no-op. The
            // lint therefore only exists in debug builds — hence `cfg_attr`.
            #[cfg_attr(
                debug_assertions,
                expect(
                    unreachable_code,
                    reason = "the `panic!` above diverges in debug builds; the release-only block is reachable"
                )
            )]
            {
                tracing::warn!(target: "flui.notifier", "Notifier used after dispose");
                return true;
            }
        }
        false
    }

    /// Subscribe with an owned [`Subscription`](crate::notifier::Subscription):
    /// hold it, and the listener fires; drop it, and the listener detaches
    /// from this channel.
    ///
    /// A listener detached mid-notify is skipped for the rest of its round and
    /// retired at its tail. On a disposed channel a release build hands back
    /// a subscription that names nothing; a debug build panics.
    ///
    /// The channel's value borrow does not follow the subscription: its
    /// storage is held as a `'static` channel, so `Arg: 'static`.
    ///
    /// # Panics
    ///
    /// In debug builds, panics on a disposed channel. A release build logs a
    /// warning and does nothing.
    pub fn listen(&self, listener: ListenerCallback) -> crate::notifier::Subscription
    where
        Arg: 'static,
    {
        let id = if self.check_disposed() {
            self.mint_id()
        } else {
            self.add_plain_unchecked(listener)
        };
        let channel: Rc<dyn SubscribedChannel> = self.listeners().clone();
        crate::notifier::Subscription::for_channel(Rc::downgrade(&channel), id)
    }

    /// Subscribe a listener that reads the notified value, under an owned
    /// [`Subscription`](crate::notifier::Subscription): the argument-taking
    /// form of [`listen`](Self::listen). Hold it, and the listener fires on
    /// every [`notify`](Self::notify) with that round's `&Arg`; drop it, and
    /// the listener detaches from this channel.
    ///
    /// # Panics
    ///
    /// In debug builds, panics on a disposed channel. A release build logs a
    /// warning and does nothing.
    pub fn subscribe(&self, listener: NotifierCallback<Arg>) -> crate::notifier::Subscription
    where
        Arg: 'static,
    {
        let id = if self.check_disposed() {
            self.mint_id()
        } else {
            self.add_unchecked(listener)
        };
        let channel: Rc<dyn SubscribedChannel> = self.listeners().clone();
        crate::notifier::Subscription::for_channel(Rc::downgrade(&channel), id)
    }

    /// Subscribe a [`RecoveryCallback`] under an owned
    /// [`Subscription`](crate::notifier::Subscription): hold it, and the
    /// relay fires on every [`notify`](Self::notify), borrowing each
    /// delivery's recovery scope; drop it, and the relay detaches from this
    /// channel. The relay's custody matches [`add_with_recovery`](Self::add_with_recovery)'s.
    pub fn listen_with_recovery(
        &self,
        relay: RecoveryCallback<Arg>,
    ) -> crate::notifier::Subscription
    where
        Arg: 'static,
    {
        let id = self.add_with_recovery(relay);
        let channel: Rc<dyn SubscribedChannel> = self.listeners().clone();
        crate::notifier::Subscription::for_channel(Rc::downgrade(&channel), id)
    }

    /// A user listener's admission without the disposed gate — for wrappers
    /// (`ChangeNotifier`) that run their own differently-branded entry check
    /// first. A second gate here would turn a `dispose` racing in between the
    /// wrapper's check and this call into a generically-worded debug panic,
    /// where the historical single-check semantics let the already-started
    /// call proceed.
    pub(crate) fn add_unchecked(&self, listener: NotifierCallback<Arg>) -> ListenerId {
        self.admit_callback(NotificationCallback::user(listener))
    }

    /// [`Self::add_unchecked`] for a listener that takes no argument: it is
    /// registered as given, with no adapter around it.
    pub(crate) fn add_plain_unchecked(&self, listener: ListenerCallback) -> ListenerId {
        self.admit_callback(NotificationCallback::plain(listener))
    }

    /// [`Self::add_unchecked`] for a recovery-aware relay that takes no argument:
    /// registered as given without an adapter closure.
    pub(crate) fn add_plain_with_recovery_unchecked(&self, relay: ListenerObserver) -> ListenerId {
        self.admit_callback(NotificationCallback::plain_relay(relay))
    }

    /// Owned subscription for a recovery-aware relay after a wrapper's own
    /// disposed check, storing `relay` directly without an adapter closure.
    pub(crate) fn subscription_for_id(&self, id: ListenerId) -> crate::notifier::Subscription
    where
        Arg: 'static,
    {
        let channel: Rc<dyn SubscribedChannel> = self.listeners().clone();
        crate::notifier::Subscription::for_channel(Rc::downgrade(&channel), id)
    }

    /// Register a [`RecoveryCallback`] in the same ordered notification channel
    /// as [`subscribe`](Self::subscribe), withdrawn by its id through
    /// [`take_callback`](Self::take_callback): the custody form a custom
    /// source's recovery-aware subscription is built on.
    ///
    /// # Panics
    ///
    /// In debug builds, panics on a disposed channel. A release build logs a
    /// warning and does nothing.
    pub fn add_with_recovery(&self, listener: RecoveryCallback<Arg>) -> ListenerId {
        if self.check_disposed() {
            return self.mint_id();
        }
        self.admit_callback(NotificationCallback::relay(listener))
    }

    fn admit_callback(&self, listener: NotificationCallback<Arg>) -> ListenerId {
        self.listeners().admit(listener)
    }

    /// Runs `mutate` against the locked listener list and returns whatever it
    /// extracts (a removed listener, or the whole displaced list on a clear),
    /// only after this notifier's own lock has released.
    ///
    /// A removed/displaced [`NotifierCallback`]'s `Drop` may run arbitrary user
    /// code: the last `Arc` clone of a listener closure reaching zero can
    /// destroy captured state whose own destructor calls back into this same
    /// notifier (e.g. another `remove`/`dispose`). `mutate` itself only
    /// touches the list while the guard is held; its *return value* is not
    /// dropped here — it is this function's tail expression, so the guard
    /// (a temporary scoped to this function body) releases before the
    /// caller ever receives, and can drop, the extracted value.
    fn extract_locked<T>(&self, mutate: impl FnOnce(&mut Listeners<Arg>) -> T) -> T {
        match self.shared() {
            Some(storage) => {
                storage.note_withdrawal();
                mutate(&mut storage.entries.borrow_mut())
            }
            // A channel without storage holds no listener: withdraw from an
            // empty list rather than make storage to empty.
            None => mutate(&mut Listeners::default()),
        }
    }

    /// Withdraw a registration without destroying its callback: the caller
    /// retires the returned callback, handed over by value, through its recovery scope, after
    /// [`inherit_failure`](Self::inherit_failure). This is the removal half of a
    /// custom source's recovery-aware subscription; a
    /// [`Subscription`](crate::notifier::Subscription)'s detach drops the
    /// callback under the channel's own scope instead.
    #[must_use]
    pub fn take_callback(&self, id: ListenerId) -> Option<NotificationCallback<Arg>> {
        self.extract_locked(|listeners| listeners.withdraw(id))
    }

    #[doc(hidden)]
    pub fn take_all_callbacks(&self) -> Vec<NotificationCallback<Arg>> {
        self.extract_locked(std::mem::take)
            .into_callbacks()
            .map(|(_, callback)| callback)
            .collect::<Vec<NotificationCallback<Arg>>>()
    }

    #[doc(hidden)]
    #[must_use]
    pub fn dispose_and_take_callbacks(&self) -> Vec<NotificationCallback<Arg>> {
        self.mark_disposed();
        self.take_all_callbacks()
    }

    /// Remove all listeners.
    ///
    /// # Panics
    ///
    /// In debug builds, panics on a disposed channel. A release build logs a
    /// warning and does nothing.
    pub fn remove_all(&self) {
        if self.check_disposed() {
            return;
        }
        self.remove_all_unchecked();
    }

    /// [`Self::remove_all`] without the disposed gate — same single-check
    /// rationale as [`Self::add_unchecked`]; racing a `dispose` here is
    /// harmless (both clear the same map).
    pub(crate) fn remove_all_unchecked(&self) {
        self.retire_removed_map(self.extract_locked(std::mem::take));
    }

    /// Number of registered listeners.
    #[must_use]
    #[inline]
    pub fn len(&self) -> usize {
        self.shared()
            .map_or(0, |storage| storage.entries.borrow().len())
    }

    /// Whether there are no listeners.
    #[must_use]
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.shared()
            .is_none_or(|storage| storage.entries.borrow().is_empty())
    }

    /// Capture membership when a framework owner commits a queued notification.
    #[doc(hidden)]
    #[must_use]
    pub fn listener_ids(&self) -> Vec<ListenerId> {
        self.shared().map_or_else(Vec::new, |storage| {
            storage
                .entries
                .borrow()
                .iter()
                .map(|(id, _)| id)
                .collect::<Vec<ListenerId>>()
        })
    }

    /// Hand `capture` to this channel's delivery in progress: it retires with
    /// the round's own removed listeners, when the outermost delivery ends,
    /// under the round's containment. Returns it when no delivery is in
    /// progress, for the caller to retire now.
    ///
    /// An owner of several channels uses this to keep a capture withdrawn
    /// from one channel alive across another channel's round.
    pub fn retire_after_delivery<T: 'static>(&self, capture: T) -> Option<T> {
        let Some(storage) = self.delivering() else {
            return Some(capture);
        };
        storage.retiring().deferred.push(Box::new(capture));
        None
    }

    /// Carry a failure this channel's current delivery already holds into
    /// `recovery`, so a withdrawal made during that delivery retires its
    /// captures under containment and that failure stays the first.
    pub fn inherit_failure(&self, recovery: &mut RecoveryScope<'_>) {
        if self
            .delivering()
            .is_some_and(|storage| storage.failed.get())
        {
            recovery.inherit_failure();
        }
    }

    /// Discard listeners and mark disposed. Idempotent (second call is a no-op).
    pub fn dispose(&self) {
        if self.mark_disposed() {
            return;
        }
        self.retire_removed_map(self.extract_locked(std::mem::take));
    }

    /// Mark the channel disposed, in its storage or, before it has any, in
    /// its own flag. Returns whether it already was.
    fn mark_disposed(&self) -> bool {
        match self.shared() {
            Some(storage) => storage.is_disposed.replace(true),
            None => self.disposed_unshared.replace(true),
        }
    }

    /// The storage while a delivery is in progress on it.
    fn delivering(&self) -> Option<&Rc<ListenerStorage<Arg>>> {
        self.shared()
            .filter(|storage| storage.delivery_depth.get() != 0)
    }

    fn retire_removed_map(&self, callbacks: Listeners<Arg>) {
        if let Some(storage) = self.delivering() {
            storage
                .retiring()
                .removed
                .extend(callbacks.into_callbacks());
        } else {
            retire_listeners(callbacks);
        }
    }
}

impl<Arg> Notifier<Arg> {
    /// Fire every listener with `arg`, in registration order.
    ///
    /// Mirrors [`ChangeNotifier::notify_listeners`](crate::notifier::ChangeNotifier::notify_listeners):
    /// a snapshot of `(id, callback)` pairs is taken under a borrow, which is
    /// released before any callback fires (re-entrancy safe), each listener's
    /// live registration is re-checked so one removed mid-notify is skipped, and
    /// each callback runs contained (`panic::catch`) so a panicking listener does not
    /// abort the rest. Listeners fire in ascending [`ListenerId`] order (the
    /// list keeps them in that order). Listeners
    /// *added* during a notify round are NOT fired in that round — only in the
    /// next one (same round-N-vs-round-N+1 rule as `notify_listeners`).
    /// Arguments are borrowed: notification never clones or destroys the value.
    /// A caught listener panic is held while the rest of the round runs; the
    /// snapshot's callbacks then retire one at a time under the round's
    /// containment, and the first panic propagates. A capture aggregate that
    /// panics again while one of its fields unwinds aborts, as in std
    /// (ADR-0281).
    ///
    /// # Panics
    ///
    /// In debug builds, panics on a disposed channel. A release build logs a
    /// warning and does nothing.
    pub fn notify(&self, arg: &Arg) {
        if self.check_disposed() {
            return;
        }
        self.notify_unchecked(arg);
    }

    /// [`Self::notify`] without the entry disposed gate — same single-check
    /// rationale as [`Self::add_unchecked`]. The firing loop itself is
    /// dispose-safe either way: disposing the channel skips its remaining
    /// snapshot entries, and a disposed listener list yields an empty snapshot.
    pub(crate) fn notify_unchecked(&self, arg: &Arg) {
        let mut recovery = PanicRecovery::new();
        if self.shared().is_some_and(|storage| storage.failed.get()) {
            recovery.inherit_failure();
        }
        self.notify_unchecked_with_recovery(arg, &mut recovery.scope());
        recovery.finish();
    }

    /// Notify inside an enclosing delivery's [`RecoveryScope`], for a relay that
    /// forwards a notification it is itself receiving.
    ///
    /// # Panics
    ///
    /// In debug builds, panics on a disposed channel. A release build logs a
    /// warning and does nothing.
    pub fn notify_with_recovery(&self, arg: &Arg, recovery: &mut RecoveryScope<'_>) {
        if !self.check_disposed() {
            self.notify_unchecked_with_recovery(arg, recovery);
        }
    }

    /// [`notify_with_recovery`](Self::notify_with_recovery) that calls `watch` with the
    /// delivery's scope ahead of every listener and every capture it retires, so an owner whose
    /// state follows whether the delivery holds a failure is up to date when that user code
    /// calls it.
    #[doc(hidden)]
    pub fn notify_with_recovery_watched(
        &self,
        arg: &Arg,
        recovery: &mut RecoveryScope<'_>,
        watch: &dyn Fn(&RecoveryScope<'_>),
    ) {
        if !self.check_disposed()
            && let Some(storage) = self.shared()
        {
            Self::deliver(storage, arg, None, recovery, None::<fn()>, Some(watch));
        }
    }

    pub(crate) fn notify_unchecked_with_recovery(
        &self,
        arg: &Arg,
        recovery: &mut RecoveryScope<'_>,
    ) {
        self.notify_selection(arg, None, recovery);
    }

    pub(crate) fn notify_unchecked_with_recovery_before(
        &self,
        arg: &Arg,
        recovery: &mut RecoveryScope<'_>,
        before: impl FnOnce(),
    ) {
        // The observer may add, withdraw or dispose listeners, and the round
        // keeps what it withdraws in its custody until the round ends: that
        // custody is the storage's, so the observer's round makes it.
        Self::deliver(self.listeners(), arg, None, recovery, Some(before), None);
    }

    /// Deliver previously admitted membership, skipping removed subscriptions.
    #[doc(hidden)]
    pub fn notify_selected_with_recovery(
        &self,
        arg: &Arg,
        ids: &[ListenerId],
        recovery: &mut RecoveryScope<'_>,
    ) {
        if !self.check_disposed() {
            self.notify_selection(arg, Some(ids), recovery);
        }
    }

    /// A round without an observer: a channel without storage has no
    /// listener, so it has nothing to deliver.
    fn notify_selection(
        &self,
        arg: &Arg,
        ids: Option<&[ListenerId]>,
        recovery: &mut RecoveryScope<'_>,
    ) {
        if let Some(storage) = self.shared() {
            Self::deliver(storage, arg, ids, recovery, None::<fn()>, None);
        }
    }

    pub(super) fn deliver(
        storage: &ListenerStorage<Arg>,
        arg: &Arg,
        ids: Option<&[ListenerId]>,
        recovery: &mut RecoveryScope<'_>,
        before: Option<impl FnOnce()>,
        watch: Option<&dyn Fn(&RecoveryScope<'_>)>,
    ) {
        if before.is_none() && storage.entries.borrow().is_empty() {
            if storage.failed.get() {
                recovery.inherit_failure();
            }
            return;
        }
        let watch = |recovery: &RecoveryScope<'_>| {
            if let Some(watch) = watch {
                watch(recovery);
            }
        };
        recovery.with_failure_latch(&storage.failed, |recovery| {
            storage.delivery_depth.set(
                storage
                    .delivery_depth
                    .get()
                    .checked_add(1)
                    .expect("BUG: notification deliveries nest past u32::MAX"),
            );
            // Stack-allocate the snapshot for the common case (1-4 listeners);
            // ≥5 spills to the heap. `SmallVec` over `tinyvec::ArrayVec`
            // deliberately: the callbacks are `Rc<dyn Fn(..)>`, which does not
            // implement `Default`, and `tinyvec` requires `T: Default`.
            let mut snapshot: smallvec::SmallVec<[(ListenerId, NotificationCallback<Arg>); 4]> =
                storage
                    .entries
                    .borrow()
                    .iter()
                    .filter(|(id, _)| ids.is_none_or(|ids| ids.binary_search(id).is_ok()))
                    .map(|(id, cb)| (id, cb.share()))
                    .collect();
            // Membership and capture custody precede optional observer reentry.
            // An observer failure joins the same round, preserving the tail.
            let withdrawals_at_start = storage.withdrawals.get();
            if let Some(before) = before {
                recovery.run(before);
            }
            for (id, callback) in &snapshot {
                // Skip a listener individually removed mid-notify (by an earlier
                // callback), and skip the tail once the channel is disposed.
                if storage.is_disposed.get()
                    || ((storage.withdrawals.get() != withdrawals_at_start
                        || withdrawals_at_start == u32::MAX)
                        && !storage.entries.borrow().contains(*id))
                {
                    continue;
                }
                if let Err(caught) = crate::panic::catch(|| {
                    watch(recovery);
                    callback.invoke(arg, recovery);
                }) {
                    let failure_text = caught
                        .text()
                        .unwrap_or("<non-string panic payload>")
                        .to_owned();
                    // Own the failure before diagnostics or nested retirement.
                    recovery.capture(caught);
                    recovery.run(|| {
                        tracing::error!(
                            target: "flui.notifier",
                            listener_id = ?id,
                            panic_payload = failure_text,
                            "Notifier listener panicked; continuing with remaining listeners"
                        );
                    });
                }
            }
            // Retire the snapshot's shares one at a time, each under the round's
            // containment: a destructor panic is a competing failure (ADR-0281).
            // Non-unique shares only decrement the `Rc` count and cannot run user
            // destructors, so they skip containment and `watch`.
            snapshot.reverse();
            while let Some((_, callback)) = snapshot.pop() {
                if callback.is_unique() {
                    watch(recovery);
                    recovery.retire_callout_capture(callback);
                } else {
                    drop(callback);
                }
            }
            drop(snapshot);
            if storage.delivery_depth.get() == 1 {
                loop {
                    let Some((mut retired, deferred)) = storage.take_retiring() else {
                        break;
                    };
                    retired.sort_unstable_by_key(|(id, _)| *id);
                    for (_, callback) in retired {
                        watch(recovery);
                        recovery.retire_callout_capture(callback);
                    }
                    for capture in deferred {
                        watch(recovery);
                        recovery.retire_callout_capture(capture);
                    }
                }
                storage.failed.set(false);
            }
            storage.delivery_depth.set(storage.delivery_depth.get() - 1);
        });
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::notifier::Subscription;

    #[test]
    fn panicking_listener_does_not_abort_rest() {
        let n: Notifier<()> = Notifier::new();
        let ran = Rc::new(AtomicUsize::new(0));
        let _failing = n.subscribe(Rc::new(|&()| panic!("boom")));
        let r = Rc::clone(&ran);
        let _counting = n.subscribe(Rc::new(move |&()| {
            r.fetch_add(1, Ordering::SeqCst);
        }));
        let failure = crate::panic::catch(|| n.notify(&()))
            .expect_err("first listener failure propagates after the tail");
        assert_eq!(failure.text(), Some("boom"));
        assert_eq!(ran.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn removed_during_notify_is_skipped() {
        let n: Notifier<()> = Notifier::new();
        let fired_b = Rc::new(AtomicUsize::new(0));
        let held_b = Rc::new(RefCell::new(None::<Subscription>));
        let detach_b = Rc::clone(&held_b);
        let a = n.subscribe(Rc::new(move |&()| {
            let taken = detach_b.borrow_mut().take();
            if let Some(subscription) = taken {
                subscription.detach();
            }
        }));
        let fb = Rc::clone(&fired_b);
        let b = n.subscribe(Rc::new(move |&()| {
            fb.fetch_add(1, Ordering::SeqCst);
        }));
        let _none = held_b.borrow_mut().replace(b);
        n.notify(&());
        assert_eq!(fired_b.load(Ordering::SeqCst), 0);
        drop(a);
        assert!(n.is_empty(), "both listeners detached");
    }

    /// Withdrawing leaves no listener behind and none out of order, across
    /// the points where the list drops its empty slots.
    #[test]
    fn withdrawals_keep_the_rest_in_registration_order() {
        let n: Notifier<()> = Notifier::new();
        let fired = Rc::new(RefCell::new(Vec::<usize>::new()));
        let mut subscriptions: Vec<Option<Subscription>> = (0..64_usize)
            .map(|index| {
                let fired = Rc::clone(&fired);
                Some(n.subscribe(Rc::new(move |&()| fired.borrow_mut().push(index))))
            })
            .collect();
        let mut expected: Vec<usize> = (0..64).collect();
        // Oldest first, then every third of the rest, then the newest.
        let order = (0..20_usize)
            .chain((20..60).step_by(3))
            .chain((60..64).rev());
        for index in order {
            if let Some(subscription) = subscriptions[index].take() {
                subscription.detach();
            }
            expected.retain(|kept| *kept != index);
            assert_eq!(n.len(), expected.len());
            fired.borrow_mut().clear();
            n.notify(&());
            assert_eq!(*fired.borrow(), expected);
            assert_eq!(n.listener_ids().len(), expected.len());
        }
        let late = Rc::clone(&fired);
        let _late = n.subscribe(Rc::new(move |&()| late.borrow_mut().push(usize::MAX)));
        fired.borrow_mut().clear();
        n.notify(&());
        assert_eq!(fired.borrow().last(), Some(&usize::MAX));
    }
}
