//! Owner-thread scoped handle that `GlobalKey::current_element` /
//! `GlobalKey::with_current_state` read from to resolve a key hash back
//! to the live element + state.
//!
//! # Why this shape
//!
//! The global-key registry lives in the active `BuildOwner`. Element lifecycle
//! paths cannot reach it through a mutable backreference from the element to
//! its owner (the borrow-checker forbids that mutable aliasing), so FLUI
//! introduced [`ElementOwner`](crate::ElementOwner)
//! as the split-borrow handle used DURING `mount`/`unmount`. That handle
//! is fine for register/unregister at the lifecycle boundary, but it
//! does NOT solve the OTHER side of the registry: external callers
//! (`GlobalKey::current_element`, `with_current_state`) need to look up
//! a key hash WITHOUT having an owner reference in scope.
//!
//! # Decoupling shape
//!
//! The registry handle is a pair of type-erased closures rather than
//! direct `Rc<RefCell<ElementTree>>` / `Rc<RefCell<BuildOwner>>` field
//! references. That keeps the framework's storage layout free —
//! `WidgetsBinding` continues to own its `BuildOwner` and `ElementTree`
//! inline — and the
//! registry captures one binding's owner state. The active handle is selected
//! by the [`UiRuntime`](../../../flui-runtime/src/ui_runtime/mod.rs) entry scope.
//!
//! Activation is thread-local and stack-shaped. Nested UI runtime entry restores
//! the previous handle, including during panic unwinding. A lookup clones the
//! active handle and releases the TLS `RefCell` borrow before invoking either
//! framework or user code.
//!
//! # Re-entrancy
//!
//! A binding holds its own state lock for the whole of a frame, an attach, a
//! detach and a layout-builder build, and runs user code (build, lifecycle
//! hooks, dispose) inside it. A lookup made from that code must not wait on
//! that lock: it would wait on its own thread forever. So a member's closures
//! never block. A member whose lock is already held reports [`RegistryBusy`],
//! the composite moves on to its next member, and only when no member
//! answered does the busy report reach `GlobalKey`, which returns it as
//! `KeyLookup::RegistryBusy` (`with_current_state` folds it into `None`).
//! Bindings are `!Send`, so a held lock can only mean re-entry on the owner
//! thread, never a race with another thread.

use rustc_hash::FxHashMap;
use std::{cell::RefCell, mem::ManuallyDrop, rc::Rc};

use crate::view::ElementBase;
use flui_foundation::{ElementId, ViewKey};

/// Snapshot of the framework's global-key lookup surface that
/// `GlobalKey::current_element` / `with_current_state` consult.
///
/// Held by one [`WidgetsBinding`](crate::binding::WidgetsBinding) and activated only
/// while its owning UI runtime is entered.
///
/// The struct is `Clone` so internal copies stay cheap — both
/// invariants funnel through the same `Rc`-shared closure pair.
#[derive(Clone)]
pub(crate) struct GlobalKeyRegistryHandle {
    inner: Rc<GlobalKeyRegistryInner>,
}

/// A registry member could not be read because its owner is inside a frame,
/// attach, detach or layout-builder build on this same thread (see the
/// module's "Re-entrancy" section).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RegistryBusy;

/// Lookup closure type — resolve a `GlobalKey` back to an `ElementId`.
/// Returns `Ok(None)` when no element with that key is currently mounted,
/// and `Err(RegistryBusy)` when the member cannot be read without blocking.
///
/// Takes the key itself, not its hash: the registries behind this closure
/// index by `ViewKey::key_hash` but decide by `ViewKey::key_eq`, so passing
/// only a hash would make two distinct keys that collide indistinguishable
/// at exactly the boundary a caller reaches through `GlobalKey::current_*`.
type LookupFn = dyn Fn(&dyn ViewKey) -> Result<Option<ElementId>, RegistryBusy>;

/// Visit closure type — call the inner `FnMut` once with the
/// `&dyn ElementBase` at the given id, or report `Err(RegistryBusy)` without
/// calling it. Type-erased here because trait objects can't carry per-call
/// generics; the result-extraction shim for
/// [`GlobalKeyRegistryHandle::with_element`]'s generic `R` return lives in
/// the inner `FnMut`.
type VisitFn = dyn Fn(ElementId, &mut dyn FnMut(&dyn ElementBase)) -> Result<(), RegistryBusy>;

struct GlobalKeyRegistryInner {
    lookup: Box<LookupFn>,
    visit: Box<VisitFn>,
}

impl std::fmt::Debug for GlobalKeyRegistryHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GlobalKeyRegistryHandle").finish()
    }
}

impl GlobalKeyRegistryHandle {
    /// Build a handle from two closures.
    ///
    /// `lookup` resolves a key to `Option<ElementId>`. `visit` calls
    /// the inner `FnMut` once with the `&dyn ElementBase` at the given
    /// id; if no element exists at the id, the inner `FnMut` is simply
    /// not called and `with_element` returns `Ok(None)`. Either closure
    /// returns `Err(RegistryBusy)` instead of blocking on a lock its own
    /// thread already holds.
    pub(crate) fn new<L, V>(lookup: L, visit: V) -> Self
    where
        L: Fn(&dyn ViewKey) -> Result<Option<ElementId>, RegistryBusy> + 'static,
        V: Fn(ElementId, &mut dyn FnMut(&dyn ElementBase)) -> Result<(), RegistryBusy> + 'static,
    {
        Self {
            inner: Rc::new(GlobalKeyRegistryInner {
                lookup: Box::new(lookup),
                visit: Box::new(visit),
            }),
        }
    }

    /// Resolve a `GlobalKey` back to the `ElementId` currently holding it.
    ///
    /// # Errors
    ///
    /// [`RegistryBusy`] when the owning binding's lock is held by this thread.
    pub(crate) fn lookup_element(
        &self,
        key: &dyn ViewKey,
    ) -> Result<Option<ElementId>, RegistryBusy> {
        (self.inner.lookup)(key)
    }

    /// Apply `f` to the `&dyn ElementBase` at the given id, returning
    /// the closure's result. Returns `Ok(None)` when the id is no longer
    /// present in the tree.
    ///
    /// # Errors
    ///
    /// [`RegistryBusy`] when the owning binding's lock is held by this thread;
    /// `f` is not called.
    pub(crate) fn with_element<R>(
        &self,
        id: ElementId,
        f: impl FnOnce(&dyn ElementBase) -> R,
    ) -> Result<Option<R>, RegistryBusy> {
        let mut result = None;
        let mut f_opt = Some(f);
        (self.inner.visit)(id, &mut |elem: &dyn ElementBase| {
            if let Some(f) = f_opt.take() {
                result = Some(f(elem));
            }
        })?;
        Ok(result)
    }
}

/// Build one composite handle spanning `members`, consulted in the given
/// order (ADR-0043 §1's UI runtime composite, over per-presentation
/// `WidgetsBinding` registries).
///
/// `GlobalKeyScope`'s uniqueness invariant guarantees at most one member ever
/// answers a given key, so `lookup` trying each member in turn and
/// returning the first hit is exact, not a heuristic. `with_element` cannot
/// re-derive that same answer from an `ElementId` alone (two members' trees
/// may validly reuse the same raw id for unrelated elements), so `lookup`
/// additionally remembers, per id, which member resolved it; `with_element`
/// routes a remembered id exclusively to that member and only falls back to a
/// try-in-order scan for an id nothing has looked up yet (no production caller
/// does this today, since `GlobalKey::with_current_state` always calls
/// `current_element` first, so the fallback keeps direct composite visits
/// well-defined). Once an id was resolved to a member, a later unmount in that
/// member returns `Ok(None)` without scanning the others, so a sibling
/// presentation that reuses the same raw id is never reached.
///
/// A busy member (see the module's "Re-entrancy" section) is a miss for that
/// member only: the others are still tried, so a key held by a sibling
/// presentation resolves while this presentation's own frame is running. The
/// composite reports busy only when no member answered and at least one was
/// busy. A visit routed by the cache to a busy member reports busy at once
/// rather than scanning the others, which could reach an unrelated element
/// that reuses the same raw id.
pub(crate) fn build_composite(members: Vec<GlobalKeyRegistryHandle>) -> GlobalKeyRegistryHandle {
    let resolved_by: Rc<RefCell<FxHashMap<ElementId, usize>>> =
        Rc::new(RefCell::new(FxHashMap::default()));
    let lookup_members = members.clone();
    let lookup_cache = Rc::clone(&resolved_by);
    let visit_members = members;

    GlobalKeyRegistryHandle::new(
        move |key| {
            let mut busy = false;
            for (index, member) in lookup_members.iter().enumerate() {
                match member.lookup_element(key) {
                    Ok(Some(id)) => {
                        lookup_cache.borrow_mut().insert(id, index);
                        return Ok(Some(id));
                    }
                    Ok(None) => {}
                    Err(RegistryBusy) => busy = true,
                }
            }
            if busy { Err(RegistryBusy) } else { Ok(None) }
        },
        move |id, f| {
            if let Some(index) = resolved_by.borrow().get(&id).copied() {
                if let Some(member) = visit_members.get(index) {
                    let _ = member.with_element(id, |el| f(el))?;
                }
                return Ok(());
            }
            let mut busy = false;
            for member in &visit_members {
                match member.with_element(id, |el| f(el)) {
                    Ok(Some(())) => return Ok(()),
                    Ok(None) => {}
                    Err(RegistryBusy) => busy = true,
                }
            }
            if busy { Err(RegistryBusy) } else { Ok(()) }
        },
    )
}

type RegistryStack = RefCell<Vec<GlobalKeyRegistryHandle>>;
type DropFreeRegistryStack = ManuallyDrop<RegistryStack>;

// These thread-locals are instantiated inside hot-reloadable cdylibs. A TLS
// destructor owned by such an image can make dlclose defer unmapping it, so a
// same-path reload silently serves stale code. ManuallyDrop prevents destructor
// registration; the scoped activation remains
// responsible for returning the payloads to their empty quiescent states.
const _: () = assert!(!std::mem::needs_drop::<DropFreeRegistryStack>());

thread_local! {
    /// Active registry stack for this owner thread. A stack, rather than a
    /// replaceable singleton, makes nested UI runtime entry restore correctly.
    ///
    /// `ManuallyDrop` is required because this module can be instantiated in a
    /// hot-reload cdylib: every `RegistryActivation` pops what it pushed, and a
    /// test activation frees the buffer it leaves empty.
    #[cfg_attr(
        target_os = "android",
        allow(
            clippy::missing_const_for_thread_local,
            reason = "Rust 1.99's Android OS TLS macro can misreport this explicit const initializer on cross hosts"
        )
    )]
    static REGISTRY_STACK: DropFreeRegistryStack = const {
        ManuallyDrop::new(RefCell::new(Vec::new()))
    };
}

/// RAII activation token. Crate-private so only the binding's scoped entry
/// and the `testing` kit can manipulate the ambient registry.
pub(crate) struct RegistryActivation {
    expected: GlobalKeyRegistryHandle,
    /// Free the stack's buffer when this activation leaves it empty. The stack
    /// is `ManuallyDrop`, so a buffer still held when its thread ends is never
    /// freed: a test thread releases it, while the binding's entry keeps it so
    /// that entering a runtime allocates nothing once warm.
    release_empty_buffer: bool,
}

impl Drop for RegistryActivation {
    fn drop(&mut self) {
        REGISTRY_STACK.with(|stack| {
            let mut stack = stack.borrow_mut();
            let Some(popped) = stack.pop() else {
                tracing::error!("GlobalKey registry activation stack underflow");
                return;
            };
            if !Rc::ptr_eq(&popped.inner, &self.expected.inner) {
                // Never panic from Drop: a second panic during user-code unwind
                // aborts the process. Preserve the unexpected top for diagnosis.
                stack.push(popped);
                tracing::error!("GlobalKey registry scopes dropped out of order");
                return;
            }
            if self.release_empty_buffer && stack.is_empty() {
                *stack = Vec::new();
            }
        });
    }
}

fn push_registry(
    handle: GlobalKeyRegistryHandle,
    release_empty_buffer: bool,
) -> RegistryActivation {
    REGISTRY_STACK.with(|stack| stack.borrow_mut().push(handle.clone()));
    RegistryActivation {
        expected: handle,
        release_empty_buffer,
    }
}

/// Activate `handle` until the returned token drops, for a test thread: the
/// stack's buffer is freed once the token leaves it empty.
#[cfg(any(test, feature = "testing"))]
pub(crate) fn activate_registry(handle: GlobalKeyRegistryHandle) -> RegistryActivation {
    push_registry(handle, true)
}

/// Activate `handle` for the dynamic extent of `f`.
pub(crate) fn with_active_registry<R>(
    handle: &GlobalKeyRegistryHandle,
    f: impl FnOnce() -> R,
) -> R {
    let _activation = push_registry(handle.clone(), false);
    f()
}

/// Run `f` against the registry activated innermost on this thread, returning
/// the closure's result. Returns `None` when no registry is active (the
/// quiescent state, e.g. unit tests that bypass the binding).
pub(crate) fn with_registry<R>(f: impl FnOnce(&GlobalKeyRegistryHandle) -> R) -> Option<R> {
    let handle = REGISTRY_STACK.with(|stack| stack.borrow().last().cloned());
    handle.as_ref().map(f)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use super::{GlobalKeyRegistryHandle, build_composite};
    use crate::owner::BuildOwner;
    use crate::tree::ElementTree;
    use crate::view::{BoxedView, StatelessView, View};
    use crate::{BuildContext, GlobalKey, IntoView};

    #[derive(Clone, StatelessView)]
    struct KeyedLeaf {
        #[view(key)]
        key: GlobalKey<()>,
    }

    impl StatelessView for KeyedLeaf {
        fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
            self.clone()
        }
    }

    #[derive(Clone)]
    struct PlainLeaf;

    impl StatelessView for PlainLeaf {
        fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
            Self
        }
    }

    impl View for PlainLeaf {
        fn create_element(self: Rc<Self>) -> crate::element::ElementKind {
            crate::element::ElementKind::stateless(self)
        }
    }

    #[test]
    fn composite_does_not_fall_through_to_another_member_after_a_cached_element_unmounts() {
        let key = GlobalKey::<()>::new();
        let first_tree = Rc::new(std::cell::RefCell::new(ElementTree::new()));
        let mut first_owner = BuildOwner::new();
        let first_id = first_tree.borrow_mut().mount_root(
            &BoxedView::new(KeyedLeaf { key: key.clone() }),
            &mut first_owner.element_owner_mut(),
        );

        let second_tree = Rc::new(std::cell::RefCell::new(ElementTree::new()));
        let mut second_owner = BuildOwner::new();
        let second_id = second_tree.borrow_mut().mount_root(
            &BoxedView::new(PlainLeaf),
            &mut second_owner.element_owner_mut(),
        );
        assert_eq!(
            first_id, second_id,
            "two independent trees mint the same initial generational ElementId"
        );

        let first_alive = Rc::new(Cell::new(true));
        let first_alive_lookup = Rc::clone(&first_alive);
        let first_alive_visit = Rc::clone(&first_alive);
        let first_tree_visit = Rc::clone(&first_tree);
        let first_handle = GlobalKeyRegistryHandle::new(
            move |_| Ok(first_alive_lookup.get().then_some(first_id)),
            move |id, f| {
                if first_alive_visit.get()
                    && let Some(node) = first_tree_visit.borrow().get(id)
                {
                    f(node.element());
                }
                Ok(())
            },
        );

        let second_visited = Rc::new(Cell::new(0_usize));
        let second_visited_closure = Rc::clone(&second_visited);
        let second_tree_visit = Rc::clone(&second_tree);
        let second_handle = GlobalKeyRegistryHandle::new(
            move |_| Ok(None),
            move |id, f| {
                if let Some(node) = second_tree_visit.borrow().get(id) {
                    second_visited_closure.set(second_visited_closure.get() + 1);
                    f(node.element());
                }
                Ok(())
            },
        );

        let composite = build_composite(vec![first_handle, second_handle]);
        assert_eq!(composite.lookup_element(&key), Ok(Some(first_id)));
        assert_eq!(composite.with_element(first_id, |_| 1_u32), Ok(Some(1)));
        assert_eq!(second_visited.get(), 0);

        // Once the element in the first presentation unmounts, visiting its stale id must report
        // `Ok(None)` on every call rather than falling through to the second presentation's root
        // sharing the same raw `(slot, generation)` ElementId.
        first_alive.set(false);
        assert_eq!(composite.with_element(first_id, |_| 2_u32), Ok(None));
        assert_eq!(composite.with_element(first_id, |_| 3_u32), Ok(None));
        assert_eq!(second_visited.get(), 0);
    }
}
