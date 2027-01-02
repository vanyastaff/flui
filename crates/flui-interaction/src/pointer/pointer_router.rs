//! Centralized pointer event routing
//!
//! PointerRouter is an owner-local registry for pointer event handlers.
//! Unlike hit testing (spatial routing), PointerRouter allows any handler
//! to receive events for a specific pointer regardless of position.
//!
//! This is useful for:
//! - Gesture recognizers that need to track pointers across the screen
//! - Drag gestures that continue even when pointer leaves the original target
//! - Modal dialogs that capture all pointer events
//!
//! # Example
//!
//! ```rust
//! use flui_interaction::{pointer::{PointerRouter, PointerRouteHandler}, ids::PointerId};
//! use flui_platform::{EventTime, input::pointer::{CancelReason, PointerCancel,
//!     PointerEvent, PointerSource, PointerKind}};
//! use std::{cell::Cell, rc::Rc};
//!
//! let router = PointerRouter::new();
//! let pointer_id = PointerId::try_from(1_u64)?;
//! let pointer = PointerSource::new(pointer_id, PointerKind::Touch);
//! let pointer_event = PointerEvent::Cancel(PointerCancel::new(pointer,
//!     EventTime::from_nanos(10), CancelReason::Platform));
//! let delivered = Rc::new(Cell::new(0));
//! let observed = delivered.clone();
//!
//! // Register a handler for a specific pointer
//! let handler: PointerRouteHandler = Rc::new(move |event| {
//!     assert!(matches!(event, PointerEvent::Cancel(_)));
//!     observed.set(observed.get() + 1);
//! });
//! router.add_route(pointer_id, handler.clone());
//!
//! // Route an event - all registered handlers receive it
//! router.route(&pointer_event);
//! assert_eq!(delivered.get(), 1);
//!
//! // Remove when done
//! assert!(router.remove_route(pointer_id, &handler));
//! router.route(&pointer_event);
//! assert_eq!(delivered.get(), 1);
//! # Ok::<(), std::num::TryFromIntError>(())
//! ```

use crate::containment::keep_first;
use rustc_hash::FxHashMap;
use std::{cell::RefCell, rc::Rc};

use smallvec::SmallVec;

use crate::containment::{FirstPanic, caught};
use crate::{events::PointerEvent, ids::PointerId};

/// Handler for routed pointer events.
///
/// Unlike hit test handlers, these don't return propagation control -
/// all registered handlers always receive the event.
pub type PointerRouteHandler = Rc<dyn Fn(&PointerEvent)>;

/// Global handler that receives all pointer events.
pub type GlobalPointerHandler = Rc<dyn Fn(&PointerEvent)>;

#[derive(Clone)]
struct RouteRegistration {
    id: core::num::NonZeroU64,
    handler: PointerRouteHandler,
}

impl RouteRegistration {
    const fn new(id: core::num::NonZeroU64, handler: PointerRouteHandler) -> Self {
        Self { id, handler }
    }
}

/// Centralized pointer event router.
///
/// Allows handlers to register for pointer events by pointer ID,
/// regardless of spatial position. Events are delivered to all
/// registered handlers for that pointer.
///
/// # Thread affinity
///
/// `PointerRouter` is owner-local under ADR-0027 and ADR-0323: it stores
/// executable callbacks and route registrations in `Rc`/`RefCell` on the owner
/// thread, alongside the owner-local hit-test path and lane tickets.
///
/// The module example demonstrates delivery and
/// removal through the same public router.
pub struct PointerRouter {
    closed: std::cell::Cell<bool>,
    close_mode: crate::close::CloseTombstone,
    next_id: flui_foundation::IdMint<core::num::NonZeroU64>,
    removals: std::cell::Cell<u64>,
    /// Total live registrations across `routes` and `global_handlers`, letting
    /// idle pointer events exit in O(1) without borrowing `RefCell`s.
    registered_count: std::cell::Cell<usize>,
    /// Routes per pointer ID
    routes: RefCell<FxHashMap<PointerId, SmallVec<[RouteRegistration; 2]>>>,

    /// Global handlers (receive all events)
    global_handlers: RefCell<Vec<RouteRegistration>>,

    /// Handlers a close withdrew while a dispatch was in flight, retired when
    /// the owner drains.
    withdrawn: RefCell<Vec<RouteRegistration>>,
}

impl std::fmt::Debug for PointerRouter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let routes = self.routes.borrow();
        let global_count = self.global_handlers.borrow().len();
        f.debug_struct("PointerRouter")
            .field("pointer_count", &routes.len())
            .field("global_handler_count", &global_count)
            .finish_non_exhaustive()
    }
}

impl Default for PointerRouter {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for PointerRouter {
    fn drop(&mut self) {
        // Exclusive ownership lets teardown detach both registries without a
        // dynamic borrow. Retire the complete outgoing set only after both
        // states are empty, with one first-failure fence across them.
        let routes = std::mem::take(self.routes.get_mut());
        let global_handlers = std::mem::take(self.global_handlers.get_mut());
        let withdrawn = std::mem::take(self.withdrawn.get_mut());
        Self::retire_handlers(
            routes
                .into_values()
                .flatten()
                .chain(global_handlers)
                .chain(withdrawn),
        );
    }
}

impl PointerRouter {
    /// Create a new pointer router.
    pub fn new() -> Self {
        Self {
            closed: std::cell::Cell::new(false),
            close_mode: crate::close::CloseTombstone::default(),
            next_id: flui_foundation::IdMint::new(),
            removals: std::cell::Cell::new(0),
            registered_count: std::cell::Cell::new(0),
            routes: RefCell::new(FxHashMap::default()),
            global_handlers: RefCell::new(Vec::new()),
            withdrawn: RefCell::new(Vec::new()),
        }
    }

    fn mint_registration_id(&self) -> core::num::NonZeroU64 {
        self.next_id
            .next()
            .expect("BUG: pointer router registration ID space exhausted")
    }

    fn note_removal(&self) {
        self.removals.set(self.removals.get().saturating_add(1));
    }

    /// Add a route handler for a specific pointer.
    ///
    /// The handler will receive all events for this pointer until removed.
    /// Multiple handlers can be registered for the same pointer.
    ///
    /// Keep another [`Rc`] if the handler must later be removed by identity with
    /// [`Self::remove_route`].
    pub fn add_route(&self, pointer: PointerId, handler: PointerRouteHandler) {
        if self.closed.get() {
            let mut failure = crate::close::ClosePanic::for_rejection(self.close_mode.mode());
            failure.retire(handler);
            failure.finish();
            return;
        }
        let id = self.mint_registration_id();
        self.routes
            .borrow_mut()
            .entry(pointer)
            .or_default()
            .push(RouteRegistration::new(id, handler));
        self.registered_count.set(self.registered_count.get() + 1);

        tracing::trace!(?pointer, "Added pointer route");
    }

    /// Remove a route handler for a specific pointer.
    ///
    /// Uses `Rc` pointer equality to find and remove the handler.
    /// Returns `true` if the handler was found and removed.
    pub fn remove_route(&self, pointer: PointerId, handler: &PointerRouteHandler) -> bool {
        let removed_count = {
            let mut routes = self.routes.borrow_mut();
            if let Some(handlers) = routes.get_mut(&pointer) {
                let initial_len = handlers.len();
                handlers.retain(|h| !Rc::ptr_eq(&h.handler, handler));
                let removed = initial_len - handlers.len();

                // Clean up empty entries
                if handlers.is_empty() {
                    routes.remove(&pointer);
                }

                removed
            } else {
                0
            }
        };
        let removed = removed_count > 0;
        if removed {
            self.registered_count
                .set(self.registered_count.get().saturating_sub(removed_count));
            self.note_removal();
            tracing::trace!(?pointer, "Removed pointer route");
        }
        removed
    }

    /// Remove all routes for a specific pointer.
    ///
    /// Call this when a pointer is released or cancelled.
    /// The routes are detached before their captures are destroyed, so a
    /// destructor can reenter this router and register the next route. A capture
    /// destructor panic propagates after removal; the registry remains usable.
    /// Every removed capture is destroyed; after the first failure the rest are
    /// destroyed under containment (ADR-0281 §3).
    pub fn remove_all_routes(&self, pointer: PointerId) {
        let removed = self.routes.borrow_mut().remove(&pointer);
        if let Some(handlers) = &removed {
            self.registered_count
                .set(self.registered_count.get().saturating_sub(handlers.len()));
            self.note_removal();
        }
        let had_routes = removed.is_some();
        // Callback captures are user code. Retire them after the registry's
        // borrow ends, including when they register another route for this ID.
        Self::retire_handlers(removed.into_iter().flatten());
        if had_routes && !std::thread::panicking() {
            tracing::trace!(?pointer, "Removed all routes for pointer");
        }
    }

    /// Add a global handler that receives all pointer events.
    ///
    /// Global handlers are called after per-pointer handlers.
    /// Useful for logging, debugging, or modal event capture.
    pub fn add_global_handler(&self, handler: GlobalPointerHandler) {
        if self.closed.get() {
            let mut failure = crate::close::ClosePanic::for_rejection(self.close_mode.mode());
            failure.retire(handler);
            failure.finish();
            return;
        }
        let id = self.mint_registration_id();
        self.global_handlers
            .borrow_mut()
            .push(RouteRegistration::new(id, handler));
        self.registered_count.set(self.registered_count.get() + 1);
        tracing::trace!("Added global pointer handler");
    }

    pub(crate) fn close_tombstone(&self) -> crate::close::CloseTombstone {
        self.close_mode.clone()
    }

    /// Withdraw every handler (see [`Self::withdraw`]) and retire them, with
    /// any an earlier withdrawal left, under `mode`.
    pub(crate) fn close_with_mode(&self, mode: crate::close::CloseMode) {
        let mut failure = crate::close::ClosePanic::for_close(mode, self.close_mode.clone());
        self.withdraw();
        for handler in self.withdrawn.take() {
            failure.retire(handler.handler);
        }
        failure.finish();
    }

    /// Stop delivery, including to the rest of a dispatch in flight, without
    /// running callback code. The handlers wait for [`Self::close_with_mode`].
    pub(crate) fn withdraw(&self) {
        self.closed.set(true);
        self.registered_count.set(0);
        self.note_removal();
        let routes = std::mem::take(&mut *self.routes.borrow_mut());
        let globals = std::mem::take(&mut *self.global_handlers.borrow_mut());
        self.withdrawn
            .borrow_mut()
            .extend(routes.into_values().flatten().chain(globals));
    }

    /// Remove a global handler.
    ///
    /// Returns `true` if the handler was found and removed.
    pub fn remove_global_handler(&self, handler: &GlobalPointerHandler) -> bool {
        let removed_count = {
            let mut handlers = self.global_handlers.borrow_mut();
            let initial_len = handlers.len();
            handlers.retain(|h| !Rc::ptr_eq(&h.handler, handler));
            initial_len - handlers.len()
        };
        let removed = removed_count > 0;

        if removed {
            self.registered_count
                .set(self.registered_count.get().saturating_sub(removed_count));
            self.note_removal();
            tracing::trace!("Removed global pointer handler");
        }

        removed
    }

    /// Clear all global handlers.
    ///
    /// Captures retire outside registry borrows, independently. The first
    /// destructor panic propagates; subsequent captures are still destroyed,
    /// under containment (ADR-0281 §3).
    pub fn clear_global_handlers(&self) {
        let removed = std::mem::take(&mut *self.global_handlers.borrow_mut());
        if !removed.is_empty() {
            self.registered_count
                .set(self.registered_count.get().saturating_sub(removed.len()));
            self.note_removal();
        }
        Self::retire_handlers(removed);
    }

    /// Route a pointer event to all registered handlers.
    ///
    /// Delivery order:
    /// 1. Per-pointer handlers (in registration order)
    /// 2. Global handlers (in registration order)
    ///
    /// Every handler is isolated from unwinding in its peers. All callbacks
    /// still registered when their turn arrives receive the event, then the
    /// first captured panic resumes after the complete router snapshot has run.
    ///
    /// # Reentrancy Safety
    ///
    /// Dispatch snapshots the candidate callbacks before the first handler
    /// fires, so additions take effect on the next event. Before invoking each
    /// candidate it checks the live registry, so a callback removed before its
    /// turn is skipped in the current event.
    ///
    /// Dispatch order is **per-pointer handlers first, then global handlers**.
    /// Per-pointer handlers run in their registration order (insertion order in the
    /// map entry's Vec); global handlers fire afterward.
    pub fn route(&self, event: &PointerEvent) {
        if self.closed.get() || self.registered_count.get() == 0 {
            return;
        }
        self.route_capturing_panics(event).resume();
    }

    /// Route every callback while returning the first captured panic to the
    /// binding transaction that owns later hit-route/lifecycle cleanup.
    pub(crate) fn route_capturing_panics(&self, event: &PointerEvent) -> FirstPanic {
        if self.closed.get() || self.registered_count.get() == 0 {
            return FirstPanic::new();
        }
        let pointer = crate::events::PointerEventExt::pointer_id(event);

        // Snapshot per-pointer handlers (clone the `Rc`s) so the borrow is
        // released before dispatch — a handler may re-enter the router. A
        // `SmallVec` keeps the common ≤4-handler case off the heap.
        let pointer_handlers: SmallVec<[RouteRegistration; 4]> = pointer
            .and_then(|pointer| {
                self.routes
                    .borrow()
                    .get(&pointer)
                    .map(|h| h.iter().cloned().collect())
            })
            .unwrap_or_default();

        // Snapshot global handlers before the first callback for the same
        // reentrancy contract as the per-pointer snapshot.
        let global_handlers: SmallVec<[RouteRegistration; 4]> =
            self.global_handlers.borrow().iter().cloned().collect();

        let removals_at_snapshot = self.removals.get();
        let mut first_panic = FirstPanic::new();

        // Per-pointer handlers first.
        for RouteRegistration { id, handler } in pointer_handlers {
            let still_live = (removals_at_snapshot == self.removals.get()
                && removals_at_snapshot < u64::MAX
                && !self.closed.get())
                || pointer.is_some_and(|pointer| self.contains_route(pointer, id));
            if still_live {
                let delivered = caught(|| handler(event));
                keep_first(&mut first_panic, delivered, "per-pointer router callback");
            }

            // Removing a callback during dispatch can leave the snapshot as
            // its final owner. Capture that destructor independently so the
            // rest of the already-snapshotted router transaction still runs.
            let snapshot_cleanup = caught(|| drop(handler));
            keep_first(
                &mut first_panic,
                snapshot_cleanup,
                "per-pointer router snapshot cleanup",
            );
        }

        // Global handlers after per-pointer.
        for RouteRegistration { id, handler } in global_handlers {
            let still_live = (removals_at_snapshot == self.removals.get()
                && removals_at_snapshot < u64::MAX
                && !self.closed.get())
                || self.contains_global_handler(id);
            if still_live {
                let delivered = caught(|| handler(event));
                keep_first(&mut first_panic, delivered, "global router callback");
            }

            let snapshot_cleanup = caught(|| drop(handler));
            keep_first(
                &mut first_panic,
                snapshot_cleanup,
                "global router snapshot cleanup",
            );
        }

        first_panic
    }

    /// Whether a snapshotted per-pointer callback is still registered.
    fn contains_route(&self, pointer: PointerId, id: core::num::NonZeroU64) -> bool {
        self.routes.borrow().get(&pointer).is_some_and(|handlers| {
            handlers
                .binary_search_by_key(&id, |candidate| candidate.id)
                .is_ok()
        })
    }

    /// Whether a snapshotted global callback is still registered.
    fn contains_global_handler(&self, id: core::num::NonZeroU64) -> bool {
        self.global_handlers
            .borrow()
            .binary_search_by_key(&id, |candidate| candidate.id)
            .is_ok()
    }

    /// Check if any handlers are registered for a pointer.
    pub fn has_routes(&self, pointer: PointerId) -> bool {
        self.routes
            .borrow()
            .get(&pointer)
            .is_some_and(|h| !h.is_empty())
    }

    /// Get the number of handlers registered for a pointer.
    pub fn route_count(&self, pointer: PointerId) -> usize {
        self.routes.borrow().get(&pointer).map_or(0, SmallVec::len)
    }

    /// Get the total number of pointers with registered handlers.
    pub fn pointer_count(&self) -> usize {
        self.routes.borrow().len()
    }

    /// Clear all routes (for testing or cleanup).
    ///
    /// Both registries are detached before any capture is destroyed. Retirement
    /// has the same first-failure and active-unwind policy as
    /// [`Self::clear_global_handlers`].
    pub fn clear(&self) {
        let routes = std::mem::take(&mut *self.routes.borrow_mut());
        let global_handlers = std::mem::take(&mut *self.global_handlers.borrow_mut());
        if !routes.is_empty() || !global_handlers.is_empty() {
            self.registered_count.set(0);
            self.note_removal();
        }
        Self::retire_handlers(routes.into_values().flatten().chain(global_handlers));
    }

    /// Callback handles are independent framework-owned values. Retire them
    /// individually, without letting Vec drop glue combine competing failures:
    /// each one is destroyed, under containment after the first failure
    /// (ADR-0281 §3). While the thread unwinds the first failure is discarded,
    /// since raising it there would abort.
    fn retire_handlers(handlers: impl IntoIterator<Item = RouteRegistration>) {
        let incoming_failure = std::thread::panicking();
        let mut first_panic = FirstPanic::new();
        for registration in handlers {
            let retirement = caught(|| drop(registration.handler));
            keep_first(
                &mut first_panic,
                retirement,
                "pointer router callback retirement",
            );
        }
        if incoming_failure {
            drop(first_panic);
        } else {
            first_panic.resume();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use flui_foundation::geometry::Offset;

    use super::*;
    use crate::events::{PointerKind, make_move_event};

    fn make_event(position: Offset<f64>) -> PointerEvent {
        make_move_event(position, PointerKind::Touch).expect("finite input")
    }

    #[test]
    fn handler_may_remove_the_routes_it_is_called_by() {
        // Test that a handler can remove itself during dispatch
        let router = Rc::new(PointerRouter::new());
        let pointer = PointerId::new(core::num::NonZeroU64::MIN);

        let call_count = Rc::new(Cell::new(0));
        let count_clone = call_count.clone();

        let router_clone = router.clone();
        let handler: PointerRouteHandler = Rc::new(move |_: &PointerEvent| {
            count_clone.set(count_clone.get() + 1);
            // Remove self during dispatch - this should work without deadlock
            // Note: We can't easily remove self here because we don't have the handler Rc
            // But we can remove all routes which exercises the same code path
            router_clone.remove_all_routes(PointerId::new(core::num::NonZeroU64::MIN));
        });

        router.add_route(pointer, handler);

        let event = make_event(Offset::new(50.0, 50.0));
        router.route(&event); // Should not deadlock

        assert_eq!(call_count.get(), 1);
        assert!(!router.has_routes(pointer));
    }
}
