//! Regression tests for FocusNode, FocusScopeNode, FocusManager, KeyLedger, and linear traversal
//! invariants.

use std::{
    cell::{Cell, RefCell},
    panic::{AssertUnwindSafe, catch_unwind},
    rc::Rc,
};

use flui_foundation::{ReadingPlace, geometry::Rect, panic::payload_text};
use flui_interaction::{
    __runtime::{CloseMode, close_focus, mark_widget_owned, withdraw_focus},
    focus::{
        EntryTarget, FocusDetachOutcome, FocusDirection, FocusManager, FocusNode, FocusPosition,
        FocusRequestOutcome, FocusScopeNode, FocusTraversalOverrides, FocusTraversalPolicy,
        KeyEventResult, ReadingOrderPolicy, RectOnly, TraversalEdgeBehavior,
    },
};
use flui_platform::{
    EventTime,
    input::keyboard::{Code, ImeComposition, Key, KeyEvent, KeyPress, KeyState, NamedKey},
};

fn key_event(state: KeyState, key: Key, code: Code) -> KeyEvent {
    KeyEvent::new(state, key, code, EventTime::from_nanos(0))
}

#[test]
fn set_descendants_are_focusable_false_preserves_self_primary_focus() {
    // Subcase A: Disabling descendant focusability on a node that itself holds primary focus must
    // keep primary focus on that node.
    {
        let manager = FocusManager::new();
        let node = FocusNode::with_debug_label("container");
        let _att = manager.root_scope().attach_node(&node).expect("attach");
        let _ = node.request_focus();
        assert!(node.has_primary_focus());
        assert!(node.can_request_focus());

        node.set_descendants_are_focusable(false);
        assert!(
            node.has_primary_focus(),
            "set_descendants_are_focusable(false) must not unfocus self when self is primary focus"
        );
        assert!(
            manager
                .primary_focus()
                .is_some_and(|primary| Rc::ptr_eq(&primary, &node))
        );
    }

    // Subcase B: Disabling descendant focusability when a *descendant* holds primary focus must
    // unfocus that descendant, and a panicking focus listener must not skip sibling descendant
    // eligibility notifications.
    {
        let manager = FocusManager::new();
        let parent = FocusNode::with_debug_label("parent");
        let child = FocusNode::with_debug_label("child");
        let sibling = FocusNode::with_debug_label("sibling");
        let _att_p = manager.root_scope().attach_node(&parent).expect("attach p");
        let _att_c = parent.attach_node(&child).expect("attach c");
        let _att_s = parent.attach_node(&sibling).expect("attach s");
        let _ = child.request_focus();
        assert!(child.has_primary_focus());

        let child_hits = Rc::new(Cell::new(0_u32));
        let child_hits_cb = Rc::clone(&child_hits);
        let _sub_child = child.subscribe(move || {
            child_hits_cb.set(child_hits_cb.get() + 1);
        });
        let sibling_notified = Rc::new(Cell::new(false));
        let sibling_notified_cb = Rc::clone(&sibling_notified);
        let _sub_sibling = sibling.subscribe(move || {
            sibling_notified_cb.set(true);
        });
        let _sub_mgr = manager.listen(|prev, next| {
            assert!(
                !(prev.is_some() && next.is_none()),
                "unfocus-listener-panic"
            );
        });

        let failed = catch_unwind(AssertUnwindSafe(|| {
            parent.set_descendants_are_focusable(false);
        }));
        let err = failed.expect_err("unfocus listener panic must propagate");
        assert_eq!(payload_text(err.as_ref()), Some("unfocus-listener-panic"));
        assert!(
            manager.primary_focus().is_none(),
            "focused descendant must be unfocused when ancestor sets descendants_are_focusable(false)"
        );
        assert_eq!(
            child_hits.get(),
            2,
            "focused child must hear both focus loss and eligibility change"
        );
        assert!(
            sibling_notified.get(),
            "unfocused sibling descendant eligibility notification must still run when unfocus listener panics"
        );
    }

    // Subcase C: `set_can_request_focus(false)` on a focused leaf and on a scope with a focused
    // descendant must still deliver eligibility notifications after an unfocus listener panics,
    // and `set_skip_traversal(false)` must still fulfill pending ancestor first-focus after a
    // listener panic.
    {
        let manager = FocusManager::new();
        let leaf = FocusNode::with_debug_label("leaf");
        let _att = manager.root_scope().attach_node(&leaf).expect("leaf");
        let _ = leaf.request_focus();
        let leaf_hits = Rc::new(Cell::new(0_u32));
        let leaf_hits_cb = Rc::clone(&leaf_hits);
        let _sub_leaf = leaf.subscribe(move || leaf_hits_cb.set(leaf_hits_cb.get() + 1));
        let _sub_mgr = manager.listen(|prev, next| {
            assert!(!(prev.is_some() && next.is_none()), "leaf-unfocus-panic");
        });

        let failed = catch_unwind(AssertUnwindSafe(|| {
            leaf.set_can_request_focus(false);
        }));
        let err = failed.expect_err("leaf unfocus panic must propagate");
        assert_eq!(payload_text(err.as_ref()), Some("leaf-unfocus-panic"));
        assert!(manager.primary_focus().is_none());
        assert_eq!(
            leaf_hits.get(),
            2,
            "set_can_request_focus(false) on a focused leaf must deliver both focus loss and eligibility change"
        );
    }
    {
        let manager = FocusManager::new();
        let scope = FocusScopeNode::with_debug_label("scope");
        let child = FocusNode::with_debug_label("child");
        let sibling = FocusNode::with_debug_label("sibling");
        let _att_scope = manager
            .root_scope()
            .attach_node(scope.as_focus_node())
            .expect("scope");
        let _att_c = scope.attach_node(&child).expect("child");
        let _att_s = scope.attach_node(&sibling).expect("sibling");
        let _ = child.request_focus();

        let sibling_notified = Rc::new(Cell::new(false));
        let sibling_cb = Rc::clone(&sibling_notified);
        let _sub_s = sibling.subscribe(move || sibling_cb.set(true));
        let _sub_mgr = manager.listen(|prev, next| {
            assert!(!(prev.is_some() && next.is_none()), "scope-unfocus-panic");
        });

        let failed = catch_unwind(AssertUnwindSafe(|| {
            scope.as_focus_node().set_can_request_focus(false);
        }));
        let err = failed.expect_err("scope unfocus panic must propagate");
        assert_eq!(payload_text(err.as_ref()), Some("scope-unfocus-panic"));
        assert!(manager.primary_focus().is_none());
        assert!(
            sibling_notified.get(),
            "set_can_request_focus(false) on scope must still notify unfocused sibling descendants"
        );
    }
    {
        let manager = FocusManager::new();
        let node = FocusNode::with_debug_label("skip_node");
        node.set_skip_traversal(true);
        let _att = manager.root_scope().attach_node(&node).expect("attach");
        let _ = manager.root_scope().set_first_focus();
        let _sub = node.subscribe(|| panic!("skip-listener-panic"));

        let failed = catch_unwind(AssertUnwindSafe(|| {
            node.set_skip_traversal(false);
        }));
        let err = failed.expect_err("skip listener panic must propagate");
        assert_eq!(payload_text(err.as_ref()), Some("skip-listener-panic"));
        assert!(
            node.has_primary_focus(),
            "set_skip_traversal(false) must still fulfill pending ancestor first-focus after listener panic"
        );
    }
}

#[test]
fn attach_child_bumps_generation_and_captures_attachment_before_callbacks() {
    // Case A: Reentrant `adopt_node` inside `set_first_focus` callback during `attach_node` must
    // leave `att_a` stale and `att_b` exclusively live.
    {
        let manager = FocusManager::new();
        let scope_a = FocusScopeNode::with_debug_label("scope_a");
        let scope_b = FocusScopeNode::with_debug_label("scope_b");
        let child = FocusNode::with_debug_label("child");
        let _a = manager
            .root_scope()
            .attach_node(scope_a.as_focus_node())
            .expect("scope_a");
        let _b = manager
            .root_scope()
            .attach_node(scope_b.as_focus_node())
            .expect("scope_b");
        let _ = scope_a.set_first_focus();

        let att_b_slot = Rc::new(RefCell::new(None));
        let att_b_cb = Rc::clone(&att_b_slot);
        let scope_b_cb = Rc::clone(&scope_b);
        let child_cb = Rc::clone(&child);
        let moved = Rc::new(Cell::new(false));
        let moved_cb = Rc::clone(&moved);
        let _sub = manager.listen(move |_prev, current| {
            if current.is_some_and(|n| Rc::ptr_eq(&n, &child_cb)) && !moved_cb.replace(true) {
                let att_b = scope_b_cb.adopt_node(&child_cb).expect("adopt_node");
                *att_b_cb.borrow_mut() = Some(att_b);
            }
        });

        let att_a = scope_a.attach_node(&child).expect("attach_node");
        let att_b = att_b_slot
            .borrow_mut()
            .take()
            .expect("listener must have adopted child into scope_b");
        assert!(
            !att_a.is_attached(),
            "original FocusAttachment must be stale after reentrant adopt_node"
        );
        assert!(
            att_b.is_attached(),
            "new owner FocusAttachment must remain live"
        );
        assert_eq!(
            att_a.detach(),
            FocusDetachOutcome::Stale,
            "detaching stale original handle must not yank child out of scope_b"
        );
        assert!(
            child
                .parent()
                .is_some_and(|p| Rc::ptr_eq(&p, scope_b.as_focus_node())),
            "child must remain attached to scope_b"
        );
        assert_eq!(att_b.detach(), FocusDetachOutcome::Detached);
    }

    // Case B: Reentrant `adopt_node` inside queued `request_focus` fulfillment during
    // `attach_node` must not bump generation past `att_b` and invalidate `att_b`.
    {
        let manager = FocusManager::new();
        let scope_a = FocusScopeNode::with_debug_label("scope_a");
        let scope_b = FocusScopeNode::with_debug_label("scope_b");
        let child = FocusNode::with_debug_label("child");
        let _a = manager
            .root_scope()
            .attach_node(scope_a.as_focus_node())
            .expect("scope_a");
        let _b = manager
            .root_scope()
            .attach_node(scope_b.as_focus_node())
            .expect("scope_b");
        let _ = child.request_focus();

        let att_b_slot = Rc::new(RefCell::new(None));
        let att_b_cb = Rc::clone(&att_b_slot);
        let scope_b_cb = Rc::clone(&scope_b);
        let child_cb = Rc::clone(&child);
        let moved = Rc::new(Cell::new(false));
        let moved_cb = Rc::clone(&moved);
        let _sub = manager.listen(move |_prev, current| {
            if current.is_some_and(|n| Rc::ptr_eq(&n, &child_cb)) && !moved_cb.replace(true) {
                let att_b = scope_b_cb.adopt_node(&child_cb).expect("adopt_node");
                *att_b_cb.borrow_mut() = Some(att_b);
            }
        });

        let att_a = scope_a.attach_node(&child).expect("attach_node");
        let att_b = att_b_slot
            .borrow_mut()
            .take()
            .expect("listener must have adopted child into scope_b");
        assert!(
            !att_a.is_attached(),
            "original FocusAttachment must be stale after queued-focus reentrant adopt_node"
        );
        assert!(
            att_b.is_attached(),
            "new owner FocusAttachment must not be invalidated by outer attach_child"
        );
        assert_eq!(att_a.detach(), FocusDetachOutcome::Stale);
        assert_eq!(att_b.detach(), FocusDetachOutcome::Detached);
    }

    // Case C: `adopt_node` on an unbound child (delegating to `attach_child`) must return the
    // pre-callback attachment generation so reentrant adoption does not alias the new owner.
    {
        let manager = FocusManager::new();
        let scope_a = FocusScopeNode::with_debug_label("scope_a");
        let scope_b = FocusScopeNode::with_debug_label("scope_b");
        let child = FocusNode::with_debug_label("child");
        let _a = manager
            .root_scope()
            .attach_node(scope_a.as_focus_node())
            .expect("scope_a");
        let _b = manager
            .root_scope()
            .attach_node(scope_b.as_focus_node())
            .expect("scope_b");
        let _ = child.request_focus();

        let att_b_slot = Rc::new(RefCell::new(None));
        let att_b_cb = Rc::clone(&att_b_slot);
        let scope_b_cb = Rc::clone(&scope_b);
        let child_cb = Rc::clone(&child);
        let moved = Rc::new(Cell::new(false));
        let moved_cb = Rc::clone(&moved);
        let _sub = manager.listen(move |_prev, current| {
            if current.is_some_and(|n| Rc::ptr_eq(&n, &child_cb)) && !moved_cb.replace(true) {
                let att_b = scope_b_cb.adopt_node(&child_cb).expect("reentrant adopt");
                *att_b_cb.borrow_mut() = Some(att_b);
            }
        });

        let att_a = scope_a.adopt_node(&child).expect("adopt_node");
        let att_b = att_b_slot
            .borrow_mut()
            .take()
            .expect("listener must have adopted child into scope_b");
        assert!(!att_a.is_attached());
        assert!(att_b.is_attached());
        assert_eq!(att_a.detach(), FocusDetachOutcome::Stale);
        assert!(
            child
                .parent()
                .is_some_and(|p| Rc::ptr_eq(&p, scope_b.as_focus_node()))
        );
        assert_eq!(att_b.detach(), FocusDetachOutcome::Detached);
    }

    // Case C2: `adopt_node` and `FocusAttachment::reparent` on an already-attached node
    // (`adopt_node_internal` -> `Adopted::settle`) must capture the pre-callback generation so a
    // reentrant `adopt_node` inside `Adopted::settle` invalidates the outer handle and leaves the
    // reentrant handle exclusively live.
    for use_reparent in [false, true] {
        let manager = FocusManager::new();
        let scope_a = FocusScopeNode::with_debug_label("scope_a");
        let scope_b = FocusScopeNode::with_debug_label("scope_b");
        let scope_c = FocusScopeNode::with_debug_label("scope_c");
        let child = FocusNode::with_debug_label("child");
        let _a = manager
            .root_scope()
            .attach_node(scope_a.as_focus_node())
            .expect("scope_a");
        let _b = manager
            .root_scope()
            .attach_node(scope_b.as_focus_node())
            .expect("scope_b");
        let _c = manager
            .root_scope()
            .attach_node(scope_c.as_focus_node())
            .expect("scope_c");
        let att_a = scope_a.attach_node(&child).expect("attach_a");
        let _ = scope_b.set_first_focus();

        let att_c_slot = Rc::new(RefCell::new(None));
        let att_c_cb = Rc::clone(&att_c_slot);
        let scope_c_cb = Rc::clone(&scope_c);
        let child_cb = Rc::clone(&child);
        let moved = Rc::new(Cell::new(false));
        let moved_cb = Rc::clone(&moved);
        let _sub = manager.listen(move |_prev, current| {
            if current.is_some_and(|n| Rc::ptr_eq(&n, &child_cb)) && !moved_cb.replace(true) {
                let att_c = scope_c_cb.adopt_node(&child_cb).expect("reentrant adopt");
                *att_c_cb.borrow_mut() = Some(att_c);
            }
        });

        let outer = if use_reparent {
            att_a.reparent(scope_b.as_focus_node()).expect("reparent");
            att_a
        } else {
            scope_b.adopt_node(&child).expect("adopt_node")
        };
        let att_c = att_c_slot
            .borrow_mut()
            .take()
            .expect("listener must have adopted child into scope_c");
        assert!(
            !outer.is_attached(),
            "use_reparent={use_reparent}: outer attachment must be stale after reentrant adopt_node in Adopted::settle"
        );
        assert!(
            att_c.is_attached(),
            "use_reparent={use_reparent}: reentrant owner handle must stay live"
        );
        assert_eq!(outer.detach(), FocusDetachOutcome::Stale);
        assert!(
            child
                .parent()
                .is_some_and(|p| Rc::ptr_eq(&p, scope_c.as_focus_node()))
        );
        assert_eq!(att_c.detach(), FocusDetachOutcome::Detached);
    }

    // Case D: Per-node panic containment in `attach_child` ensures a panicking listener on one
    // queued child does not strand a sibling queued child or skip ancestor first-focus, and
    // `replace_node` retires the replaced widget-owned node even when a focus listener panics.
    {
        let manager = FocusManager::new();
        let container = FocusNode::with_debug_label("container");
        let first = FocusNode::with_debug_label("first");
        let second = FocusNode::with_debug_label("second");
        let _att_1 = container.attach_node(&first).expect("first");
        let _att_2 = container.attach_node(&second).expect("second");
        assert_eq!(first.request_focus(), FocusRequestOutcome::Queued);
        assert_eq!(second.request_focus(), FocusRequestOutcome::Queued);
        let _sub = first.subscribe(|| panic!("first-queued-panic"));

        let failed = catch_unwind(AssertUnwindSafe(|| {
            let _ = manager.root_scope().attach_node(&container);
        }));
        let err = failed.expect_err("first queued panic must propagate");
        assert_eq!(payload_text(err.as_ref()), Some("first-queued-panic"));
        assert!(
            second.has_primary_focus(),
            "sibling queued focus request must still be fulfilled after an earlier child panicked"
        );
    }
    {
        let manager = FocusManager::new();
        let current = FocusNode::with_debug_label("current");
        mark_widget_owned(&current);
        let replacement = FocusNode::with_debug_label("replacement");
        let att = manager.root_scope().attach_node(&current).expect("attach");
        let _ = current.request_focus();
        let _sub = manager.listen(|prev, next| {
            assert!(
                !(prev.is_some() && next.is_none()),
                "replace-listener-panic"
            );
        });

        let failed = catch_unwind(AssertUnwindSafe(|| {
            let _ = att.replace_node(&replacement);
        }));
        let err = failed.expect_err("replace listener panic must propagate");
        assert_eq!(payload_text(err.as_ref()), Some("replace-listener-panic"));
        assert_eq!(
            current.request_focus(),
            FocusRequestOutcome::Stale,
            "replaced widget-owned node must be retired before user callbacks run"
        );
    }
}

#[test]
fn orphan_marker_restores_enclosing_scope_history_when_scope_detached() {
    // Direct detachment of a `FocusScopeNode` containing primary focus must restore the
    // enclosing scope's remembered `focused_child` (`before`) instead of jumping to `after`.
    for wrap_in_container in [false, true] {
        let manager = FocusManager::new();
        let before = FocusNode::with_debug_label("before");
        let modal_scope = FocusScopeNode::with_debug_label("modal");
        let inside = FocusNode::with_debug_label("inside");
        let after = FocusNode::with_debug_label("after");

        before.set_rect(Rect::from_xywh(0.0, 0.0, 10.0, 10.0));
        inside.set_rect(Rect::from_xywh(20.0, 0.0, 10.0, 10.0));
        after.set_rect(Rect::from_xywh(40.0, 0.0, 10.0, 10.0));

        let _att_before = manager.root_scope().attach_node(&before).expect("before");
        let (detach_handle, _inner_handle) = if wrap_in_container {
            let wrapper = FocusNode::with_debug_label("wrapper");
            let att_wrapper = manager.root_scope().attach_node(&wrapper).expect("wrapper");
            let att_modal = wrapper
                .attach_node(modal_scope.as_focus_node())
                .expect("modal");
            (att_wrapper, Some(att_modal))
        } else {
            let att_modal = manager
                .root_scope()
                .attach_node(modal_scope.as_focus_node())
                .expect("modal");
            (att_modal, None)
        };
        let _att_inside = modal_scope.attach_node(&inside).expect("inside");
        let _att_after = manager.root_scope().attach_node(&after).expect("after");

        let _ = before.request_focus();
        assert!(before.has_primary_focus());
        let _ = inside.request_focus();
        assert!(inside.has_primary_focus());

        assert_eq!(detach_handle.detach(), FocusDetachOutcome::Detached);
        manager.settle_orphaned_focus();
        assert!(
            manager
                .primary_focus()
                .is_some_and(|primary| Rc::ptr_eq(&primary, &before)),
            "wrap_in_container={wrap_in_container}: detaching a FocusScopeNode must restore enclosing scope history (`before`), not jump to `after`"
        );
    }

    // A traversal unit at or below `removed` that is re-attached before `settle_orphaned_focus`
    // while `primary` remains detached must not be mistaken for a surviving enclosing unit.
    {
        let manager = FocusManager::new();
        let sibling = FocusNode::with_debug_label("sibling");
        let unit = FocusNode::with_debug_label("unit");
        let child = FocusNode::with_debug_label("child");
        sibling.set_rect(Rect::from_xywh(0.0, 0.0, 10.0, 10.0));
        unit.set_rect(Rect::from_xywh(20.0, 0.0, 10.0, 10.0));
        let _att_sib = manager.root_scope().attach_node(&sibling).expect("sib");
        let att_unit = manager.root_scope().attach_node(&unit).expect("unit");
        let _att_child = unit.attach_node(&child).expect("child");
        let entry_hits = Rc::new(Cell::new(0_u32));
        let entry_hits_cb = Rc::clone(&entry_hits);
        let _entry = unit.register_traversal_entry(Rc::new(move || {
            entry_hits_cb.set(entry_hits_cb.get() + 1);
            EntryTarget::Unit
        }));

        let _ = child.request_focus();
        assert_eq!(att_unit.detach(), FocusDetachOutcome::Detached);
        let holding = FocusNode::with_debug_label("holding");
        let _att_hold = holding.adopt_node(&child).expect("move child out of unit");
        let _reatt_unit = manager.root_scope().attach_node(&unit).expect("reattach");

        manager.settle_orphaned_focus();
        assert!(
            sibling.has_primary_focus(),
            "removed unit re-attached without primary must not hijack orphan settlement from enclosing scope"
        );
        assert_eq!(entry_hits.get(), 0);
    }
}

/// Runs the closure for either question, an arrow's for the rectangle and Tab's for the place.
struct Placed<F>(F);

impl<F: Fn() -> Option<Rect<f64>>> FocusPosition for Placed<F> {
    fn rect(&self) -> Option<Rect<f64>> {
        (self.0)()
    }

    fn reading_place(&self) -> Option<ReadingPlace> {
        (self.0)().map(|_| ReadingPlace::default())
    }
}

#[test]
fn settle_orphaned_focus_and_entry_transitions_contain_panics() {
    // Subcase A: A panicking position of a sibling during `settle_orphaned_focus` must still
    // clear `primary_focus` to `None` instead of stranding focus on the detached node forever.
    {
        let manager = FocusManager::new();
        let node_a = FocusNode::with_debug_label("node_a");
        let node_b = FocusNode::with_debug_label("node_b");
        let _att_a = manager.root_scope().attach_node(&node_a).expect("a");
        let att_b = manager.root_scope().attach_node(&node_b).expect("b");

        let should_panic = Rc::new(Cell::new(false));
        let panic_cb = Rc::clone(&should_panic);
        let _position = node_a.register_position(Rc::new(Placed(move || {
            assert!(!panic_cb.get(), "position-panic");
            Some(Rect::from_xywh(0.0, 0.0, 10.0, 10.0))
        })));
        node_b.set_rect(Rect::from_xywh(20.0, 0.0, 10.0, 10.0));

        let _ = node_b.request_focus();
        assert!(node_b.has_primary_focus());
        assert_eq!(att_b.detach(), FocusDetachOutcome::Detached);
        assert!(manager.has_orphaned_focus());

        should_panic.set(true);
        let failed = catch_unwind(AssertUnwindSafe(|| {
            manager.settle_orphaned_focus();
        }));
        let err = failed.expect_err("position panic must propagate");
        assert_eq!(payload_text(err.as_ref()), Some("position-panic"));
        assert!(
            !manager.has_orphaned_focus(),
            "orphan marker is consumed after settle attempt"
        );
        assert!(
            manager.primary_focus().is_none(),
            "primary_focus must be cleared to None when successor discovery panics, never left on detached node"
        );

        // Manager recovers cleanly once the provider stops panicking.
        should_panic.set(false);
        assert!(manager.focus_next());
        assert!(node_a.has_primary_focus());
    }

    // Subcase B: First-panic preservation when `entry_target` panics first and a focus listener
    // inside `request_focus` panics second across `settle_orphaned_focus` and `focus_next`
    // (`perform_with_manager`).
    {
        let manager = FocusManager::new();
        let first = FocusNode::with_debug_label("first");
        let unit = FocusNode::with_debug_label("unit");
        first.set_rect(Rect::from_xywh(0.0, 0.0, 10.0, 10.0));
        unit.set_rect(Rect::from_xywh(20.0, 0.0, 10.0, 10.0));
        let _att_first = manager.root_scope().attach_node(&first).expect("first");
        let _att_unit = manager.root_scope().attach_node(&unit).expect("unit");

        let _entry = unit.register_traversal_entry(Rc::new(|| {
            panic!("entry-target-first");
        }));
        let _sub = manager.listen({
            let unit_cb = Rc::clone(&unit);
            move |_prev, next| {
                assert!(
                    !next.is_some_and(|n| Rc::ptr_eq(&n, &unit_cb)),
                    "listener-second"
                );
            }
        });

        let _ = first.request_focus();
        let failed = catch_unwind(AssertUnwindSafe(|| {
            let _ = manager.focus_next();
        }));
        let err = failed.expect_err("entry_target panic must propagate");
        assert_eq!(
            payload_text(err.as_ref()),
            Some("entry-target-first"),
            "perform_with_manager must preserve entry_target panic over subsequent listener panic"
        );
    }
    {
        let manager = FocusManager::new();
        let unit = FocusNode::with_debug_label("unit");
        let child = FocusNode::with_debug_label("child");
        let _att_u = manager.root_scope().attach_node(&unit).expect("unit");
        let att_c = unit.attach_node(&child).expect("child");

        let _entry = unit.register_traversal_entry(Rc::new(|| {
            panic!("orphan-entry-first");
        }));
        let _sub = manager.listen({
            let unit_cb = Rc::clone(&unit);
            move |_prev, next| {
                assert!(
                    !next.is_some_and(|n| Rc::ptr_eq(&n, &unit_cb)),
                    "orphan-listener-second"
                );
            }
        });

        let _ = child.request_focus();
        assert_eq!(att_c.detach(), FocusDetachOutcome::Detached);
        let failed = catch_unwind(AssertUnwindSafe(|| {
            manager.settle_orphaned_focus();
        }));
        let err = failed.expect_err("orphan entry_target panic must propagate");
        assert!(
            payload_text(err.as_ref()) == Some("orphan-entry-first"),
            "settle_orphaned_focus must preserve entry_target panic over subsequent listener panic"
        );
    }

    // Subcase C: `FocusScopeNode::set_first_focus()` (`enter`) preserves `entry_target` panic over
    // a subsequent listener panic, and `settle_orphaned_focus` preserves first panic across
    // fallback `set_primary_focus(None)` and custom `FocusTraversalPolicy` `Drop` panics.
    {
        let manager = FocusManager::new();
        let unit = FocusNode::with_debug_label("unit");
        let _att_u = manager.root_scope().attach_node(&unit).expect("unit");
        let _entry = unit.register_traversal_entry(Rc::new(|| panic!("enter-first")));
        let _sub = manager.listen({
            let unit_cb = Rc::clone(&unit);
            move |_prev, next| {
                assert!(
                    !next.is_some_and(|n| Rc::ptr_eq(&n, &unit_cb)),
                    "enter-listener-second"
                );
            }
        });
        let failed = catch_unwind(AssertUnwindSafe(|| {
            let _ = manager.root_scope().set_first_focus();
        }));
        let err = failed.expect_err("set_first_focus entry_target panic must propagate");
        assert_eq!(payload_text(err.as_ref()), Some("enter-first"));
    }
    {
        // Double panic: a position panics in `sorted_traversal_order` AND fallback
        // `set_primary_focus(None)` listener panics; first panic stays authoritative and
        // `primary_focus` is cleared to `None`.
        let manager = FocusManager::new();
        let node_a = FocusNode::with_debug_label("node_a");
        let node_b = FocusNode::with_debug_label("node_b");
        let _att_a = manager.root_scope().attach_node(&node_a).expect("a");
        let att_b = manager.root_scope().attach_node(&node_b).expect("b");
        let _rect = node_a.register_position(Rc::new(Placed(|| panic!("order-first"))));
        let _sub = manager.listen(|prev, next| {
            assert!(!(prev.is_some() && next.is_none()), "fallback-second");
        });
        let _ = node_b.request_focus();
        assert_eq!(att_b.detach(), FocusDetachOutcome::Detached);

        let failed = catch_unwind(AssertUnwindSafe(|| {
            manager.settle_orphaned_focus();
        }));
        let err = failed.expect_err("first panic must propagate");
        assert_eq!(payload_text(err.as_ref()), Some("order-first"));
        assert!(manager.primary_focus().is_none());
    }
    {
        // Policy `Drop` panic when `scope` drops during `settle_orphaned_focus` must not clobber
        // the `order()` panic or skip fallback `set_primary_focus(None)`.
        #[derive(Debug)]
        struct PanicOnOrderAndDrop {
            scope_slot: Rc<RefCell<Option<Rc<FocusScopeNode>>>>,
        }
        impl FocusTraversalPolicy for PanicOnOrderAndDrop {
            fn order(&self, _nodes: &mut [Rc<FocusNode>]) {
                let _ = self.scope_slot.borrow_mut().take();
                panic!("policy-order-first");
            }
        }
        impl Drop for PanicOnOrderAndDrop {
            fn drop(&mut self) {
                assert!(std::thread::panicking(), "policy-drop-second");
            }
        }

        let manager = FocusManager::new();
        let scope_slot = Rc::new(RefCell::new(None));
        let child_scope = FocusScopeNode::with_debug_label("drop_scope");
        child_scope.set_traversal_policy(Rc::new(PanicOnOrderAndDrop {
            scope_slot: Rc::clone(&scope_slot),
        }));
        let keep = FocusNode::with_debug_label("keep");
        let gone = FocusNode::with_debug_label("gone");
        let _att_scope = manager
            .root_scope()
            .attach_node(child_scope.as_focus_node())
            .expect("scope");
        let _att_keep = child_scope.attach_node(&keep).expect("keep");
        let att_gone = child_scope.attach_node(&gone).expect("gone");
        let _ = gone.request_focus();
        assert_eq!(att_gone.detach(), FocusDetachOutcome::Detached);
        *scope_slot.borrow_mut() = Some(child_scope);

        let failed = catch_unwind(AssertUnwindSafe(|| {
            manager.settle_orphaned_focus();
        }));
        let err = failed.expect_err("policy order panic must propagate");
        assert_eq!(payload_text(err.as_ref()), Some("policy-order-first"));
        assert!(
            manager.primary_focus().is_none(),
            "primary_focus must still be cleared when scope drops with a panicking policy"
        );
    }

    // Subcase D: `settle_orphaned_focus` on a withdrawn manager must not invoke user callbacks or
    // focus-change listeners.
    {
        let manager = FocusManager::new();
        let sibling = FocusNode::with_debug_label("sibling");
        let gone = FocusNode::with_debug_label("gone");
        let _att_s = manager.root_scope().attach_node(&sibling).expect("s");
        let att_g = manager.root_scope().attach_node(&gone).expect("g");
        let rect_calls = Rc::new(Cell::new(0_u32));
        let rect_cb = Rc::clone(&rect_calls);
        let _rect = sibling.register_position(Rc::new(Placed(move || {
            rect_cb.set(rect_cb.get() + 1);
            Some(Rect::from_xywh(0.0, 0.0, 10.0, 10.0))
        })));
        let listener_calls = Rc::new(Cell::new(0_u32));
        let listener_cb = Rc::clone(&listener_calls);
        let _sub = manager.listen(move |_, _| listener_cb.set(listener_cb.get() + 1));

        let _ = gone.request_focus();
        listener_calls.set(0);
        assert_eq!(att_g.detach(), FocusDetachOutcome::Detached);
        withdraw_focus(&manager);

        manager.settle_orphaned_focus();
        assert_eq!(
            rect_calls.get(),
            0,
            "withdrawn manager must not run positions"
        );
        assert_eq!(
            listener_calls.get(),
            0,
            "withdrawn manager must not invoke focus listeners during settle_orphaned_focus"
        );
    }
    {
        // Withdrawing the manager mid-settlement (from a position inside
        // `sorted_traversal_order`) must also suppress the fallback `set_primary_focus(None)`
        // transition and its listeners.
        let manager = FocusManager::new();
        let sibling = FocusNode::with_debug_label("sibling");
        let gone = FocusNode::with_debug_label("gone");
        let _att_s = manager.root_scope().attach_node(&sibling).expect("s");
        let att_g = manager.root_scope().attach_node(&gone).expect("g");
        let mgr_cb = Rc::clone(&manager);
        let _rect = sibling.register_position(Rc::new(Placed(move || {
            withdraw_focus(&mgr_cb);
            Some(Rect::from_xywh(0.0, 0.0, 10.0, 10.0))
        })));
        let listener_calls = Rc::new(Cell::new(0_u32));
        let listener_cb = Rc::clone(&listener_calls);
        let _sub = manager.listen(move |_, _| listener_cb.set(listener_cb.get() + 1));

        let _ = gone.request_focus();
        listener_calls.set(0);
        assert_eq!(att_g.detach(), FocusDetachOutcome::Detached);

        manager.settle_orphaned_focus();
        assert_eq!(
            listener_calls.get(),
            0,
            "mid-settlement withdrawal must prevent fallback set_primary_focus(None) from notifying listeners"
        );
    }
}

#[test]
fn key_ledger_tracks_post_modality_target_unfocused_claimants_and_close() {
    // Subcase A: When `set_modality(InputModality::Keyboard)` triggers a focus listener moving
    // focus from `node_a` to `node_b`, `KeyLedger` must record `node_b` (the node that actually
    // hears `Down(First)`) so `AutoRepeat` and `Up` go to `node_b` and `node_a` gets no phantom
    // `on_key_cancel`.
    {
        let manager = FocusManager::new();
        manager.note_pointer_input();
        let node_a = FocusNode::with_debug_label("node_a");
        let node_b = FocusNode::with_debug_label("node_b");
        let _att_a = manager.root_scope().attach_node(&node_a).expect("a");
        let _att_b = manager.root_scope().attach_node(&node_b).expect("b");

        let a_events = Rc::new(RefCell::new(Vec::new()));
        let a_cancels = Rc::new(Cell::new(0_u32));
        let b_events = Rc::new(RefCell::new(Vec::new()));
        let a_ev_cb = Rc::clone(&a_events);
        let a_can_cb = Rc::clone(&a_cancels);
        let b_ev_cb = Rc::clone(&b_events);
        let _reg_a = node_a.register_on_key_event(Rc::new(move |ev| {
            a_ev_cb.borrow_mut().push(ev.state);
            KeyEventResult::Handled
        }));
        let _reg_ac = node_a.register_on_key_cancel(Rc::new(move |_| {
            a_can_cb.set(a_can_cb.get() + 1);
        }));
        let _reg_b = node_b.register_on_key_event(Rc::new(move |ev| {
            b_ev_cb.borrow_mut().push(ev.state);
            KeyEventResult::Handled
        }));

        let _ = node_a.request_focus();
        let node_a_cb = Rc::clone(&node_a);
        let node_b_cb = Rc::clone(&node_b);
        let _sub = node_a.subscribe(move || {
            if node_a_cb.has_visible_focus() {
                let _ = node_b_cb.request_focus();
            }
        });

        let a_key = Key::Named(NamedKey::Enter);
        let _ = manager.dispatch_key_event(&key_event(
            KeyState::Down(KeyPress::First),
            a_key.clone(),
            Code::Enter,
        ));
        let _ = manager.dispatch_key_event(&key_event(
            KeyState::Down(KeyPress::AutoRepeat),
            a_key.clone(),
            Code::Enter,
        ));
        let _ = manager.dispatch_key_event(&key_event(KeyState::Up, a_key, Code::Enter));

        assert!(
            a_events.borrow().is_empty(),
            "node_a must not hear key events after modality listener moved focus to node_b"
        );
        assert_eq!(
            a_cancels.get(),
            0,
            "node_a must not receive phantom on_key_cancel for a key it never received"
        );
        assert_eq!(
            *b_events.borrow(),
            vec![
                KeyState::Down(KeyPress::First),
                KeyState::Down(KeyPress::AutoRepeat),
                KeyState::Up,
            ],
            "node_b must receive Down(First), AutoRepeat, and Up"
        );
    }

    // Subcase B: Distinct unfocused key claimants must not share `unit == None` in `KeyLedger`,
    // and a press with no walk target must not deliver continuations to a later claimant.
    {
        let manager = FocusManager::new();
        let claim_1 = FocusNode::with_debug_label("claim_1");
        let claim_2 = FocusNode::with_debug_label("claim_2");
        let _att_1 = manager.root_scope().attach_node(&claim_1).expect("c1");
        let _att_2 = manager.root_scope().attach_node(&claim_2).expect("c2");

        let c1_events = Rc::new(RefCell::new(Vec::new()));
        let c1_cancels = Rc::new(Cell::new(0_u32));
        let c2_events = Rc::new(RefCell::new(Vec::new()));
        let c1_ev_cb = Rc::clone(&c1_events);
        let c1_can_cb = Rc::clone(&c1_cancels);
        let c2_ev_cb = Rc::clone(&c2_events);
        let _r1 = claim_1.register_on_key_event(Rc::new(move |ev| {
            c1_ev_cb.borrow_mut().push(ev.state);
            KeyEventResult::Handled
        }));
        let _r1c = claim_1.register_on_key_cancel(Rc::new(move |_| {
            c1_can_cb.set(c1_can_cb.get() + 1);
        }));
        let _r2 = claim_2.register_on_key_event(Rc::new(move |ev| {
            c2_ev_cb.borrow_mut().push(ev.state);
            KeyEventResult::Handled
        }));

        manager.claim_unfocused_keys(&claim_1);
        let down_key = Key::Named(NamedKey::ArrowDown);
        let _ = manager.dispatch_key_event(&key_event(
            KeyState::Down(KeyPress::First),
            down_key.clone(),
            Code::ArrowDown,
        ));
        manager.claim_unfocused_keys(&claim_2);
        let _ = manager.dispatch_key_event(&key_event(
            KeyState::Down(KeyPress::AutoRepeat),
            down_key.clone(),
            Code::ArrowDown,
        ));
        let _ = manager.dispatch_key_event(&key_event(KeyState::Up, down_key, Code::ArrowDown));

        assert_eq!(*c1_events.borrow(), vec![KeyState::Down(KeyPress::First)]);
        assert_eq!(
            c1_cancels.get(),
            1,
            "claim_1 must receive on_key_cancel when unfocused key claimant changed before Up"
        );
        assert!(
            c2_events.borrow().is_empty(),
            "claim_2 must not receive AutoRepeat or Up for a key pressed on claim_1"
        );

        // Pressing a key with neither focus nor unfocused claimant, then adding a claimant, must
        // not deliver AutoRepeat or Up to the newly added claimant.
        let manager2 = FocusManager::new();
        let late_claim = FocusNode::with_debug_label("late");
        let _att_late = manager2
            .root_scope()
            .attach_node(&late_claim)
            .expect("late");
        let late_events = Rc::new(RefCell::new(Vec::new()));
        let late_cb = Rc::clone(&late_events);
        let _rl = late_claim.register_on_key_event(Rc::new(move |ev| {
            late_cb.borrow_mut().push(ev.state);
            KeyEventResult::Handled
        }));
        let b_key = Key::Named(NamedKey::Enter);
        let _ = manager2.dispatch_key_event(&key_event(
            KeyState::Down(KeyPress::First),
            b_key.clone(),
            Code::Enter,
        ));
        manager2.claim_unfocused_keys(&late_claim);
        let _ = manager2.dispatch_key_event(&key_event(
            KeyState::Down(KeyPress::AutoRepeat),
            b_key.clone(),
            Code::Enter,
        ));
        let _ = manager2.dispatch_key_event(&key_event(KeyState::Up, b_key, Code::Enter));
        assert!(
            late_events.borrow().is_empty(),
            "late unfocused claimant must not hear AutoRepeat/Up of a key pressed while nobody held it"
        );
    }

    // Subcase C: Closing the manager inside `on_key_cancel` during a superseded key-down must
    // stop `deliver_admitted_key` from admitting or dispatching the new press.
    {
        let manager = FocusManager::new();
        let node_a = FocusNode::with_debug_label("node_a");
        let node_b = FocusNode::with_debug_label("node_b");
        let _att_a = manager.root_scope().attach_node(&node_a).expect("a");
        let _att_b = manager.root_scope().attach_node(&node_b).expect("b");

        let mgr_cb = Rc::clone(&manager);
        let _reg_ac = node_a.register_on_key_cancel(Rc::new(move |_| {
            close_focus(&mgr_cb, CloseMode::Ordinary);
        }));
        let b_hits = Rc::new(Cell::new(0_u32));
        let b_hits_cb = Rc::clone(&b_hits);
        let _reg_b = node_b.register_on_key_event(Rc::new(move |_| {
            b_hits_cb.set(b_hits_cb.get() + 1);
            KeyEventResult::Handled
        }));

        let _ = node_a.request_focus();
        let k = Key::Named(NamedKey::Enter);
        let _ = manager.dispatch_key_event(&key_event(
            KeyState::Down(KeyPress::First),
            k.clone(),
            Code::Enter,
        ));
        let _ = node_b.request_focus();
        let result =
            manager.dispatch_key_event(&key_event(KeyState::Down(KeyPress::First), k, Code::Enter));
        assert_eq!(result, KeyEventResult::Ignored);
        assert_eq!(
            b_hits.get(),
            0,
            "closing manager during superseded cancellation must stop admitting or dispatching new key press"
        );
    }

    // Subcase D: A superseded key-down runs `on_key_cancel` before `set_modality(Keyboard)`,
    // keeping a cancellation panic ahead of a modality listener panic, and contains a panicking
    // `tracing` subscriber behind the earlier failure.
    {
        let manager = FocusManager::new();
        let node_a = FocusNode::with_debug_label("node_a");
        let node_b = FocusNode::with_debug_label("node_b");
        let _att_a = manager.root_scope().attach_node(&node_a).expect("a");
        let _att_b = manager.root_scope().attach_node(&node_b).expect("b");

        let _ = node_a.request_focus();
        let k = Key::Named(NamedKey::Enter);
        let _ = manager.dispatch_key_event(&key_event(
            KeyState::Down(KeyPress::First),
            k.clone(),
            Code::Enter,
        ));
        manager.note_pointer_input();
        let _ = node_b.request_focus();

        let order = Rc::new(RefCell::new(Vec::new()));
        let order_cancel = Rc::clone(&order);
        let _reg_ac = node_a.register_on_key_cancel(Rc::new(move |_| {
            order_cancel.borrow_mut().push("cancel");
            panic!("cancel-before-modality");
        }));
        let order_mod = Rc::clone(&order);
        let node_b_cb = Rc::clone(&node_b);
        let _sub_b = node_b.subscribe(move || {
            if node_b_cb.has_visible_focus() {
                order_mod.borrow_mut().push("modality");
                panic!("modality-after-cancel");
            }
        });

        let failed = catch_unwind(AssertUnwindSafe(|| {
            let _ = manager.dispatch_key_event(&key_event(
                KeyState::Down(KeyPress::First),
                k,
                Code::Enter,
            ));
        }));
        let err = failed.expect_err("cancellation panic must propagate");
        assert_eq!(payload_text(err.as_ref()), Some("cancel-before-modality"));
        assert_eq!(
            *order.borrow(),
            vec!["cancel", "modality"],
            "superseded cancellation must run before keyboard modality notification"
        );
    }
    {
        struct PanickingTraceSubscriber;
        impl tracing::Subscriber for PanickingTraceSubscriber {
            fn enabled(&self, _metadata: &tracing::Metadata<'_>) -> bool {
                true
            }
            fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
                tracing::span::Id::from_u64(1)
            }
            fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}
            fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {
            }
            fn event(&self, _event: &tracing::Event<'_>) {
                panic!("tracing-second");
            }
            fn enter(&self, _span: &tracing::span::Id) {}
            fn exit(&self, _span: &tracing::span::Id) {}
        }

        let manager = FocusManager::new();
        let node_a = FocusNode::with_debug_label("node_a");
        let node_b = FocusNode::with_debug_label("node_b");
        let _att_a = manager.root_scope().attach_node(&node_a).expect("a");
        let _att_b = manager.root_scope().attach_node(&node_b).expect("b");
        let _ = node_a.request_focus();
        let k = Key::Named(NamedKey::Enter);
        let _ = manager.dispatch_key_event(&key_event(
            KeyState::Down(KeyPress::First),
            k.clone(),
            Code::Enter,
        ));
        let _ = node_b.request_focus();
        let _reg_ac = node_a.register_on_key_cancel(Rc::new(|_| {
            panic!("cancel-before-trace");
        }));

        let mut ime_down = key_event(KeyState::Down(KeyPress::First), k, Code::Enter);
        ime_down.composition = ImeComposition::Active;
        flui_testing::log_capture::disarm_interest_cache();
        let failed = catch_unwind(AssertUnwindSafe(|| {
            tracing::subscriber::with_default(PanickingTraceSubscriber, || {
                let _ = manager.dispatch_key_event(&ime_down);
            });
        }));
        let err = failed.expect_err("earlier cancel panic must propagate over tracing panic");
        assert_eq!(payload_text(err.as_ref()), Some("cancel-before-trace"));
    }
}

#[test]
fn public_linear_traversal_uses_linear_step_for_groups_overrides_and_units() {
    // Subcase A: `ClosedLoop` traversal group must wrap via `next_focus()` and
    // `focus_next_in_scope()` instead of escaping to sibling `outside`.
    {
        let manager = FocusManager::new();
        let group = FocusNode::with_debug_label("group");
        let a = FocusNode::with_debug_label("a");
        let b = FocusNode::with_debug_label("b");
        let outside = FocusNode::with_debug_label("outside");
        a.set_rect(Rect::from_xywh(0.0, 0.0, 10.0, 10.0));
        b.set_rect(Rect::from_xywh(20.0, 0.0, 10.0, 10.0));
        outside.set_rect(Rect::from_xywh(40.0, 0.0, 10.0, 10.0));

        let _att_g = manager.root_scope().attach_node(&group).expect("group");
        let _att_a = group.attach_node(&a).expect("a");
        let _att_b = group.attach_node(&b).expect("b");
        let _att_out = manager.root_scope().attach_node(&outside).expect("outside");
        let _grp = group.register_traversal_group(
            Rc::new(ReadingOrderPolicy),
            TraversalEdgeBehavior::ClosedLoop,
        );

        let _ = b.request_focus();
        assert!(b.next_focus());
        assert!(
            a.has_primary_focus(),
            "FocusNode::next_focus must wrap inside ClosedLoop traversal group instead of escaping to outside"
        );

        let _ = b.request_focus();
        assert!(manager.root_scope().focus_next_in_scope(&b));
        assert!(
            a.has_primary_focus(),
            "FocusScopeNode::focus_next_in_scope must wrap inside ClosedLoop traversal group"
        );
    }

    // Subcase B: `FocusTraversalOverrides` must be honored by `next_focus()` / `previous_focus()`
    // and `focus_next_in_scope()` / `focus_previous_in_scope()`.
    {
        let manager = FocusManager::new();
        let a = FocusNode::with_debug_label("a");
        let b = FocusNode::with_debug_label("b");
        let c = FocusNode::with_debug_label("c");
        a.set_rect(Rect::from_xywh(0.0, 0.0, 10.0, 10.0));
        b.set_rect(Rect::from_xywh(20.0, 0.0, 10.0, 10.0));
        c.set_rect(Rect::from_xywh(40.0, 0.0, 10.0, 10.0));

        let _att_a = manager.root_scope().attach_node(&a).expect("a");
        let _att_b = manager.root_scope().attach_node(&b).expect("b");
        let _att_c = manager.root_scope().attach_node(&c).expect("c");
        let _ovr_a =
            a.register_traversal_overrides(FocusTraversalOverrides::default().with_next(&c));
        let _ovr_c =
            c.register_traversal_overrides(FocusTraversalOverrides::default().with_previous(&a));

        let _ = a.request_focus();
        assert!(a.next_focus());
        assert!(
            c.has_primary_focus(),
            "FocusNode::next_focus must honor FocusTraversalOverrides"
        );
        assert!(c.previous_focus());
        assert!(
            a.has_primary_focus(),
            "FocusNode::previous_focus must honor FocusTraversalOverrides"
        );
        assert!(manager.root_scope().focus_previous_in_scope(&c));
        assert!(
            a.has_primary_focus(),
            "FocusScopeNode::focus_previous_in_scope must honor FocusTraversalOverrides"
        );
    }

    // Subcase C: `previous_focus()` and `next_focus()` from inside a traversal unit must lift to
    // the unit instead of trapping Shift+Tab back onto `row0`.
    {
        let manager = FocusManager::new();
        let before = FocusNode::with_debug_label("before");
        let list = FocusNode::with_debug_label("list");
        let row0 = FocusNode::with_debug_label("row0");
        let after = FocusNode::with_debug_label("after");
        before.set_rect(Rect::from_xywh(0.0, 0.0, 100.0, 10.0));
        list.set_rect(Rect::from_xywh(0.0, 20.0, 100.0, 10.0));
        row0.set_rect(Rect::from_xywh(0.0, 20.0, 100.0, 10.0));
        after.set_rect(Rect::from_xywh(0.0, 100.0, 100.0, 10.0));

        let _att_before = manager.root_scope().attach_node(&before).expect("before");
        let _att_list = manager.root_scope().attach_node(&list).expect("list");
        let _att_row0 = list.attach_node(&row0).expect("row0");
        let _att_after = manager.root_scope().attach_node(&after).expect("after");
        let row0_entry = Rc::clone(&row0);
        let _entry = list
            .register_traversal_entry(Rc::new(move || EntryTarget::Node(Rc::clone(&row0_entry))));

        let _ = row0.request_focus();
        assert!(row0.previous_focus());
        assert!(
            before.has_primary_focus(),
            "FocusNode::previous_focus from inside a traversal unit must exit to `before`"
        );

        let _ = row0.request_focus();
        assert!(row0.next_focus());
        assert!(
            after.has_primary_focus(),
            "FocusNode::next_focus from inside a traversal unit must advance to `after`"
        );
    }

    // Subcase D: Explicit non-primary cursors, scope-as-cursor, orphan settlement, sibling scope
    // boundary enforcement, closed managers, and unbound scopes.
    {
        let manager = FocusManager::new();
        let scope_a = FocusScopeNode::with_debug_label("scope_a");
        let scope_b = FocusScopeNode::with_debug_label("scope_b");
        let a1 = FocusNode::with_debug_label("a1");
        let a2 = FocusNode::with_debug_label("a2");
        let a3 = FocusNode::with_debug_label("a3");
        let b1 = FocusNode::with_debug_label("b1");
        let b2 = FocusNode::with_debug_label("b2");
        a1.set_rect(Rect::from_xywh(0.0, 0.0, 10.0, 10.0));
        a2.set_rect(Rect::from_xywh(20.0, 0.0, 10.0, 10.0));
        a3.set_rect(Rect::from_xywh(40.0, 0.0, 10.0, 10.0));
        b1.set_rect(Rect::from_xywh(0.0, 20.0, 10.0, 10.0));
        b2.set_rect(Rect::from_xywh(20.0, 20.0, 10.0, 10.0));

        let _sa = manager
            .root_scope()
            .attach_node(scope_a.as_focus_node())
            .expect("sa");
        let _sb = manager
            .root_scope()
            .attach_node(scope_b.as_focus_node())
            .expect("sb");
        let att_a1 = scope_a.attach_node(&a1).expect("a1");
        let _a2 = scope_a.attach_node(&a2).expect("a2");
        let _a3 = scope_a.attach_node(&a3).expect("a3");
        let _b1 = scope_b.attach_node(&b1).expect("b1");
        let _b2 = scope_b.attach_node(&b2).expect("b2");

        // Explicit non-primary cursor with nothing focused (and with another node focused).
        assert!(a2.next_focus());
        assert!(
            a3.has_primary_focus(),
            "next_focus on an explicit non-primary cursor must advance from that cursor"
        );
        assert!(scope_a.focus_previous_in_scope(&a2));
        assert!(
            a1.has_primary_focus(),
            "focus_previous_in_scope on a non-primary cursor must step backward from that cursor"
        );

        // Sibling scope isolation: `scope_b` must reject cursor `a1` living in `scope_a`.
        assert!(
            !scope_b.focus_next_in_scope(&a1),
            "focus_next_in_scope must reject cursors outside the receiver scope"
        );
        assert!(a1.has_primary_focus());

        // Cross-manager rejection without invoking the other manager's callbacks.
        let other_mgr = FocusManager::new();
        let other_node = FocusNode::with_debug_label("other");
        let _att_other = other_mgr
            .root_scope()
            .attach_node(&other_node)
            .expect("other");
        let other_rect_calls = Rc::new(Cell::new(0_u32));
        let other_rect_cb = Rc::clone(&other_rect_calls);
        let _reg = other_node.register_position(Rc::new(Placed(move || {
            other_rect_cb.set(other_rect_cb.get() + 1);
            Some(Rect::from_xywh(0.0, 0.0, 10.0, 10.0))
        })));
        assert!(!scope_b.focus_next_in_scope(&other_node));
        assert_eq!(other_rect_calls.get(), 0);

        // Passing the scope's own backing node as cursor enters its first candidate.
        assert!(scope_b.focus_next_in_scope(scope_b.as_focus_node()));
        assert!(b1.has_primary_focus());

        // Orphaned primary is settled before stepping when calling `focus_next_in_scope`: use
        // `Stop` edge on `scope_b` so the step itself is a no-op (`false`), proving settlement
        // happened inside `focus_in_scope` rather than from a subsequent commit.
        scope_b.set_traversal_edge_behavior(TraversalEdgeBehavior::Stop);
        let _ = a1.request_focus();
        assert_eq!(att_a1.detach(), FocusDetachOutcome::Detached);
        assert!(manager.has_orphaned_focus());
        assert!(!scope_b.focus_next_in_scope(&b2));
        assert!(!manager.has_orphaned_focus());
        assert!(
            a2.has_primary_focus(),
            "focus_next_in_scope must settle orphaned primary to a2 even when the step stops"
        );

        // Withdrawn manager returns false without running positions on attached children.
        let b1_rect_calls = Rc::new(Cell::new(0_u32));
        let b1_rect_cb = Rc::clone(&b1_rect_calls);
        let _reg_b1 = b1.register_position(Rc::new(Placed(move || {
            b1_rect_cb.set(b1_rect_cb.get() + 1);
            Some(Rect::from_xywh(0.0, 20.0, 10.0, 10.0))
        })));
        withdraw_focus(&manager);
        assert!(!scope_b.focus_next_in_scope(&b1));
        assert_eq!(
            b1_rect_calls.get(),
            0,
            "withdrawn manager must not invoke positions during focus_next_in_scope"
        );
        close_focus(&manager, CloseMode::Ordinary);
        assert!(!scope_b.focus_next_in_scope(&b1));

        // Unbound scope supports `focus_next_in_scope` / `focus_previous_in_scope` and rejects
        // foreign cursors.
        let unbound = FocusScopeNode::with_debug_label("unbound");
        let u1 = FocusNode::with_debug_label("u1");
        let u2 = FocusNode::with_debug_label("u2");
        let foreign = FocusNode::with_debug_label("foreign");
        u1.set_rect(Rect::from_xywh(0.0, 0.0, 10.0, 10.0));
        u2.set_rect(Rect::from_xywh(20.0, 0.0, 10.0, 10.0));
        let _u1 = unbound.attach_node(&u1).expect("u1");
        let _u2 = unbound.attach_node(&u2).expect("u2");
        assert!(!unbound.focus_next_in_scope(&foreign));
        assert!(unbound.focus_next_in_scope(&u1));
        assert!(unbound.focus_previous_in_scope(&u2));
    }

    // Subcase E: `linear_step` discards a step when a policy callback reparents `current` to a
    // sibling scope; `focus_in_scope` re-verifies manager ownership if `settle_orphaned_focus`
    // moves the scope to a second manager; and `focus_next` / `focus_in_direction` stop when
    // `settle_orphaned_focus` withdraws the manager.
    {
        #[derive(Debug)]
        struct ReparentingPolicy {
            target_scope: Rc<FocusScopeNode>,
            node: Rc<FocusNode>,
        }
        impl FocusTraversalPolicy for ReparentingPolicy {
            fn order(&self, _nodes: &mut [Rc<FocusNode>]) {
                let _ = self.target_scope.adopt_node(&self.node);
            }
        }

        let manager = FocusManager::new();
        let scope_a = FocusScopeNode::with_debug_label("scope_a");
        let scope_b = FocusScopeNode::with_debug_label("scope_b");
        let a1 = FocusNode::with_debug_label("a1");
        let a2 = FocusNode::with_debug_label("a2");
        let b1 = FocusNode::with_debug_label("b1");
        let _sa = manager
            .root_scope()
            .attach_node(scope_a.as_focus_node())
            .expect("sa");
        let _sb = manager
            .root_scope()
            .attach_node(scope_b.as_focus_node())
            .expect("sb");
        let _a1 = scope_a.attach_node(&a1).expect("a1");
        let _a2 = scope_a.attach_node(&a2).expect("a2");
        let _b1 = scope_b.attach_node(&b1).expect("b1");
        scope_a.set_traversal_policy(Rc::new(ReparentingPolicy {
            target_scope: Rc::clone(&scope_b),
            node: Rc::clone(&a1),
        }));

        let _ = a1.request_focus();
        assert!(
            !scope_a.focus_next_in_scope(&a1),
            "linear_step must discard a step when policy callback reparented current out of scope_a"
        );
        assert!(
            a1.has_primary_focus(),
            "focus must stay on reparented a1 rather than jumping back to a2 in scope_a"
        );
    }
    {
        // If `settle_orphaned_focus` inside `focus_in_scope` moves `scope` to `manager2`,
        // `focus_in_scope` must return `false` without invoking `c`'s position under
        // `manager1`.
        let manager1 = FocusManager::new();
        let manager2 = FocusManager::new();
        let orphan = FocusNode::with_debug_label("orphan");
        let scope = FocusScopeNode::with_debug_label("moving_scope");
        let c = FocusNode::with_debug_label("c");
        let att_orphan = manager1.root_scope().attach_node(&orphan).expect("orphan");
        let att_scope = manager1
            .root_scope()
            .attach_node(scope.as_focus_node())
            .expect("scope");
        let _att_c = scope.attach_node(&c).expect("c");

        let rect_calls = Rc::new(Cell::new(0_u32));
        let rect_cb = Rc::clone(&rect_calls);
        let _rect = c.register_position(Rc::new(Placed(move || {
            rect_cb.set(rect_cb.get() + 1);
            Some(Rect::from_xywh(0.0, 0.0, 10.0, 10.0))
        })));

        let _ = orphan.request_focus();
        let att_scope_slot = Rc::new(RefCell::new(Some(att_scope)));
        let att_scope_cb = Rc::clone(&att_scope_slot);
        let att_scope_m2 = Rc::new(RefCell::new(None));
        let att_scope_m2_cb = Rc::clone(&att_scope_m2);
        let scope_cb = Rc::clone(&scope);
        let manager2_cb = Rc::clone(&manager2);
        let _sub = manager1.listen(move |_, _| {
            if let Some(att) = att_scope_cb.borrow_mut().take() {
                assert_eq!(att.detach(), FocusDetachOutcome::Detached);
                let new_att = manager2_cb
                    .root_scope()
                    .attach_node(scope_cb.as_focus_node())
                    .expect("attach to manager2");
                *att_scope_m2_cb.borrow_mut() = Some(new_att);
            }
        });

        assert_eq!(att_orphan.detach(), FocusDetachOutcome::Detached);
        assert!(!scope.focus_next_in_scope(scope.as_focus_node()));
        assert_eq!(
            rect_calls.get(),
            0,
            "focus_in_scope must not run traversal callbacks under stale manager1 after scope moved to manager2"
        );
    }
    {
        // Withdrawing the manager inside `settle_orphaned_focus` stops `focus_next` and
        // `focus_in_direction` from running policy callbacks afterward.
        for directional in [false, true] {
            let manager = FocusManager::new();
            let orphan = FocusNode::with_debug_label("orphan");
            let keep = FocusNode::with_debug_label("keep");
            let att_orphan = manager.root_scope().attach_node(&orphan).expect("orphan");
            let _att_keep = manager.root_scope().attach_node(&keep).expect("keep");
            let rect_calls = Rc::new(Cell::new(0_u32));
            let rect_cb = Rc::clone(&rect_calls);
            let _rect = keep.register_position(Rc::new(Placed(move || {
                rect_cb.set(rect_cb.get() + 1);
                Some(Rect::from_xywh(0.0, 0.0, 10.0, 10.0))
            })));
            let _ = orphan.request_focus();
            let mgr_cb = Rc::clone(&manager);
            let _sub = manager.listen(move |_, _| withdraw_focus(&mgr_cb));

            assert_eq!(att_orphan.detach(), FocusDetachOutcome::Detached);
            rect_calls.set(0);
            let moved = if directional {
                manager.focus_in_direction(FocusDirection::Right)
            } else {
                manager.focus_next()
            };
            assert!(!moved);
            assert_eq!(
                rect_calls.get(),
                0,
                "post-settle withdrawal must prevent further traversal callbacks (directional={directional})"
            );
        }
    }
}

type OrderHook = Box<dyn Fn(&mut [Rc<FocusNode>])>;

struct CallbackPolicy {
    on_order: RefCell<Option<OrderHook>>,
}

impl std::fmt::Debug for CallbackPolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CallbackPolicy").finish_non_exhaustive()
    }
}

impl CallbackPolicy {
    fn new(hook: impl Fn(&mut [Rc<FocusNode>]) + 'static) -> Rc<Self> {
        Rc::new(Self {
            on_order: RefCell::new(Some(Box::new(hook))),
        })
    }
}

impl FocusTraversalPolicy for CallbackPolicy {
    fn order(&self, nodes: &mut [Rc<FocusNode>]) {
        if let Some(hook) = self.on_order.borrow().as_ref() {
            hook(nodes);
        }
    }
}

fn rect_at(x: f64, y: f64) -> Rect<f64> {
    Rect::from_xywh(x, y, 40.0, 40.0)
}

#[test]
fn directional_step_discards_stale_step_on_reparent_detach_withdraw_and_leave_view() {
    // Subcase A: `FocusPosition` reparents `current` OR an ancestor container of `current`
    // into sibling `scope_b`. Reparenting the ancestor keeps `current.attachment_generation()`
    // unchanged, pinning the `selected_boundary` ancestor check directly.
    for reparent_ancestor in [false, true] {
        let manager = FocusManager::new();
        let scope_a = FocusScopeNode::with_debug_label("scope_a");
        scope_a.set_traversal_edge_behavior(TraversalEdgeBehavior::ClosedLoop);
        let scope_b = FocusScopeNode::with_debug_label("scope_b");
        scope_b.set_traversal_edge_behavior(TraversalEdgeBehavior::ClosedLoop);
        let _att_a = manager
            .root_scope()
            .attach_node(scope_a.as_focus_node())
            .expect("a");
        let _att_b = manager
            .root_scope()
            .attach_node(scope_b.as_focus_node())
            .expect("b");

        let holder = FocusNode::with_debug_label("holder");
        holder.set_can_request_focus(false);
        let _att_holder = scope_a.attach_node(&holder).expect("holder");
        let a1 = FocusNode::with_debug_label("a1");
        let a2 = FocusNode::with_debug_label("a2");
        let _att_a1 = holder.attach_node(&a1).expect("a1");
        let _att_a2 = scope_a.attach_node(&a2).expect("a2");
        let _r1 = a1.register_position(Rc::new(RectOnly(|| Some(rect_at(0.0, 0.0)))));
        let to_move = if reparent_ancestor {
            Rc::clone(&holder)
        } else {
            Rc::clone(&a1)
        };
        let scope_b_cb = Rc::clone(&scope_b);
        let reparented = Rc::new(RefCell::new(None));
        let reparented_cb = Rc::clone(&reparented);
        let _r2 = a2.register_position(Rc::new(RectOnly(move || {
            if reparented_cb.borrow().is_none() {
                let moved = scope_b_cb.adopt_node(&to_move).expect("adopt into scope_b");
                *reparented_cb.borrow_mut() = Some(moved);
            }
            Some(rect_at(100.0, 0.0))
        })));

        let _ = a1.request_focus();
        assert!(a1.has_primary_focus());
        let moved = manager.focus_in_direction(FocusDirection::Right);
        assert!(
            !moved,
            "reparent_ancestor={reparent_ancestor}: directional_step must discard step once current left scope_a"
        );
        assert!(
            manager
                .primary_focus()
                .is_some_and(|focused| Rc::ptr_eq(&focused, &a1)),
            "reparent_ancestor={reparent_ancestor}: focus must stay on a1 in scope_b"
        );
    }

    // Subcase B: `FocusPosition` detaches `current` (leaving an OrphanMarker and
    // `primary_focus == Some(a1)`). `focus_in_direction` must return `false`.
    {
        let manager = FocusManager::new();
        let scope_a = FocusScopeNode::with_debug_label("scope_a");
        let _att_a = manager
            .root_scope()
            .attach_node(scope_a.as_focus_node())
            .expect("a");

        let a1 = FocusNode::with_debug_label("a1");
        let a2 = FocusNode::with_debug_label("a2");
        let att_a1 = Rc::new(RefCell::new(Some(scope_a.attach_node(&a1).expect("a1"))));
        let _att_a2 = scope_a.attach_node(&a2).expect("a2");
        let _r1 = a1.register_position(Rc::new(RectOnly(|| Some(rect_at(0.0, 0.0)))));
        let att_a1_cb = Rc::clone(&att_a1);
        let _r2 = a2.register_position(Rc::new(RectOnly(move || {
            if let Some(att) = att_a1_cb.borrow_mut().take() {
                let _ = att.detach();
            }
            Some(rect_at(100.0, 0.0))
        })));

        let _ = a1.request_focus();
        assert!(a1.has_primary_focus());
        let moved = manager.focus_in_direction(FocusDirection::Right);
        assert!(
            !moved,
            "directional_step must discard step after the position detached current"
        );
        assert!(
            manager
                .primary_focus()
                .is_some_and(|focused| Rc::ptr_eq(&focused, &a1)),
            "detached current must remain orphaned for settlement instead of jumping to a2"
        );
    }

    // Subcase C: `LeaveView` boundary escape (both direct node reparent and ancestor
    // container reparent, pinning `selected_boundary` on `LeaveView`).
    for reparent_ancestor in [false, true] {
        let manager = FocusManager::new();
        let scope_a = FocusScopeNode::with_debug_label("scope_a");
        scope_a.set_traversal_edge_behavior(TraversalEdgeBehavior::LeaveView);
        let scope_b = FocusScopeNode::with_debug_label("scope_b");
        scope_b.set_traversal_edge_behavior(TraversalEdgeBehavior::Stop);
        let _att_a = manager
            .root_scope()
            .attach_node(scope_a.as_focus_node())
            .expect("a");
        let _att_b = manager
            .root_scope()
            .attach_node(scope_b.as_focus_node())
            .expect("b");

        let holder = FocusNode::with_debug_label("holder");
        holder.set_can_request_focus(false);
        let _att_holder = scope_a.attach_node(&holder).expect("holder");
        let a1 = FocusNode::with_debug_label("a1");
        let _att_a1 = holder.attach_node(&a1).expect("a1");
        let to_move = if reparent_ancestor {
            Rc::clone(&holder)
        } else {
            Rc::clone(&a1)
        };
        let scope_b_cb = Rc::clone(&scope_b);
        let reparented = Rc::new(RefCell::new(None));
        let reparented_cb = Rc::clone(&reparented);
        let _r1 = a1.register_position(Rc::new(RectOnly(move || {
            if reparented_cb.borrow().is_none() {
                let moved = scope_b_cb.adopt_node(&to_move).expect("adopt into scope_b");
                *reparented_cb.borrow_mut() = Some(moved);
            }
            Some(rect_at(0.0, 0.0))
        })));

        let _ = a1.request_focus();
        assert!(a1.has_primary_focus());
        let moved = manager.focus_in_direction(FocusDirection::Right);
        assert!(
            !moved,
            "reparent_ancestor={reparent_ancestor}: LeaveView step must be discarded once current left scope_a"
        );
        assert!(
            manager
                .primary_focus()
                .is_some_and(|focused| Rc::ptr_eq(&focused, &a1)),
            "reparent_ancestor={reparent_ancestor}: a1 inside Stop scope_b must remain focused"
        );
    }

    // Subcase D: `FocusPosition` withdraws the manager; `target`'s `TraversalEntry`
    // must never run on a withdrawn manager.
    {
        let manager = FocusManager::new();
        let scope_a = FocusScopeNode::with_debug_label("scope_a");
        let _att_a = manager
            .root_scope()
            .attach_node(scope_a.as_focus_node())
            .expect("a");

        let a1 = FocusNode::with_debug_label("a1");
        let a2 = FocusNode::with_debug_label("a2");
        let _att_a1 = scope_a.attach_node(&a1).expect("a1");
        let _att_a2 = scope_a.attach_node(&a2).expect("a2");
        let entry_calls = Rc::new(Cell::new(0_u32));
        let entry_calls_cb = Rc::clone(&entry_calls);
        let a2_entry = Rc::clone(&a2);
        let _entry_reg = a2.register_traversal_entry(Rc::new(move || {
            entry_calls_cb.set(entry_calls_cb.get() + 1);
            EntryTarget::Node(Rc::clone(&a2_entry))
        }));
        let _r1 = a1.register_position(Rc::new(RectOnly(|| Some(rect_at(0.0, 0.0)))));
        let mgr_cb = Rc::clone(&manager);
        let _r2 = a2.register_position(Rc::new(RectOnly(move || {
            withdraw_focus(&mgr_cb);
            Some(rect_at(100.0, 0.0))
        })));

        let _ = a1.request_focus();
        assert!(a1.has_primary_focus());
        let moved = manager.focus_in_direction(FocusDirection::Right);
        assert!(
            !moved,
            "directional_step must abort after manager withdrawal"
        );
        assert_eq!(
            entry_calls.get(),
            0,
            "TraversalEntry must not be invoked on a withdrawn FocusManager"
        );
    }

    // Subcase E: `FocusPosition` bounces focus away and back (`a1 -> b1 -> a1`),
    // advancing `manager.transitions()`. `directional_step` must discard the stale step.
    {
        let manager = FocusManager::new();
        let scope_a = FocusScopeNode::with_debug_label("scope_a");
        let _att_a = manager
            .root_scope()
            .attach_node(scope_a.as_focus_node())
            .expect("a");

        let a1 = FocusNode::with_debug_label("a1");
        let a2 = FocusNode::with_debug_label("a2");
        let b1 = FocusNode::with_debug_label("b1");
        let _att_a1 = scope_a.attach_node(&a1).expect("a1");
        let _att_a2 = scope_a.attach_node(&a2).expect("a2");
        let _att_b1 = manager.root_scope().attach_node(&b1).expect("b1");
        let _r1 = a1.register_position(Rc::new(RectOnly(|| Some(rect_at(0.0, 0.0)))));
        let a1_cb = Rc::clone(&a1);
        let b1_cb = Rc::clone(&b1);
        let bounced = Cell::new(false);
        let _r2 = a2.register_position(Rc::new(RectOnly(move || {
            if !bounced.replace(true) {
                let _ = b1_cb.request_focus();
                let _ = a1_cb.request_focus();
            }
            Some(rect_at(100.0, 0.0))
        })));

        let _ = a1.request_focus();
        assert!(a1.has_primary_focus());
        let moved = manager.focus_in_direction(FocusDirection::Right);
        assert!(
            !moved,
            "directional_step must discard step after intervening focus transitions"
        );
        assert!(
            manager
                .primary_focus()
                .is_some_and(|focused| Rc::ptr_eq(&focused, &a1))
        );
    }

    // Subcase F: Inside an already-preserving context (a `Drop` guard during an active
    // unwind), `directional_step` must stop before searching boundaries even when static
    // rects are present (`if failure.preserving() { break; }`).
    {
        let manager = FocusManager::new();
        let inner = FocusScopeNode::with_debug_label("inner");
        inner.set_traversal_edge_behavior(TraversalEdgeBehavior::ParentScope);
        let _att_inner = manager
            .root_scope()
            .attach_node(inner.as_focus_node())
            .expect("inner");

        let a1 = FocusNode::with_debug_label("a1");
        let outer_node = FocusNode::with_debug_label("outer_node");
        let _att_a1 = inner.attach_node(&a1).expect("a1");
        let _att_outer = manager
            .root_scope()
            .attach_node(&outer_node)
            .expect("outer");
        a1.set_rect(rect_at(0.0, 0.0));
        outer_node.set_rect(rect_at(100.0, 0.0));

        let _ = a1.request_focus();
        assert!(a1.has_primary_focus());

        struct UnwindDirectionalStep {
            manager: Rc<FocusManager>,
            moved: Rc<Cell<Option<bool>>>,
        }
        impl Drop for UnwindDirectionalStep {
            fn drop(&mut self) {
                self.moved
                    .set(Some(self.manager.focus_in_direction(FocusDirection::Right)));
            }
        }

        let moved = Rc::new(Cell::new(None));
        let moved_cb = Rc::clone(&moved);
        let mgr_cb = Rc::clone(&manager);
        let failed = catch_unwind(AssertUnwindSafe(move || {
            let _guard = UnwindDirectionalStep {
                manager: mgr_cb,
                moved: moved_cb,
            };
            panic!("outer-unwind");
        }));
        assert_eq!(
            payload_text(failed.expect_err("outer panic").as_ref()),
            Some("outer-unwind")
        );
        assert_eq!(
            moved.get(),
            Some(false),
            "directional_step must break out of boundary search while preserving an unwind"
        );
        assert!(
            manager
                .primary_focus()
                .is_some_and(|focused| Rc::ptr_eq(&focused, &a1)),
            "focus must stay on a1 instead of moving to outer_node during an unwind"
        );
    }
}

#[test]
fn linear_step_none_validates_post_callback_and_group_skips_ineligible() {
    // Subcase A: `current == None` with `root_scope`'s policy explicitly focusing `b1`
    // in `scope_b`. `manager.focus_next()` must NOT overwrite `b1` with `a1`.
    {
        let manager = FocusManager::new();
        let scope_a = FocusScopeNode::with_debug_label("scope_a");
        let scope_b = FocusScopeNode::with_debug_label("scope_b");
        let _att_a = manager
            .root_scope()
            .attach_node(scope_a.as_focus_node())
            .expect("a");
        let _att_b = manager
            .root_scope()
            .attach_node(scope_b.as_focus_node())
            .expect("b");

        let a1 = FocusNode::with_debug_label("a1");
        let b1 = FocusNode::with_debug_label("b1");
        let _att_a1 = scope_a.attach_node(&a1).expect("a1");
        let _att_b1 = scope_b.attach_node(&b1).expect("b1");

        let b1_cb = Rc::clone(&b1);
        manager
            .root_scope()
            .set_traversal_policy(CallbackPolicy::new(move |_| {
                let _ = b1_cb.request_focus();
            }));

        assert!(manager.primary_focus().is_none());
        let moved = manager.focus_next();
        assert!(
            !moved,
            "linear_step(None) must discard step once policy moved focus to b1"
        );
        assert!(
            manager
                .primary_focus()
                .is_some_and(|focused| Rc::ptr_eq(&focused, &b1)),
            "focus set by policy must not be overwritten by stale first-candidate step"
        );
    }

    // Subcase B: `scope_a`'s policy moves `a1` into `scope_b` while `a2` stays in `scope_a`.
    // `resolve_traversal_with_cache`'s `in_scope` skips `a1` and focuses `a2`.
    {
        let manager = FocusManager::new();
        let scope_a = FocusScopeNode::with_debug_label("scope_a");
        scope_a.set_traversal_edge_behavior(TraversalEdgeBehavior::Stop);
        let scope_b = FocusScopeNode::with_debug_label("scope_b");
        let _att_a = manager
            .root_scope()
            .attach_node(scope_a.as_focus_node())
            .expect("a");
        let _att_b = manager
            .root_scope()
            .attach_node(scope_b.as_focus_node())
            .expect("b");

        let a1 = FocusNode::with_debug_label("a1");
        let a2 = FocusNode::with_debug_label("a2");
        let _att_a1 = scope_a.attach_node(&a1).expect("a1");
        let _att_a2 = scope_a.attach_node(&a2).expect("a2");

        let a1_cb = Rc::clone(&a1);
        let scope_b_cb = Rc::clone(&scope_b);
        let moved_att = Rc::new(RefCell::new(None));
        let moved_att_cb = Rc::clone(&moved_att);
        scope_a.set_traversal_policy(CallbackPolicy::new(move |_| {
            if moved_att_cb.borrow().is_none() {
                let att = scope_b_cb.adopt_node(&a1_cb).expect("adopt a1");
                *moved_att_cb.borrow_mut() = Some(att);
            }
        }));

        let moved = scope_a.focus_next_in_scope(scope_a.as_focus_node());
        assert!(moved, "scope_a must advance to remaining in-scope node a2");
        assert!(
            manager
                .primary_focus()
                .is_some_and(|focused| Rc::ptr_eq(&focused, &a2)),
            "scope_a must skip reparented a1 and focus a2"
        );
    }

    // Subcase B2: Direct `resolve_traversal` skips reparented candidate on `current == Some`
    // (Forward, Backward, and ClosedLoop wrap).
    for (forward, wrap) in [(true, false), (false, false), (true, true), (false, true)] {
        let manager = FocusManager::new();
        let scope_a = FocusScopeNode::with_debug_label("scope_a");
        scope_a.set_traversal_edge_behavior(TraversalEdgeBehavior::ClosedLoop);
        let scope_b = FocusScopeNode::with_debug_label("scope_b");
        let _att_a = manager
            .root_scope()
            .attach_node(scope_a.as_focus_node())
            .expect("a");
        let _att_b = manager
            .root_scope()
            .attach_node(scope_b.as_focus_node())
            .expect("b");

        let n0 = FocusNode::with_debug_label("n0");
        let n1 = FocusNode::with_debug_label("n1");
        let n2 = FocusNode::with_debug_label("n2");
        let _att_0 = scope_a.attach_node(&n0).expect("n0");
        let _att_1 = scope_a.attach_node(&n1).expect("n1");
        let _att_2 = scope_a.attach_node(&n2).expect("n2");

        let (start, victim, expected) = match (forward, wrap) {
            (true, false) => (&n0, &n1, &n2),
            (false, false) => (&n2, &n1, &n0),
            (true, true) => (&n2, &n0, &n1),
            (false, true) => (&n0, &n2, &n1),
        };
        let victim_cb = Rc::clone(victim);
        let scope_b_cb = Rc::clone(&scope_b);
        let moved_att = Rc::new(RefCell::new(None));
        let moved_att_cb = Rc::clone(&moved_att);
        scope_a.set_traversal_policy(CallbackPolicy::new(move |_| {
            if moved_att_cb.borrow().is_none() {
                let att = scope_b_cb.adopt_node(&victim_cb).expect("adopt victim");
                *moved_att_cb.borrow_mut() = Some(att);
            }
        }));

        let _ = start.request_focus();
        let moved = if forward {
            manager.focus_next()
        } else {
            manager.focus_previous()
        };
        assert!(
            moved,
            "forward={forward} wrap={wrap}: scope must skip reparented candidate"
        );
        assert!(
            manager
                .primary_focus()
                .is_some_and(|focused| Rc::ptr_eq(&focused, expected)),
            "forward={forward} wrap={wrap}: focus must land on expected in-scope node"
        );
    }

    // Subcase B3: `linear_step(None)` with empty `ParentScope` child reparented into
    // `branch_b` during `child_scope`'s policy (or detached during `branch_a`'s policy).
    for detach_in_parent in [false, true] {
        let manager = FocusManager::new();
        let branch_a = FocusScopeNode::with_debug_label("branch_a");
        let branch_b = FocusScopeNode::with_debug_label("branch_b");
        let child = FocusScopeNode::with_debug_label("child");
        child.set_traversal_edge_behavior(TraversalEdgeBehavior::ParentScope);
        let _att_a = manager
            .root_scope()
            .attach_node(branch_a.as_focus_node())
            .expect("a");
        let _att_b = manager
            .root_scope()
            .attach_node(branch_b.as_focus_node())
            .expect("b");
        let att_child = Rc::new(RefCell::new(Some(
            branch_a.attach_node(child.as_focus_node()).expect("child"),
        )));

        let target_a = FocusNode::with_debug_label("target_a");
        let target_b = FocusNode::with_debug_label("target_b");
        let _att_ta = branch_a.attach_node(&target_a).expect("ta");
        let _att_tb = branch_b.attach_node(&target_b).expect("tb");

        if detach_in_parent {
            let att_child_cb = Rc::clone(&att_child);
            branch_a.set_traversal_policy(CallbackPolicy::new(move |_| {
                if let Some(att) = att_child_cb.borrow_mut().take() {
                    let _ = att.detach();
                }
            }));
        } else {
            let child_node = Rc::clone(child.as_focus_node());
            let branch_b_cb = Rc::clone(&branch_b);
            let moved_att = Rc::new(RefCell::new(None));
            let moved_att_cb = Rc::clone(&moved_att);
            child.set_traversal_policy(CallbackPolicy::new(move |_| {
                if moved_att_cb.borrow().is_none() {
                    let att = branch_b_cb.adopt_node(&child_node).expect("adopt child");
                    *moved_att_cb.borrow_mut() = Some(att);
                }
            }));
        }

        let moved = child.focus_next_in_scope(child.as_focus_node());
        assert!(
            !moved,
            "detach_in_parent={detach_in_parent}: linear_step(None) must abort once origin scope moved or detached"
        );
        assert!(manager.primary_focus().is_none());
    }

    // Subcase B4: `linear_step(None)` after policy withdraws manager must not invoke `TraversalEntry`.
    {
        let manager = FocusManager::new();
        let scope_a = FocusScopeNode::with_debug_label("scope_a");
        let _att_a = manager
            .root_scope()
            .attach_node(scope_a.as_focus_node())
            .expect("a");

        let a1 = FocusNode::with_debug_label("a1");
        let _att_a1 = scope_a.attach_node(&a1).expect("a1");
        let entry_calls = Rc::new(Cell::new(0_u32));
        let entry_calls_cb = Rc::clone(&entry_calls);
        let a1_entry = Rc::clone(&a1);
        let _entry_reg = a1.register_traversal_entry(Rc::new(move || {
            entry_calls_cb.set(entry_calls_cb.get() + 1);
            EntryTarget::Node(Rc::clone(&a1_entry))
        }));
        let mgr_cb = Rc::clone(&manager);
        scope_a.set_traversal_policy(CallbackPolicy::new(move |_| {
            withdraw_focus(&mgr_cb);
        }));

        let moved = scope_a.focus_next_in_scope(scope_a.as_focus_node());
        assert!(!moved);
        assert_eq!(
            entry_calls.get(),
            0,
            "linear_step(None) must not invoke TraversalEntry after policy withdrew manager"
        );
    }

    // Subcase C: `Boundary::Group` skips ineligible or reparented-out-of-group candidates
    // across Forward, Backward, and ClosedLoop wrap directions.
    #[derive(Clone, Copy)]
    enum Mutation {
        SkipTraversal,
        Detach,
        ReparentOut,
    }
    for (forward, wrap, mutation) in [
        (true, false, Mutation::SkipTraversal),
        (true, false, Mutation::Detach),
        (true, false, Mutation::ReparentOut),
        (false, false, Mutation::SkipTraversal),
        (false, false, Mutation::ReparentOut),
        (true, true, Mutation::ReparentOut),
        (false, true, Mutation::ReparentOut),
    ] {
        let manager = FocusManager::new();
        let group = FocusNode::with_debug_label("group");
        let _att_g = manager.root_scope().attach_node(&group).expect("group");

        let n0 = FocusNode::with_debug_label("n0");
        let n1 = FocusNode::with_debug_label("n1");
        let n2 = FocusNode::with_debug_label("n2");
        let att_0 = Rc::new(RefCell::new(Some(group.attach_node(&n0).expect("n0"))));
        let att_1 = Rc::new(RefCell::new(Some(group.attach_node(&n1).expect("n1"))));
        let att_2 = Rc::new(RefCell::new(Some(group.attach_node(&n2).expect("n2"))));

        let (start, victim, victim_att, expected) = match (forward, wrap) {
            (true, false) => (&n0, &n1, &att_1, &n2),
            (false, false) => (&n2, &n1, &att_1, &n0),
            (true, true) => (&n2, &n0, &att_0, &n1),
            (false, true) => (&n0, &n2, &att_2, &n1),
        };
        let victim_cb = Rc::clone(victim);
        let victim_att_cb = Rc::clone(victim_att);
        let root_cb = Rc::clone(manager.root_scope());
        let reparented = Rc::new(RefCell::new(None));
        let reparented_cb = Rc::clone(&reparented);
        let _group_reg = group.register_traversal_group(
            CallbackPolicy::new(move |_| match mutation {
                Mutation::SkipTraversal => victim_cb.set_skip_traversal(true),
                Mutation::Detach => {
                    if let Some(att) = victim_att_cb.borrow_mut().take() {
                        let _ = att.detach();
                    }
                }
                Mutation::ReparentOut => {
                    if reparented_cb.borrow().is_none() {
                        let att = root_cb.adopt_node(&victim_cb).expect("adopt into root");
                        *reparented_cb.borrow_mut() = Some(att);
                    }
                }
            }),
            TraversalEdgeBehavior::ClosedLoop,
        );

        let _ = start.request_focus();
        assert!(start.has_primary_focus());
        let moved = if forward {
            manager.focus_next()
        } else {
            manager.focus_previous()
        };
        assert!(
            moved,
            "forward={forward} wrap={wrap}: Boundary::Group must skip ineligible/escaped candidate"
        );
        assert!(
            manager
                .primary_focus()
                .is_some_and(|focused| Rc::ptr_eq(&focused, expected)),
            "forward={forward} wrap={wrap}: focus must land on expected in-group node"
        );
    }
}

#[test]
fn settle_orphaned_focus_respects_callback_focus_and_filters_order() {
    // Subcase A: Settlement callback explicitly focuses `b1` (or calls `unfocus`).
    // `settle_orphaned_focus` must NOT overwrite that decision or call `a1`'s `TraversalEntry`.
    for unfocus_instead in [false, true] {
        let manager = FocusManager::new();
        let scope_a = FocusScopeNode::with_debug_label("scope_a");
        let scope_b = FocusScopeNode::with_debug_label("scope_b");
        let _att_a = manager
            .root_scope()
            .attach_node(scope_a.as_focus_node())
            .expect("a");
        let _att_b = manager
            .root_scope()
            .attach_node(scope_b.as_focus_node())
            .expect("b");

        let a1 = FocusNode::with_debug_label("a1");
        let a2 = FocusNode::with_debug_label("a2");
        let b1 = FocusNode::with_debug_label("b1");
        let _att_a1 = scope_a.attach_node(&a1).expect("a1");
        let att_a2 = scope_a.attach_node(&a2).expect("a2");
        let _att_b1 = scope_b.attach_node(&b1).expect("b1");

        let entry_calls = Rc::new(Cell::new(0_u32));
        let entry_calls_cb = Rc::clone(&entry_calls);
        let a1_entry = Rc::clone(&a1);
        let _entry_reg = a1.register_traversal_entry(Rc::new(move || {
            entry_calls_cb.set(entry_calls_cb.get() + 1);
            EntryTarget::Node(Rc::clone(&a1_entry))
        }));

        let mgr_cb = Rc::clone(&manager);
        let b1_cb = Rc::clone(&b1);
        scope_a.set_traversal_policy(CallbackPolicy::new(move |_| {
            if unfocus_instead {
                mgr_cb.unfocus();
            } else {
                let _ = b1_cb.request_focus();
            }
        }));

        let _ = a2.request_focus();
        assert!(a2.has_primary_focus());
        let _ = att_a2.detach();
        manager.settle_orphaned_focus();

        assert_eq!(
            entry_calls.get(),
            0,
            "successor TraversalEntry must not run once policy already settled focus"
        );
        if unfocus_instead {
            assert!(manager.primary_focus().is_none());
        } else {
            assert!(
                manager
                    .primary_focus()
                    .is_some_and(|focused| Rc::ptr_eq(&focused, &b1))
            );
        }
    }

    // Subcase A2: `successor`'s own `TraversalEntry` callback calls `b1.request_focus()`.
    {
        let manager = FocusManager::new();
        let scope_a = FocusScopeNode::with_debug_label("scope_a");
        let scope_b = FocusScopeNode::with_debug_label("scope_b");
        let _att_a = manager
            .root_scope()
            .attach_node(scope_a.as_focus_node())
            .expect("a");
        let _att_b = manager
            .root_scope()
            .attach_node(scope_b.as_focus_node())
            .expect("b");

        let a1 = FocusNode::with_debug_label("a1");
        let a2 = FocusNode::with_debug_label("a2");
        let b1 = FocusNode::with_debug_label("b1");
        let _att_a1 = scope_a.attach_node(&a1).expect("a1");
        let att_a2 = scope_a.attach_node(&a2).expect("a2");
        let _att_b1 = scope_b.attach_node(&b1).expect("b1");

        let a1_entry = Rc::clone(&a1);
        let b1_cb = Rc::clone(&b1);
        let _entry_reg = a1.register_traversal_entry(Rc::new(move || {
            let _ = b1_cb.request_focus();
            EntryTarget::Node(Rc::clone(&a1_entry))
        }));

        let _ = a2.request_focus();
        let _ = att_a2.detach();
        manager.settle_orphaned_focus();

        assert!(
            manager
                .primary_focus()
                .is_some_and(|focused| Rc::ptr_eq(&focused, &b1)),
            "successor TraversalEntry setting focus to b1 must not be overwritten by a1"
        );
    }

    // Subcase A3: `marker.unit()` path: focused child inside a traversal unit is detached,
    // and the unit's `TraversalEntry` callback calls `b1.request_focus()`.
    {
        let manager = FocusManager::new();
        let unit = FocusNode::with_debug_label("unit");
        let child = FocusNode::with_debug_label("child");
        let b1 = FocusNode::with_debug_label("b1");
        let _att_u = manager.root_scope().attach_node(&unit).expect("u");
        let att_c = unit.attach_node(&child).expect("c");
        let _att_b1 = manager.root_scope().attach_node(&b1).expect("b1");

        let unit_entry = Rc::clone(&unit);
        let b1_cb = Rc::clone(&b1);
        let _entry_reg = unit.register_traversal_entry(Rc::new(move || {
            let _ = b1_cb.request_focus();
            EntryTarget::Node(Rc::clone(&unit_entry))
        }));

        let _ = child.request_focus();
        let _ = att_c.detach();
        manager.settle_orphaned_focus();

        assert!(
            manager
                .primary_focus()
                .is_some_and(|focused| Rc::ptr_eq(&focused, &b1)),
            "marker.unit() TraversalEntry focusing b1 must not be overwritten"
        );
    }

    // Subcase B: Fallback `sorted_traversal_order(None)` where policy marks `a0`
    // `skip_traversal`, `can_request_focus(false)`, or reparents `a0` into `scope_b`.
    for mode in [0_u8, 1, 2] {
        let manager = FocusManager::new();
        let scope_a = FocusScopeNode::with_debug_label("scope_a");
        let scope_b = FocusScopeNode::with_debug_label("scope_b");
        let _att_a = manager
            .root_scope()
            .attach_node(scope_a.as_focus_node())
            .expect("a");
        let _att_b = manager
            .root_scope()
            .attach_node(scope_b.as_focus_node())
            .expect("b");

        let a0 = FocusNode::with_debug_label("a0");
        let a1 = FocusNode::with_debug_label("a1");
        let a2 = FocusNode::with_debug_label("a2");
        let _att_a0 = scope_a.attach_node(&a0).expect("a0");
        let _att_a1 = scope_a.attach_node(&a1).expect("a1");
        let att_a2 = scope_a.attach_node(&a2).expect("a2");

        let a0_cb = Rc::clone(&a0);
        let scope_b_cb = Rc::clone(&scope_b);
        let moved_att = Rc::new(RefCell::new(None));
        let moved_att_cb = Rc::clone(&moved_att);
        scope_a.set_traversal_policy(CallbackPolicy::new(move |_| match mode {
            0 => a0_cb.set_skip_traversal(true),
            1 => a0_cb.set_can_request_focus(false),
            _ => {
                if moved_att_cb.borrow().is_none() {
                    let att = scope_b_cb.adopt_node(&a0_cb).expect("adopt a0");
                    *moved_att_cb.borrow_mut() = Some(att);
                }
            }
        }));

        let _ = a2.request_focus();
        assert!(a2.has_primary_focus());
        let _ = att_a2.detach();
        manager.settle_orphaned_focus();

        assert!(
            manager
                .primary_focus()
                .is_some_and(|focused| Rc::ptr_eq(&focused, &a1)),
            "mode={mode}: settle_orphaned_focus must skip ineligible/escaped a0 and focus a1"
        );
    }

    // Subcase C: Detached child scope enters `Some((outer_scope, false))` (`preferred_first_focus`).
    // Verify both callback reparenting/detaching `node_a` (focusing `node_b`) and callback
    // explicitly focusing `sibling` (not overwritten).
    for mode in [0_u8, 1, 2] {
        let manager = FocusManager::new();
        let outer = FocusScopeNode::with_debug_label("outer");
        let inner = FocusScopeNode::with_debug_label("inner");
        let sibling_scope = FocusScopeNode::with_debug_label("sibling_scope");
        let _att_outer = manager
            .root_scope()
            .attach_node(outer.as_focus_node())
            .expect("outer");
        let att_inner = outer.attach_node(inner.as_focus_node()).expect("inner");
        let _att_sib = manager
            .root_scope()
            .attach_node(sibling_scope.as_focus_node())
            .expect("sib");

        let orphan = FocusNode::with_debug_label("orphan");
        let _att_orphan = inner.attach_node(&orphan).expect("orphan");
        let node_a = FocusNode::with_debug_label("node_a");
        let node_b = FocusNode::with_debug_label("node_b");
        let sib_node = FocusNode::with_debug_label("sib_node");
        let att_node_a = Rc::new(RefCell::new(Some(
            outer.attach_node(&node_a).expect("node_a"),
        )));
        let _att_node_b = outer.attach_node(&node_b).expect("node_b");
        let _att_sib_node = sibling_scope.attach_node(&sib_node).expect("sib_node");

        let node_a_cb = Rc::clone(&node_a);
        let att_node_a_cb = Rc::clone(&att_node_a);
        let sib_scope_cb = Rc::clone(&sibling_scope);
        let sib_node_cb = Rc::clone(&sib_node);
        let moved_att = Rc::new(RefCell::new(None));
        let moved_att_cb = Rc::clone(&moved_att);
        outer.set_traversal_policy(CallbackPolicy::new(move |_| match mode {
            0 => {
                if moved_att_cb.borrow().is_none() {
                    let att = sib_scope_cb.adopt_node(&node_a_cb).expect("adopt node_a");
                    *moved_att_cb.borrow_mut() = Some(att);
                }
            }
            1 => {
                if let Some(att) = att_node_a_cb.borrow_mut().take() {
                    let _ = att.detach();
                }
            }
            _ => {
                let _ = sib_node_cb.request_focus();
            }
        }));

        let _ = orphan.request_focus();
        let _ = att_inner.detach();
        manager.settle_orphaned_focus();

        let expected = if mode == 2 { &sib_node } else { &node_b };
        assert!(
            manager
                .primary_focus()
                .is_some_and(|focused| Rc::ptr_eq(&focused, expected)),
            "mode={mode}: preferred_first_focus settlement must respect scope membership and callback focus"
        );
    }

    // Subcase D: Recursive remembered child scope in `preferred_first_focus()` whose policy
    // reparents the remembered child scope into `sibling_scope` must not escape `outer`.
    {
        let manager = FocusManager::new();
        let outer = FocusScopeNode::with_debug_label("outer");
        let remembered_scope = FocusScopeNode::with_debug_label("remembered_scope");
        let dying_scope = FocusScopeNode::with_debug_label("dying_scope");
        let sibling_scope = FocusScopeNode::with_debug_label("sibling_scope");
        let _att_outer = manager
            .root_scope()
            .attach_node(outer.as_focus_node())
            .expect("outer");
        let _att_rem = outer
            .attach_node(remembered_scope.as_focus_node())
            .expect("remembered");
        let att_dying = outer
            .attach_node(dying_scope.as_focus_node())
            .expect("dying");
        let _att_sib = manager
            .root_scope()
            .attach_node(sibling_scope.as_focus_node())
            .expect("sib");

        let rem_leaf = FocusNode::with_debug_label("rem_leaf");
        let dying_leaf = FocusNode::with_debug_label("dying_leaf");
        let fallback_leaf = FocusNode::with_debug_label("fallback_leaf");
        let _att_rem_leaf = remembered_scope.attach_node(&rem_leaf).expect("rem_leaf");
        let _att_dying_leaf = dying_scope.attach_node(&dying_leaf).expect("dying_leaf");
        let _att_fallback = outer.attach_node(&fallback_leaf).expect("fallback");

        // Record `remembered_scope` in `outer`'s focus history, then move focus to
        // `dying_scope` and detach `dying_scope` so `outer.focused_child()` returns
        // `remembered_scope` while `remembered_scope` has no remembered leaf of its own
        // (detaching a temp leaf clears its history, or simply attach `rem_leaf` after).
        let temp_leaf = FocusNode::with_debug_label("temp_leaf");
        let att_temp = remembered_scope.attach_node(&temp_leaf).expect("temp");
        let _ = temp_leaf.request_focus();
        let _ = dying_leaf.request_focus();
        let _ = att_temp.detach();

        let rem_node = Rc::clone(remembered_scope.as_focus_node());
        let sib_cb = Rc::clone(&sibling_scope);
        let moved_att = Rc::new(RefCell::new(None));
        let moved_att_cb = Rc::clone(&moved_att);
        remembered_scope.set_traversal_policy(CallbackPolicy::new(move |_| {
            if moved_att_cb.borrow().is_none() {
                let att = sib_cb
                    .adopt_node(&rem_node)
                    .expect("adopt remembered_scope");
                *moved_att_cb.borrow_mut() = Some(att);
            }
        }));

        let _ = att_dying.detach();
        manager.settle_orphaned_focus();

        assert!(
            manager
                .primary_focus()
                .is_some_and(|focused| Rc::ptr_eq(&focused, &fallback_leaf)),
            "preferred_first_focus must reject recursive child scope target that escaped outer"
        );
    }
}

#[test]
fn reentrant_request_focus_on_resumed_scope_fulfills_pending_first_focus() {
    // Subcase A: Reentrant `scope.as_focus_node().request_focus()` from a focus listener
    // after `child` attached while `scope` was `FirstFocus::Left`.
    {
        let manager = FocusManager::new();
        let scope = FocusScopeNode::with_debug_label("scope");
        let other = FocusNode::with_debug_label("other");
        let _att_scope = manager
            .root_scope()
            .attach_node(scope.as_focus_node())
            .expect("scope");
        let _att_other = manager.root_scope().attach_node(&other).expect("other");

        assert!(scope.set_first_focus());
        assert!(scope.as_focus_node().has_primary_focus());

        let _ = other.request_focus();
        assert!(other.has_primary_focus());

        let child = FocusNode::with_debug_label("child");
        let _att_child = scope.attach_node(&child).expect("child");
        assert!(
            other.has_primary_focus(),
            "attaching child while scope is Left must not steal focus from other"
        );

        let scope_cb = Rc::clone(&scope);
        let restored = Rc::new(Cell::new(false));
        let restored_cb = Rc::clone(&restored);
        let _sub = other.subscribe(move || {
            if !restored_cb.replace(true) {
                let _ = scope_cb.as_focus_node().request_focus();
            }
        });

        other.unfocus();
        assert!(
            child.has_primary_focus(),
            "reentrant request_focus resuming Left scope must advance primary focus to child"
        );
    }

    // Subcase B: Non-reentrant `scope.as_focus_node().request_focus()` when a listener on
    // `other` panics on the `other -> scope` edge still advances focus to `child`.
    {
        let manager = FocusManager::new();
        let scope = FocusScopeNode::with_debug_label("scope");
        let other = FocusNode::with_debug_label("other");
        let _att_scope = manager
            .root_scope()
            .attach_node(scope.as_focus_node())
            .expect("scope");
        let _att_other = manager.root_scope().attach_node(&other).expect("other");

        assert!(scope.set_first_focus());
        let _ = other.request_focus();

        let child = FocusNode::with_debug_label("child");
        let _att_child = scope.attach_node(&child).expect("child");

        let fired = Rc::new(Cell::new(false));
        let fired_cb = Rc::clone(&fired);
        let _sub = other.subscribe(move || {
            if !fired_cb.replace(true) {
                std::panic::panic_any("other blur failed");
            }
        });

        let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = scope.as_focus_node().request_focus();
        }))
        .expect_err("blur listener panic must propagate");
        assert_eq!(payload.downcast_ref::<&str>(), Some(&"other blur failed"));
        assert!(
            child.has_primary_focus(),
            "listener panic on other -> scope must not strand primary focus on scope backing node"
        );
    }

    // Subcase C: Listener queues `scope` followed by `other2`; `other2` wins and `child`
    // does not steal focus back from `other2`.
    {
        let manager = FocusManager::new();
        let scope = FocusScopeNode::with_debug_label("scope");
        let other = FocusNode::with_debug_label("other");
        let other2 = FocusNode::with_debug_label("other2");
        let _att_scope = manager
            .root_scope()
            .attach_node(scope.as_focus_node())
            .expect("scope");
        let _att_other = manager.root_scope().attach_node(&other).expect("other");
        let _att_other2 = manager.root_scope().attach_node(&other2).expect("other2");

        assert!(scope.set_first_focus());
        let _ = other.request_focus();

        let child = FocusNode::with_debug_label("child");
        let _att_child = scope.attach_node(&child).expect("child");

        let scope_cb = Rc::clone(&scope);
        let other2_cb = Rc::clone(&other2);
        let fired = Rc::new(Cell::new(false));
        let fired_cb = Rc::clone(&fired);
        let _sub = other.subscribe(move || {
            if !fired_cb.replace(true) {
                let _ = scope_cb.as_focus_node().request_focus();
                let _ = other2_cb.request_focus();
            }
        });

        other.unfocus();
        assert!(
            other2.has_primary_focus(),
            "later queued transition must win over resumed scope's child"
        );
    }

    // Subcase D: Transition #32 (`REENTRANT_FOCUS_DRAIN_BUDGET`) resumes a `FirstFocus::Left`
    // scope at budget; the scope must keep its `Awaited` wait rather than settling it before
    // dropping the queued child transition.
    {
        let manager = FocusManager::new();
        let scope = FocusScopeNode::with_debug_label("budget_scope");
        let a = FocusNode::with_debug_label("budget_a");
        let b = FocusNode::with_debug_label("budget_b");
        let _att_scope = manager
            .root_scope()
            .attach_node(scope.as_focus_node())
            .expect("scope");
        let _att_a = manager.root_scope().attach_node(&a).expect("a");
        let _att_b = manager.root_scope().attach_node(&b).expect("b");

        assert!(scope.set_first_focus());
        let _ = a.request_focus();
        let child = FocusNode::with_debug_label("budget_child");
        let _att_child = scope.attach_node(&child).expect("child");

        let steps = Rc::new(Cell::new(0u32));
        let steps_a = Rc::clone(&steps);
        let a_cb = Rc::clone(&a);
        let b_cb = Rc::clone(&b);
        let scope_cb = Rc::clone(&scope);
        let _sub_a = a.subscribe(move || {
            if !a_cb.has_primary_focus() {
                return;
            }
            let n = steps_a.get() + 1;
            steps_a.set(n);
            if n < 32 {
                let _ = b_cb.request_focus();
            } else if n == 32 {
                let _ = scope_cb.as_focus_node().request_focus();
            }
        });
        let steps_b = Rc::clone(&steps);
        let a_from_b = Rc::clone(&a);
        let b_self = Rc::clone(&b);
        let scope_from_b = Rc::clone(&scope);
        let _sub_b = b.subscribe(move || {
            if !b_self.has_primary_focus() {
                return;
            }
            let n = steps_b.get() + 1;
            steps_b.set(n);
            if n < 32 {
                let _ = a_from_b.request_focus();
            } else if n == 32 {
                let _ = scope_from_b.as_focus_node().request_focus();
            }
        });

        let _ = b.request_focus();
        assert!(
            scope.as_focus_node().has_primary_focus(),
            "transition #32 parked focus on scope at the drain budget"
        );

        // Because `scope` kept `FirstFocus::Awaited`, attaching another child (or re-entering
        // later) still fulfills first focus instead of having lost the wait permanently.
        let late_child = FocusNode::with_debug_label("late_child");
        let _att_late = scope.attach_node(&late_child).expect("late_child");
        assert!(
            child.has_primary_focus(),
            "scope resumed at drain budget must keep its Awaited state intact"
        );
    }

    // Subcase E: Dropping the last external `Rc<FocusScopeNode>` with a panicking policy `Drop`
    // inside `fulfill_pending_first_focus` must retire `scope` under `round` without replacing
    // an earlier panic.
    {
        struct DroppingPolicy {
            scope_holder: RefCell<Option<Rc<FocusScopeNode>>>,
        }
        impl std::fmt::Debug for DroppingPolicy {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("DroppingPolicy")
            }
        }
        impl Drop for DroppingPolicy {
            fn drop(&mut self) {
                if !std::thread::panicking() {
                    std::panic::panic_any("policy drop panic");
                }
            }
        }
        impl FocusTraversalPolicy for DroppingPolicy {
            fn order(&self, _nodes: &mut [Rc<FocusNode>]) {
                // Drop the caller's last external strong reference to `FocusScopeNode` so the
                // local `scope` upgraded in `drain_pending_focus_transitions` becomes the sole
                // owner when `fulfill_pending_first_focus` returns, then raise panic #1.
                self.scope_holder.borrow_mut().take();
                std::panic::panic_any("policy order panic");
            }
        }

        let manager = FocusManager::new();
        let scope = FocusScopeNode::with_debug_label("dropping_scope");
        let other = FocusNode::with_debug_label("other");
        let _att_scope = manager
            .root_scope()
            .attach_node(scope.as_focus_node())
            .expect("scope");
        let _att_other = manager.root_scope().attach_node(&other).expect("other");

        assert!(scope.set_first_focus());
        let _ = other.request_focus();
        let child = FocusNode::with_debug_label("child");
        let _att_child = scope.attach_node(&child).expect("child");

        let scope_node = Rc::clone(scope.as_focus_node());
        let policy = Rc::new(DroppingPolicy {
            scope_holder: RefCell::new(Some(Rc::clone(&scope))),
        });
        scope.set_traversal_policy(policy);
        drop(scope);

        let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = scope_node.request_focus();
        }))
        .expect_err("first panic from policy::order must propagate");
        assert_eq!(
            payload.downcast_ref::<&str>(),
            Some(&"policy order panic"),
            "FocusScopeNode drop inside drain_pending_focus_transitions must not overwrite the first panic"
        );
    }
}

#[test]
fn unchanged_traversal_modality_flip_runs_in_active_focus_round() {
    // Subcase A: Panic in modality-flip listener inside `apply_focus_transition` does not
    // strand queued transitions in `pending_focus_transitions`.
    {
        let manager = FocusManager::new();
        let node_a = FocusNode::with_debug_label("a");
        let node_c = FocusNode::with_debug_label("c");
        let node_d = FocusNode::with_debug_label("d");
        let _att_a = manager.root_scope().attach_node(&node_a).expect("a");
        let _att_c = manager.root_scope().attach_node(&node_c).expect("c");
        let _att_d = manager.root_scope().attach_node(&node_d).expect("d");

        manager.note_pointer_input();

        let calls = Rc::new(Cell::new(0u32));
        let calls_cb = Rc::clone(&calls);
        let node_a_cb = Rc::clone(&node_a);
        let node_c_cb = Rc::clone(&node_c);
        let _sub = node_a.subscribe(move || {
            let n = calls_cb.get() + 1;
            calls_cb.set(n);
            if n == 1 {
                let _ =
                    node_a_cb.request_focus_with(flui_interaction::focus::FocusCause::Traversal);
                let _ = node_c_cb.request_focus();
            } else if n == 2 {
                std::panic::panic_any("modality flip failed");
            }
        });

        let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = node_a.request_focus();
        }))
        .expect_err("modality listener panic must propagate");
        assert_eq!(
            payload.downcast_ref::<&str>(),
            Some(&"modality flip failed")
        );
        assert!(
            node_c.has_primary_focus(),
            "queued node_c transition must drain in the same round despite modality panic"
        );

        let _ = node_d.request_focus();
        assert!(
            node_d.has_primary_focus(),
            "subsequent unrelated focus request must not be hijacked by a stranded queue entry"
        );
    }

    // Subcase A2: An earlier panic in the outer focus round must not be overwritten by a
    // second panic in the unchanged-traversal modality flip listener.
    {
        let manager = FocusManager::new();
        let node_a = FocusNode::with_debug_label("a");
        let node_c = FocusNode::with_debug_label("c");
        let _att_a = manager.root_scope().attach_node(&node_a).expect("a");
        let _att_c = manager.root_scope().attach_node(&node_c).expect("c");

        manager.note_pointer_input();

        let calls = Rc::new(Cell::new(0u32));
        let calls_cb = Rc::clone(&calls);
        let node_a_cb = Rc::clone(&node_a);
        let node_c_cb = Rc::clone(&node_c);
        let _sub = node_a.subscribe(move || {
            let n = calls_cb.get() + 1;
            calls_cb.set(n);
            if n == 1 {
                let _ =
                    node_a_cb.request_focus_with(flui_interaction::focus::FocusCause::Traversal);
                let _ = node_c_cb.request_focus();
                std::panic::panic_any("first outer panic");
            } else if n == 2 {
                std::panic::panic_any("second modality panic");
            }
        });

        let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = node_a.request_focus();
        }))
        .expect_err("first outer panic must propagate");
        assert_eq!(
            payload.downcast_ref::<&str>(),
            Some(&"first outer panic"),
            "modality flip inside apply_focus_transition must preserve the outer round's first panic"
        );
        assert!(
            node_c.has_primary_focus(),
            "queued transition must still drain under the outer round"
        );
    }

    // Subcase B: Repeated pointer-modality reset + unchanged FocusCause::Traversal cannot bypass
    // `REENTRANT_FOCUS_DRAIN_BUDGET` by recursively restarting the drain loop.
    {
        let manager = Rc::new(FocusManager::new());
        let node_a = FocusNode::with_debug_label("a");
        let node_b = FocusNode::with_debug_label("b");
        let _att_a = manager.root_scope().attach_node(&node_a).expect("a");
        let _att_b = manager.root_scope().attach_node(&node_b).expect("b");

        let count = Rc::new(Cell::new(0u32));
        let count_a = Rc::clone(&count);
        let mgr_a = Rc::clone(&manager);
        let a_self = Rc::clone(&node_a);
        let b_from_a = Rc::clone(&node_b);
        let _sub_a = node_a.subscribe(move || {
            let n = count_a.get() + 1;
            count_a.set(n);
            if n < 200 && a_self.has_primary_focus() {
                mgr_a.note_pointer_input();
                let _ = a_self.request_focus_with(flui_interaction::focus::FocusCause::Traversal);
                let _ = b_from_a.request_focus();
            }
        });

        let count_b = Rc::clone(&count);
        let a_from_b = Rc::clone(&node_a);
        let b_self = Rc::clone(&node_b);
        let _sub_b = node_b.subscribe(move || {
            let n = count_b.get() + 1;
            count_b.set(n);
            if n < 200 && b_self.has_primary_focus() {
                let _ = a_from_b.request_focus();
            }
        });

        let _ = node_a.request_focus();
        assert!(
            count.get() < 150,
            "modality flip inside apply_focus_transition must not reset REENTRANT_FOCUS_DRAIN_BUDGET (got {} notifications)",
            count.get()
        );
    }

    // Subcase C: Single-node same-identity modality-flipping loop (`note_pointer_input()` +
    // `FocusCause::Traversal` on the already-focused node) must be bounded by
    // `REENTRANT_FOCUS_DRAIN_BUDGET` rather than looping infinitely.
    {
        let manager = Rc::new(FocusManager::new());
        let node_a = FocusNode::with_debug_label("solo");
        let _att_a = manager.root_scope().attach_node(&node_a).expect("solo");
        let _ = node_a.request_focus();
        manager.note_pointer_input();

        let flips = Rc::new(Cell::new(0u32));
        let flips_cb = Rc::clone(&flips);
        let mgr_cb = Rc::clone(&manager);
        let a_cb = Rc::clone(&node_a);
        let _sub = node_a.subscribe(move || {
            if a_cb.has_visible_focus() {
                let n = flips_cb.get() + 1;
                flips_cb.set(n);
                if n < 200 {
                    mgr_cb.note_pointer_input();
                    let _ = a_cb.request_focus_with(flui_interaction::focus::FocusCause::Traversal);
                }
            }
        });

        let _ = node_a.request_focus_with(flui_interaction::focus::FocusCause::Traversal);
        assert!(
            flips.get() <= 40,
            "same-identity modality flips must count against REENTRANT_FOCUS_DRAIN_BUDGET (got {} flips)",
            flips.get()
        );
    }
}

#[test]
fn write_registered_rolls_back_new_value_when_displaced_drop_panics() {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use flui_foundation::geometry::Rect;
    use flui_interaction::focus::FocusPosition;

    struct BombPosition(Rc<Cell<bool>>);
    impl FocusPosition for BombPosition {
        fn rect(&self) -> Option<Rect> {
            None
        }

        fn reading_place(&self) -> Option<flui_foundation::ReadingPlace> {
            None
        }
    }
    impl Drop for BombPosition {
        fn drop(&mut self) {
            assert!(!self.0.replace(false), "displaced position drop boom");
        }
    }

    struct RetainedPosition {
        rect: Rect,
        _token: Rc<()>,
    }
    impl FocusPosition for RetainedPosition {
        fn rect(&self) -> Option<Rect> {
            Some(self.rect)
        }

        fn reading_place(&self) -> Option<flui_foundation::ReadingPlace> {
            None
        }
    }

    let node = FocusNode::new();
    let armed = Rc::new(Cell::new(true));
    node.set_position(Rc::new(BombPosition(Rc::clone(&armed))));

    let token = Rc::new(());
    let result = catch_unwind(AssertUnwindSafe(|| {
        let _reg = node.register_position(Rc::new(RetainedPosition {
            rect: Rect::from_ltwh(10.0, 20.0, 30.0, 40.0),
            _token: Rc::clone(&token),
        }));
    }));
    assert!(result.is_err(), "displaced Drop panic must propagate");
    assert!(!armed.get(), "displaced Drop must have run");
    assert_eq!(
        node.rect(),
        Rect::ZERO,
        "rolled-back registration must not leave the new FocusPosition installed on the node"
    );
    assert_eq!(
        Rc::strong_count(&token),
        1,
        "rolled-back registration must retire the newly installed value"
    );
}

#[test]
fn replace_focus_node_unsettled_notifies_eligible_descendants_only_when_ancestors_allow_focus() {
    use flui_interaction::__runtime::{FocusNodeFlags, replace_focus_node_unsettled};

    // 1. Under eligible ancestors, flipping `descendants_are_focusable` on replacement notifies
    //    grandchild listeners.
    let manager = Rc::new(FocusManager::new());
    let outer_1 = FocusNode::with_debug_label("outer_1");
    let outer_2 = FocusNode::with_debug_label("outer_2");
    let mid = FocusNode::with_debug_label("mid");
    let leaf = FocusNode::with_debug_label("leaf");

    let att_outer = manager
        .root_scope()
        .attach_node(&outer_1)
        .expect("attach outer_1");
    let att_mid = outer_1.attach_node(&mid).expect("attach mid");
    let _att_leaf = mid.attach_node(&leaf).expect("attach leaf");

    let leaf_hits = Rc::new(Cell::new(0_usize));
    let leaf_hits_cb = Rc::clone(&leaf_hits);
    let _sub = leaf.subscribe(move || {
        leaf_hits_cb.set(leaf_hits_cb.get() + 1);
    });

    let (_att_outer_2, settlement) = replace_focus_node_unsettled(
        &att_outer,
        &outer_2,
        FocusNodeFlags {
            descendants_are_focusable: Some(false),
            ..Default::default()
        },
    )
    .expect("replace outer_1 -> outer_2");
    assert_eq!(
        leaf_hits.get(),
        0,
        "unsettled replacement must not fire listeners before settle()"
    );
    settlement.settle();
    assert!(!leaf.can_request_focus());
    assert_eq!(
        leaf_hits.get(),
        1,
        "settle() must notify eligible grandchild when descendants_are_focusable flips"
    );

    // 2. Under an ineligible ancestor (`outer_2` has `descendants_are_focusable == false`),
    //    replacing `mid` with `mid_2` flipping `descendants_are_focusable` must NOT emit spurious
    //    grandchild notifications because effective descendant eligibility did not change.
    let mid_2 = FocusNode::with_debug_label("mid_2");
    let (_att_mid_2, mid_settlement) = replace_focus_node_unsettled(
        &att_mid,
        &mid_2,
        FocusNodeFlags {
            descendants_are_focusable: Some(false),
            ..Default::default()
        },
    )
    .expect("replace mid -> mid_2");
    mid_settlement.settle();
    assert_eq!(
        leaf_hits.get(),
        1,
        "settle() must not notify descendants while an ancestor already blocks descendant focus"
    );
}

#[test]
fn ordered_children_registration_clears_on_drop_and_retires_on_close() {
    use flui_interaction::__runtime::{
        CloseMode, close_focus, ordered_children, register_ordered_children,
    };

    let manager = Rc::new(FocusManager::new());
    let list_node = FocusNode::with_debug_label("list");
    let row_0 = FocusNode::with_debug_label("row_0");
    let row_1 = FocusNode::with_debug_label("row_1");
    let _att_list = manager
        .root_scope()
        .attach_node(&list_node)
        .expect("attach list");
    let _att_1 = list_node.attach_node(&row_1).expect("attach row_1 first");
    let _att_0 = list_node.attach_node(&row_0).expect("attach row_0 second");

    assert!(ordered_children(&list_node).is_none());

    let r0 = Rc::clone(&row_0);
    let r1 = Rc::clone(&row_1);
    let reg = register_ordered_children(
        &list_node,
        Rc::new(move || vec![Rc::clone(&r0), Rc::clone(&r1)]),
    );
    let rows = ordered_children(&list_node).expect("registered logical order");
    assert_eq!(rows.len(), 2);
    assert!(Rc::ptr_eq(&rows[0], &row_0));
    assert!(Rc::ptr_eq(&rows[1], &row_1));

    drop(reg);
    assert!(
        ordered_children(&list_node).is_none(),
        "dropping registration must clear ordered_children"
    );

    // Verify `close_focus` retires the callback capture cleanly.
    let dropped = Rc::new(Cell::new(false));
    struct DropFlag(Rc<Cell<bool>>);
    impl Drop for DropFlag {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }
    let flag = DropFlag(Rc::clone(&dropped));
    let _reg_for_close = register_ordered_children(
        &list_node,
        Rc::new(move || {
            let _keep = &flag;
            Vec::new()
        }),
    );
    close_focus(&manager, CloseMode::Ordinary);
    assert!(
        dropped.get(),
        "close_focus must retire registered ordered_children callbacks"
    );
    assert!(ordered_children(&list_node).is_none());
}
