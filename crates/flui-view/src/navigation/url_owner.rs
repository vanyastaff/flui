//! A presentation's one URL-owner slot, which its outermost `Router` registers
//! into (ADR-0330 §5).

use std::cell::{Cell, RefCell};
use std::fmt;
use std::num::NonZeroU64;
use std::rc::{Rc, Weak};

use flui_foundation::IdMint;

use super::{NavigationIntent, NavigationOp, NavigationRefused, RoutePath, UrlOwner};

/// Live predictive-back gesture phase forwarded from the runtime to the
/// presentation's Back root (ADR-0547).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PredictiveBackEvent {
    /// A platform predictive-back swipe began.
    Started,
    /// Normalized swipe progress in `0.0..=1.0`.
    Progressed(f32),
    /// The user released past the commit threshold to pop the route.
    Committed,
    /// The user cancelled the swipe; the route animates back to full coverage.
    Cancelled,
}

/// A presentation's URL-owner slot. The runtime makes one per presentation
/// and installs it among the presentation's capabilities, which a lifecycle
/// hook reads with `LifecycleContext::url_owner`; the
/// outermost `Router` registers itself into it, and the runtime's
/// `navigate` reaches that Router through it.
///
/// The slot holds its owners weakly, so it keeps no Router alive. When two
/// Routers register (siblings, neither nested in the other), the first that
/// is still mounted owns the URL, and the next takes over when it leaves.
///
/// A URL the platform opens before the presentation's first frame (a cold
/// start) finds no Router yet: the slot keeps its location as the initial
/// one, which the Router that registers first opens with instead of its own,
/// as Flutter's `defaultRouteName` gives the first route. The first frame
/// that builds a tree ends the cold start, and an initial location no Router
/// took then is dropped, so a Router mounted later never opens on an old link.
#[derive(Clone, Default)]
pub struct UrlOwnerSlot(Rc<SlotInner>);

/// What the slot warns when a URL from the cold start is dropped untaken.
const DROPPED_COLD_URL: &str =
    "a URL opened before the first frame found no Router to open it, and is dropped";

#[derive(Default)]
struct SlotInner {
    /// Registrations, oldest first.
    owners: RefCell<Vec<Weak<dyn UrlOwner>>>,
    /// Back roots, oldest first; only the oldest still alive answers.
    back_roots: RefCell<Vec<(NonZeroU64, Weak<dyn BackParticipant>)>>,
    /// Distinct identities for registered Back roots so an in-flight gesture
    /// stays bound to the root that accepted its `Started` event.
    back_root_ids: IdMint<NonZeroU64>,
    /// The location a URL opened during the cold start, for the first Router
    /// that registers.
    initial: RefCell<Option<RoutePath>>,
    /// Whether the presentation's first frame with a tree has run, ending the
    /// cold start.
    warm: Cell<bool>,
}

/// A presentation's Back root: the route stack every system Back, Back key
/// and `NavigationOp::Pop` descends from (ADR-0443 §3): the navigator built
/// under no page, such as the one of the `Router` that owns the URL or the
/// home navigator of a `WidgetsApp`; every other stack is reached through
/// the root's descent, never through the slot.
pub trait BackParticipant: 'static {
    /// Whether a Back now would pop a page or be refused by a scope
    /// somewhere along the descent, rather than leave the application.
    #[must_use]
    fn handles_back(&self) -> bool;

    /// Take a system Back: descend to the stack that takes it and pop there,
    /// returning `true` when a page popped or a scope refused.
    fn pop_back(&self) -> bool;

    /// Drive a live predictive-back gesture update on the innermost poppable
    /// transition route (ADR-0547). Returns `true` when handled (so `Committed`
    /// does not fall back to a second pop).
    fn predictive_back(&self, _event: PredictiveBackEvent) -> bool {
        false
    }
}

impl Drop for SlotInner {
    /// A presentation that closes during its cold start drops the URL it
    /// held with the warning the end of the cold start gives.
    fn drop(&mut self) {
        if let Some(path) = self.initial.get_mut().take() {
            tracing::warn!(
                %path,
                DROPPED_COLD_URL
            );
        }
    }
}

impl UrlOwnerSlot {
    /// An empty slot, in its cold start.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Open `path`, the location of a URL the platform opened: its owner
    /// applies it as a [`NavigationOp::Go`], and during the cold start, with
    /// no owner registered yet, it becomes the initial location of the first
    /// Router that registers. A second URL in the cold start replaces the
    /// first, as a later link does in a running application.
    ///
    /// # Errors
    ///
    /// [`NavigationRefused::NoUrlOwner`] after the cold start when no owner
    /// is registered, and whatever the owner refuses with.
    pub fn open_at(&self, path: RoutePath) -> Result<(), NavigationRefused> {
        let owner = self.0.owners.borrow().iter().find_map(Weak::upgrade);
        if let Some(owner) = owner {
            return owner.navigate(NavigationIntent::new(NavigationOp::Go(path)));
        }
        if self.0.warm.get() {
            return Err(NavigationRefused::NoUrlOwner);
        }
        // A replaced `RoutePath` runs no user code as it drops.
        let replaced = self.0.initial.replace(Some(path));
        drop(replaced);
        Ok(())
    }

    /// The initial location a URL opened during the cold start, taken by the
    /// Router about to register as the first owner; `None` when an owner is
    /// registered already, so a sibling Router does not open on it.
    #[must_use]
    pub fn take_initial(&self) -> Option<RoutePath> {
        let owned = self
            .0
            .owners
            .borrow()
            .iter()
            .any(|registered| registered.strong_count() > 0);
        if owned {
            return None;
        }
        self.0.initial.take()
    }

    /// Whether the cold start is over.
    #[must_use]
    pub fn is_warm(&self) -> bool {
        self.0.warm.get()
    }

    /// End the cold start: the runtime calls this after the presentation's
    /// first frame that built a tree. An initial location no Router took is
    /// dropped with a warning.
    pub fn end_cold_start(&self) {
        if self.0.warm.replace(true) {
            return;
        }
        if let Some(path) = self.0.initial.take() {
            tracing::warn!(
                %path,
                DROPPED_COLD_URL
            );
        }
    }

    /// Register `owner`. It owns the URL while it is the oldest registration
    /// still alive, and leaves the slot when the returned registration drops.
    #[must_use = "the owner leaves the slot when the registration drops"]
    pub fn register(&self, owner: &Rc<dyn UrlOwner>) -> UrlOwnerRegistration {
        let others = {
            let mut owners = self.0.owners.borrow_mut();
            owners.retain(|registered| registered.strong_count() > 0);
            let others = owners.len();
            owners.push(Rc::downgrade(owner));
            others
        };
        if others > 0 {
            tracing::warn!(
                "two Routers that are not nested claim one presentation's URL; the first \
                 mounted owns it, and the next takes over when it leaves"
            );
        }
        UrlOwnerRegistration {
            slot: Rc::downgrade(&self.0),
            owner: Rc::downgrade(owner),
        }
    }

    /// Register `root` as the presentation's Back root, owned by the returned
    /// registration; the slot holds it weakly. The oldest root still
    /// alive answers [`handles_back`](Self::handles_back) and
    /// [`pop_back`](Self::pop_back); a second one is warned of and waits
    /// until the first leaves, as a second URL owner does.
    #[must_use = "the root leaves the slot when the registration drops"]
    pub fn register_back_root(&self, root: Rc<dyn BackParticipant>) -> BackRootRegistration {
        let id = self
            .0
            .back_root_ids
            .next()
            .expect("BUG: BackRoot registration id space exhausted");
        let others = {
            let mut roots = self.0.back_roots.borrow_mut();
            roots.retain(|(_, registered)| registered.strong_count() > 0);
            let others = roots.len();
            roots.push((id, Rc::downgrade(&root)));
            others
        };
        if others > 0 {
            tracing::warn!(
                "two Back roots claim one presentation; the first mounted takes every Back, and \
                 the next takes over when it leaves"
            );
        }
        BackRootRegistration {
            slot: Rc::downgrade(&self.0),
            id,
            root,
        }
    }

    /// The Back root that answers: the oldest registration still alive.
    fn back_root(&self) -> Option<(NonZeroU64, Rc<dyn BackParticipant>)> {
        self.0
            .back_roots
            .borrow()
            .iter()
            .find_map(|(id, weak)| weak.upgrade().map(|root| (*id, root)))
    }

    /// Identity of the currently active Back root, or `None` when none is
    /// registered.
    #[must_use]
    pub fn active_back_root_id(&self) -> Option<NonZeroU64> {
        self.0
            .back_roots
            .borrow()
            .iter()
            .find(|(_, weak)| weak.strong_count() > 0)
            .map(|(id, _)| *id)
    }

    /// Whether a Back root is registered: without one, `pop_back` answers
    /// `false` and a Back that starts in the tree descends on its own.
    #[must_use]
    pub fn has_back_root(&self) -> bool {
        self.active_back_root_id().is_some()
    }

    /// Whether a system Back now would pop a page or be refused by a scope,
    /// rather than leave the application to the platform shell.
    #[must_use]
    pub fn handles_back(&self) -> bool {
        // The root runs with the slot released, so it may register or leave.
        self.back_root()
            .is_some_and(|(_, root)| root.handles_back())
    }

    /// The current route path reported by the presentation's URL owner, if
    /// one is mounted.
    #[must_use]
    pub fn location(&self) -> Option<RoutePath> {
        let owner = self.0.owners.borrow().iter().find_map(Weak::upgrade)?;
        owner.location()
    }

    /// The active flat route stack reported by the presentation's URL owner,
    /// bottom to top (ADR-0546). Empty when no owner is mounted or it is vacant.
    #[must_use]
    pub fn stack(&self) -> Vec<RoutePath> {
        let Some(owner) = self.0.owners.borrow().iter().find_map(Weak::upgrade) else {
            return Vec::new();
        };
        owner.stack()
    }

    /// Take a system Back that no widget took first: the Back root descends
    /// to the stack that takes it (ADR-0443 §3). `false` when no root is
    /// registered or nothing along the descent can pop, so the platform
    /// shell handles it.
    pub fn pop_back(&self) -> bool {
        self.back_root().is_some_and(|(_, root)| root.pop_back())
    }

    /// Forward a live predictive-back gesture update only if `id` is still the
    /// active Back root of this presentation. Returns `None` if `id` unmounted
    /// or is not the active Back root.
    pub fn predictive_back_for(&self, id: NonZeroU64, event: PredictiveBackEvent) -> Option<bool> {
        let (active_id, root) = self.back_root()?;
        (active_id == id).then(|| root.predictive_back(event))
    }

    /// Hand `intent` to the URL owner. Its owner runs with the slot released,
    /// so it may register, leave or navigate again.
    ///
    /// # Errors
    ///
    /// [`NavigationRefused::NoUrlOwner`] when no owner is registered, and
    /// whatever the owner refuses with.
    pub fn navigate(&self, intent: NavigationIntent) -> Result<(), NavigationRefused> {
        let owner = self.0.owners.borrow().iter().find_map(Weak::upgrade);
        let Some(owner) = owner else {
            return Err(NavigationRefused::NoUrlOwner);
        };
        owner.navigate(intent)
    }

    /// Whether `self` and `other` are one slot.
    #[must_use]
    pub fn is_same(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl fmt::Debug for UrlOwnerSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let owners = self
            .0
            .owners
            .try_borrow()
            .map(|owners| owners.iter().filter(|o| o.strong_count() > 0).count());
        f.debug_struct("UrlOwnerSlot")
            .field("owners", &owners.ok())
            .field("warm", &self.0.warm.get())
            .finish()
    }
}

/// An owner's place in a [`UrlOwnerSlot`]; dropping it takes the owner out.
/// It removes only its own registration, so a Router that leaves after
/// another took the slot clears nothing of the other's.
pub struct UrlOwnerRegistration {
    slot: Weak<SlotInner>,
    owner: Weak<dyn UrlOwner>,
}

impl UrlOwnerRegistration {
    /// Whether this registration is in `slot`.
    #[must_use]
    pub fn is_in(&self, slot: &UrlOwnerSlot) -> bool {
        std::ptr::eq(self.slot.as_ptr(), Rc::as_ptr(&slot.0))
    }
}

impl Drop for UrlOwnerRegistration {
    fn drop(&mut self) {
        let Some(slot) = self.slot.upgrade() else {
            return;
        };
        // Dropping a `Weak` runs no destructor of the owner, so the slot's
        // borrow covers no user code.
        let removed = {
            let mut owners = slot.owners.borrow_mut();
            let at = owners
                .iter()
                .position(|registered| Weak::ptr_eq(registered, &self.owner));
            at.map(|at| owners.remove(at))
        };
        drop(removed);
    }
}

impl fmt::Debug for UrlOwnerRegistration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UrlOwnerRegistration")
            .field("owner_alive", &(self.owner.strong_count() > 0))
            .finish_non_exhaustive()
    }
}

/// A Back root's place in a [`UrlOwnerSlot`]; dropping it removes only that
/// registration.
pub struct BackRootRegistration {
    slot: Weak<SlotInner>,
    id: NonZeroU64,
    /// The registration keeps the root alive.
    root: Rc<dyn BackParticipant>,
}

impl BackRootRegistration {
    /// Whether this registration is in `slot`.
    #[must_use]
    pub fn is_in(&self, slot: &UrlOwnerSlot) -> bool {
        std::ptr::eq(self.slot.as_ptr(), Rc::as_ptr(&slot.0))
    }
}

impl Drop for BackRootRegistration {
    fn drop(&mut self) {
        let Some(slot) = self.slot.upgrade() else {
            return;
        };
        // Dropping a `Weak` runs no destructor of the root, so the slot's
        // borrow covers no user code.
        let removed = {
            let mut roots = slot.back_roots.borrow_mut();
            let at = roots.iter().position(|(registered_id, registered)| {
                *registered_id == self.id
                    && std::ptr::addr_eq(registered.as_ptr(), Rc::as_ptr(&self.root))
            });
            at.map(|at| roots.remove(at))
        };
        drop(removed);
    }
}

impl fmt::Debug for BackRootRegistration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BackRootRegistration")
            .field("registered", &self.slot.strong_count())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::{BackParticipant, PredictiveBackEvent, UrlOwnerSlot};

    struct RecordingBackRoot {
        events: RefCell<Vec<PredictiveBackEvent>>,
        answer: bool,
    }

    impl RecordingBackRoot {
        fn new(answer: bool) -> Rc<Self> {
            Rc::new(Self {
                events: RefCell::new(Vec::new()),
                answer,
            })
        }
    }

    impl BackParticipant for RecordingBackRoot {
        fn handles_back(&self) -> bool {
            true
        }

        fn pop_back(&self) -> bool {
            true
        }

        fn predictive_back(&self, event: PredictiveBackEvent) -> bool {
            self.events.borrow_mut().push(event);
            self.answer
        }
    }

    #[test]
    fn predictive_back_for_binds_to_registered_id_and_drop_removes_exact_registration() {
        let slot = UrlOwnerSlot::new();
        assert_eq!(slot.active_back_root_id(), None);

        let root_a = RecordingBackRoot::new(true);
        let root_b = RecordingBackRoot::new(true);
        let reg_a1 = slot.register_back_root(Rc::clone(&root_a) as Rc<dyn BackParticipant>);
        let id_a1 = slot.active_back_root_id().expect("first root id");

        // Second registration sharing the exact same `Rc` pointer (`root_a`) plus a
        // third registration (`root_b`).
        let reg_a2 = slot.register_back_root(Rc::clone(&root_a) as Rc<dyn BackParticipant>);
        let reg_b = slot.register_back_root(Rc::clone(&root_b) as Rc<dyn BackParticipant>);
        assert_eq!(
            slot.active_back_root_id(),
            Some(id_a1),
            "oldest registration stays active"
        );
        assert_eq!(
            slot.predictive_back_for(id_a1, PredictiveBackEvent::Started),
            Some(true)
        );
        assert_eq!(
            root_a.events.borrow().as_slice(),
            &[PredictiveBackEvent::Started]
        );

        // Dropping `reg_a2` (same `Rc` pointer, different `id`) must remove ONLY
        // `reg_a2`, leaving `reg_a1` (`id_a1`) active.
        drop(reg_a2);
        assert_eq!(slot.active_back_root_id(), Some(id_a1));
        assert_eq!(
            slot.predictive_back_for(id_a1, PredictiveBackEvent::Progressed(0.5)),
            Some(true)
        );

        // Dropping `reg_a1` promotes `reg_b` with a distinct `id_b`, so `id_a1`
        // is rejected with `None` and `root_b` receives zero stale events.
        drop(reg_a1);
        let id_b = slot.active_back_root_id().expect("promoted root B id");
        assert_ne!(id_a1, id_b);
        assert_eq!(
            slot.predictive_back_for(id_a1, PredictiveBackEvent::Committed),
            None
        );
        assert!(root_b.events.borrow().is_empty());

        assert_eq!(
            slot.predictive_back_for(id_b, PredictiveBackEvent::Started),
            Some(true)
        );
        assert_eq!(
            root_b.events.borrow().as_slice(),
            &[PredictiveBackEvent::Started]
        );
        drop(reg_b);
        assert_eq!(slot.active_back_root_id(), None);
    }
}
