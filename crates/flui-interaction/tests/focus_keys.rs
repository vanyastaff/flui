//! Focus transitions and key delivery through the public focus API: notification
//! order, refused nested replacement, stale widget nodes, removal of the focused
//! node, traversal units, the key ledger and input modality.

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

use flui_foundation::geometry::Rect;
use flui_interaction::__runtime::mark_widget_owned;
use flui_interaction::focus::{
    EntryTarget, FocusAttachment, FocusCause, FocusDirection, FocusManager, FocusNode,
    FocusNodeRegistration, FocusRequestOutcome, FocusScopeNode, FocusTreeError, KeyEventResult,
    TraversalEdgeBehavior,
};
use flui_interaction::ids::FocusNodeId;
use flui_platform::{
    EventTime,
    input::keyboard::{
        Code, ImeComposition, Key, KeyEvent, KeyPress, KeyState, Modifiers, NamedKey,
    },
};

fn run_rows(rows: &[(&str, fn())]) {
    let mut failed = Vec::new();
    for &(name, row) in rows {
        if let Err(payload) = catch_unwind(row) {
            eprintln!("row `{name}` failed");
            failed.push(name);
            flui_foundation::panic::discard_payload(payload);
        }
    }
    assert!(failed.is_empty(), "failed rows: {failed:?}");
}

type Edges = Rc<RefCell<Vec<(Option<FocusNodeId>, Option<FocusNodeId>)>>>;

fn record_edges(manager: &FocusManager) -> (Edges, flui_foundation::Subscription) {
    let edges: Edges = Rc::default();
    let log = Rc::clone(&edges);
    let listening = manager.listen(move |previous, current| {
        log.borrow_mut().push((
            previous.map(|node| node.id()),
            current.map(|node| node.id()),
        ));
    });
    (edges, listening)
}

/// `count` nodes in one row below the root scope, left to right.
fn manager_with_nodes(
    count: usize,
) -> (Rc<FocusManager>, Vec<Rc<FocusNode>>, Vec<FocusAttachment>) {
    let manager = FocusManager::new();
    let nodes: Vec<_> = (0..count)
        .map(|index| FocusNode::with_debug_label(format!("node-{index}")))
        .collect();
    let attachments = nodes
        .iter()
        .enumerate()
        .map(|(index, node)| {
            node.set_rect(Rect::from_xywh(index as f64 * 20.0, 0.0, 10.0, 10.0));
            manager.root_scope().attach_node(node).expect("attach")
        })
        .collect();
    (manager, nodes, attachments)
}

fn primary(manager: &FocusManager) -> Option<FocusNodeId> {
    manager.primary_focus().map(|node| node.id())
}

// â”€â”€ Transitions â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

#[test]
fn focus_transition_contracts() {
    run_rows(&[
        (
            "reentrant_request_during_notification_is_applied_after_and_published_in_order",
            reentrant_request_during_notification_is_applied_after_and_published_in_order,
        ),
        (
            "nested_replacement_publishes_no_stale_edge",
            nested_replacement_publishes_no_stale_edge,
        ),
        (
            "every move of the focus is counted",
            every_move_of_the_focus_is_counted,
        ),
        (
            "a widget's node it let go answers stale",
            widget_node_let_go_answers_stale,
        ),
        (
            "removal publishes one edge to the next candidate",
            removal_publishes_one_edge_to_the_next_candidate,
        ),
        (
            "removal of the last candidate wraps to the first",
            removal_of_the_last_candidate_wraps_to_the_first,
        ),
        (
            "removals in one frame keep the first position",
            removals_in_one_frame_keep_the_first_position,
        ),
        (
            "removal leaves no focus only without candidates",
            removal_leaves_no_focus_only_without_candidates,
        ),
        (
            "removal of the scope focuses the enclosing scope",
            removal_of_the_scope_focuses_the_enclosing_scope,
        ),
        (
            "removal never parks focus on a scope",
            removal_never_parks_focus_on_a_scope,
        ),
        (
            "a removed node put back keeps the focus",
            removed_node_put_back_keeps_the_focus,
        ),
        (
            "an explicit request replaces the successor",
            explicit_request_replaces_the_successor,
        ),
        (
            "traversal settles the removal first",
            traversal_settles_the_removal_first,
        ),
        (
            "removal inside a unit enters the unit",
            removal_inside_a_unit_enters_the_unit,
        ),
        (
            "a first focus asked behind a barred ancestor lands when it reopens",
            first_focus_behind_a_barred_ancestor_lands_when_it_reopens,
        ),
        (
            "a page left while it waits does not take the focus back",
            a_page_left_while_it_waits_does_not_take_the_focus_back,
        ),
        (
            "a page given the focus back waits again",
            a_page_given_the_focus_back_waits_again,
        ),
        (
            "a page whose field came holds no focus of its own",
            a_page_whose_field_came_holds_no_focus_of_its_own,
        ),
        (
            "a superseded inner first focus leaves the scope's restoration",
            superseded_inner_first_focus_leaves_the_scope_restoration,
        ),
        (
            "a descendant hears an ancestor bar and reopen its focus",
            descendants_hear_an_ancestor_bar_and_reopen_their_focus,
        ),
        (
            "a gate under a barred node changes nothing below it",
            a_gate_under_a_barred_node_changes_nothing_below_it,
        ),
        (
            "a plain node that stops taking focus leaves its children eligible",
            a_plain_node_that_stops_taking_focus_leaves_its_children_eligible,
        ),
        (
            "a panicking listener costs neither the others nor a pending first focus",
            a_panicking_listener_costs_neither_the_others_nor_a_pending_first_focus,
        ),
        (
            "a subtree moved under a barred parent hears it",
            a_subtree_moved_under_a_barred_parent_hears_it,
        ),
        (
            "the_ancestors_of_a_removed_focused_node_hear_it_go",
            the_ancestors_of_a_removed_focused_node_hear_it_go,
        ),
        (
            "a_focused_node_that_moves_tells_both_parents",
            a_focused_node_that_moves_tells_both_parents,
        ),
        (
            "a_close_after_a_failed_focus_listener_keeps_the_failure",
            a_close_after_a_failed_focus_listener_keeps_the_failure,
        ),
        (
            "a_close_after_a_failed_listener_of_the_same_channel_keeps_the_failure",
            a_close_after_a_failed_listener_of_the_same_channel_keeps_the_failure,
        ),
        (
            "a_close_that_failed_tells_no_manager_listener",
            a_close_that_failed_tells_no_manager_listener,
        ),
        (
            "a_request_from_the_parent_a_focused_node_left_waits_for_the_move",
            a_request_from_the_parent_a_focused_node_left_waits_for_the_move,
        ),
        (
            "a_focused_node_that_moves_under_a_barred_parent_gives_the_focus_up",
            a_focused_node_that_moves_under_a_barred_parent_gives_the_focus_up,
        ),
        (
            "a_node_adopted_from_a_tree_without_a_manager_joins_the_live_one",
            a_node_adopted_from_a_tree_without_a_manager_joins_the_live_one,
        ),
    ]);
}

/// A scope inside a node that bars its descendants focus, which asked for
/// its first focus before it had a candidate, and the candidate that came
/// later.
struct PendingInnerFirstFocus {
    _inner: Rc<FocusScopeNode>,
    field: Rc<FocusNode>,
    _attachments: Vec<FocusAttachment>,
}

fn pending_inner_first_focus(outer: &Rc<FocusNode>) -> PendingInnerFirstFocus {
    let inner = FocusScopeNode::with_debug_label("inner");
    let field = FocusNode::with_debug_label("field");
    let mut attachments = vec![outer.attach_node(inner.as_focus_node()).expect("inner")];
    outer.set_descendants_are_focusable(false);
    let _ = inner.set_first_focus();
    attachments.push(inner.attach_node(&field).expect("field"));
    assert!(
        !field.has_primary_focus(),
        "the barred ancestor keeps it out"
    );
    PendingInnerFirstFocus {
        _inner: inner,
        field,
        _attachments: attachments,
    }
}

/// The request is accepted while barred, and fulfilled once the ancestor
/// lets its descendants take focus again.
fn first_focus_behind_a_barred_ancestor_lands_when_it_reopens() {
    let manager = FocusManager::new();
    let gate = FocusNode::with_debug_label("gate");
    let _gate = manager.root_scope().attach_node(&gate).expect("gate");
    let pending = pending_inner_first_focus(&gate);
    gate.set_descendants_are_focusable(true);
    assert!(pending.field.has_primary_focus());
}

/// A page that waits for its first field and is left, by Tab or by a focus asked for elsewhere, does
/// not take the focus back when the field comes. One that is barred while it waits still takes it.
fn a_page_left_while_it_waits_does_not_take_the_focus_back() {
    for (row, leaves) in ["tab out of the view", "request elsewhere", "barred"]
        .iter()
        .enumerate()
    {
        let manager = FocusManager::new();
        let page = FocusScopeNode::with_debug_label("page");
        let other = FocusNode::with_debug_label("other");
        let field = FocusNode::with_debug_label("field");
        let root = manager.root_scope();
        let _page = root.attach_node(page.as_focus_node()).expect("page");
        let _other = root.attach_node(&other).expect("other");
        page.set_traversal_edge_behavior(TraversalEdgeBehavior::LeaveView);
        assert!(page.set_first_focus() && page.as_focus_node().has_primary_focus());
        match row {
            0 => assert!(!manager.focus_next()),
            1 => assert_eq!(other.request_focus(), FocusRequestOutcome::Focused),
            _ => page.as_focus_node().set_can_request_focus(false),
        }
        assert!(!page.as_focus_node().has_primary_focus(), "{leaves}");
        let _field = page.attach_node(&field).expect("field");
        page.as_focus_node().set_can_request_focus(true);
        assert_eq!(field.has_primary_focus(), row == 2, "{leaves}");
        assert_eq!(other.has_primary_focus(), row == 1, "{leaves}");
    }
}

/// The page waits again once it has the focus back, as from a menu bar that borrowed it: the field
/// takes it, whether it comes after that or came before. A listener that moves the focus on and
/// enters the page anew does not cost it the wait either.
fn a_page_given_the_focus_back_waits_again() {
    for (row, order) in ["field last", "field first", "entered anew by a listener"]
        .into_iter()
        .enumerate()
    {
        let manager = FocusManager::new();
        let page = FocusScopeNode::with_debug_label("page");
        let bar = FocusNode::with_debug_label("bar");
        let field = FocusNode::with_debug_label("field");
        let root = manager.root_scope();
        let _page = root.attach_node(page.as_focus_node()).expect("page");
        let _bar = root.attach_node(&bar).expect("bar");
        let _borrows = (row == 2).then(|| {
            let (page, bar, done) = (Rc::clone(&page), Rc::clone(&bar), Cell::new(false));
            manager.listen(move |_, _| {
                if !done.replace(true) {
                    let _ = bar.request_focus();
                    assert!(page.set_first_focus());
                }
            })
        });
        assert!(page.set_first_focus());
        if row < 2 {
            let _ = bar.request_focus();
        }
        let _early = (row == 1).then(|| page.attach_node(&field).expect("field"));
        assert!(!field.has_primary_focus(), "{order}");
        if row < 2 {
            let _ = page.as_focus_node().request_focus();
        }
        let _late = (row != 1).then(|| page.attach_node(&field).expect("field"));
        assert!(field.has_primary_focus(), "{order}");
    }
}

/// A page entered out of the tree asks to hold the focus until a field comes. The field that comes
/// takes that request over, so a page put in after the field stopped taking the focus holds nothing.
fn a_page_whose_field_came_holds_no_focus_of_its_own() {
    let manager = FocusManager::new();
    let page = FocusScopeNode::with_debug_label("page");
    let field = FocusNode::with_debug_label("field");
    assert!(page.set_first_focus());
    let _field = page.attach_node(&field).expect("field");
    field.set_can_request_focus(false);
    let _page = manager
        .root_scope()
        .attach_node(page.as_focus_node())
        .expect("page");
    assert!(manager.primary_focus().is_none());
}

/// A scope that restores its own focus (a route a closing dialog uncovers)
/// supersedes the intents waiting inside it before it reopens: the focus
/// returns to what it remembers.
fn superseded_inner_first_focus_leaves_the_scope_restoration() {
    let manager = FocusManager::new();
    let route = FocusScopeNode::with_debug_label("route");
    let opener = FocusNode::with_debug_label("opener");
    let _route = manager
        .root_scope()
        .attach_node(route.as_focus_node())
        .expect("route");
    let _opener = route.attach_node(&opener).expect("opener");
    let _ = opener.request_focus();
    let pending = pending_inner_first_focus(route.as_focus_node());
    route.supersede_inner_first_focus();
    route.as_focus_node().set_descendants_are_focusable(true);
    assert!(route.set_first_focus());
    assert!(opener.has_primary_focus());
    assert!(!pending.field.has_primary_focus());
}

/// A node's listeners (a `Focus` widget's rebuild, which publishes whether
/// the node can take focus) hear every change of its
/// [`FocusNode::can_request_focus`], also one an ancestor's flag makes: a
/// route covered by a popup bars its descendants, and each node under it that
/// could take focus hears that it no longer can, then that it can again. A
/// node whose own flag is off, or that sits under another barred node, keeps
/// its answer and hears nothing.
fn descendants_hear_an_ancestor_bar_and_reopen_their_focus() {
    let manager = FocusManager::new();
    let gate = FocusNode::with_debug_label("gate");
    let scope = FocusScopeNode::with_debug_label("scope");
    let field = FocusNode::with_debug_label("field");
    let off = FocusNode::with_debug_label("off");
    let barrier = FocusNode::with_debug_label("barrier");
    let behind = FocusNode::with_debug_label("behind");
    let _attachments = [
        manager.root_scope().attach_node(&gate).expect("gate"),
        gate.attach_node(scope.as_focus_node()).expect("scope"),
        scope.attach_node(&field).expect("field"),
        gate.attach_node(&off).expect("off"),
        gate.attach_node(&barrier).expect("barrier"),
        barrier.attach_node(&behind).expect("behind"),
    ];
    off.set_can_request_focus(false);
    barrier.set_descendants_are_focusable(false);

    let (heard, listening) = hear(&[
        ("scope", scope.as_focus_node()),
        ("field", &field),
        ("off", &off),
        ("barrier", &barrier),
        ("behind", &behind),
    ]);

    gate.set_descendants_are_focusable(false);
    assert_eq!(
        *heard.borrow(),
        [("scope", false), ("field", false), ("barrier", false)],
        "barring the gate"
    );
    heard.borrow_mut().clear();
    gate.set_descendants_are_focusable(true);
    assert_eq!(
        *heard.borrow(),
        [("scope", true), ("field", true), ("barrier", true)],
        "reopening the gate"
    );
    heard.borrow_mut().clear();
    scope.as_focus_node().set_can_request_focus(false);
    assert_eq!(
        *heard.borrow(),
        [("scope", false), ("field", false)],
        "a scope that cannot take focus bars its descendants"
    );
    drop(listening);
}

type Heard = Rc<RefCell<Vec<(&'static str, bool)>>>;

/// Subscribe a recorder to each named node: each delivery logs the node's
/// name and the [`FocusNode::can_request_focus`] it reads then.
fn hear(nodes: &[(&'static str, &Rc<FocusNode>)]) -> (Heard, Vec<flui_foundation::Subscription>) {
    let heard: Heard = Rc::default();
    let listening = nodes
        .iter()
        .map(|&(name, node)| {
            let log = Rc::clone(&heard);
            let reader = Rc::downgrade(node);
            node.subscribe(move || {
                let node = reader.upgrade().expect("a node delivering is alive");
                log.borrow_mut().push((name, node.can_request_focus()));
            })
        })
        .collect();
    (heard, listening)
}

/// A node barred by an ancestor above it stays barred whatever a node
/// between them does, so it hears nothing.
fn a_gate_under_a_barred_node_changes_nothing_below_it() {
    let manager = FocusManager::new();
    let shell = FocusNode::with_debug_label("shell");
    let gate = FocusNode::with_debug_label("gate");
    let leaf = FocusNode::with_debug_label("leaf");
    let _attachments = [
        manager.root_scope().attach_node(&shell).expect("shell"),
        shell.attach_node(&gate).expect("gate"),
        gate.attach_node(&leaf).expect("leaf"),
    ];
    shell.set_descendants_are_focusable(false);
    let (heard, listening) = hear(&[("leaf", &leaf)]);
    gate.set_descendants_are_focusable(false);
    gate.set_descendants_are_focusable(true);
    assert!(heard.borrow().is_empty(), "{:?}", heard.borrow());
    drop(listening);
}

/// A node that is not a scope lets its descendants take focus whatever its
/// own flag says: only the node itself hears its flag change.
fn a_plain_node_that_stops_taking_focus_leaves_its_children_eligible() {
    let manager = FocusManager::new();
    let plain = FocusNode::with_debug_label("plain");
    let kid = FocusNode::with_debug_label("kid");
    let _attachments = [
        manager.root_scope().attach_node(&plain).expect("plain"),
        plain.attach_node(&kid).expect("kid"),
    ];
    let (heard, listening) = hear(&[("plain", &plain), ("kid", &kid)]);
    plain.set_can_request_focus(false);
    assert_eq!(*heard.borrow(), [("plain", false)]);
    assert!(kid.can_request_focus());
    drop(listening);
}

/// A descendant's listener that panics while an ancestor reopens is
/// contained: the listeners after it still hear the change, the first focus
/// a scope inside asked for still lands, and the panic is resumed after.
fn a_panicking_listener_costs_neither_the_others_nor_a_pending_first_focus() {
    let manager = FocusManager::new();
    let gate = FocusNode::with_debug_label("gate");
    let _gate = manager.root_scope().attach_node(&gate).expect("gate");
    let pending = pending_inner_first_focus(&gate);
    let inner = pending
        .field
        .parent()
        .expect("the field sits in the inner scope");
    let _panics = inner.subscribe(|| panic!("a listener that fails"));
    let (heard, listening) = hear(&[("field", &pending.field)]);
    let reopened = catch_unwind(AssertUnwindSafe(|| {
        gate.set_descendants_are_focusable(true);
    }));
    let payload = reopened.expect_err("the listener's panic is resumed");
    flui_foundation::panic::discard_payload(payload);
    assert!(
        heard.borrow().contains(&("field", true)),
        "the listener after the failing one: {:?}",
        heard.borrow()
    );
    assert!(pending.field.has_primary_focus(), "the first focus landed");
    drop(listening);
}

/// Moving a subtree under a parent that bars its descendants changes what
/// each node in it can do with no flag of theirs changing: each one that
/// could take focus hears it, then hears the move back. A listener that
/// panics during the move leaves the moved node's attachment current.
fn a_subtree_moved_under_a_barred_parent_hears_it() {
    let manager = FocusManager::new();
    let open = FocusNode::with_debug_label("open");
    let barred = FocusNode::with_debug_label("barred");
    let node = FocusNode::with_debug_label("node");
    let child = FocusNode::with_debug_label("child");
    let _parents = [
        manager.root_scope().attach_node(&open).expect("open"),
        manager.root_scope().attach_node(&barred).expect("barred"),
    ];
    barred.set_descendants_are_focusable(false);
    let attachment = open.attach_node(&node).expect("node");
    let _child = node.attach_node(&child).expect("child");
    let (heard, listening) = hear(&[("node", &node), ("child", &child)]);

    attachment
        .reparent(&barred)
        .expect("into the barred parent");
    assert_eq!(*heard.borrow(), [("node", false), ("child", false)], "in");
    heard.borrow_mut().clear();
    attachment.reparent(&open).expect("back out");
    assert_eq!(*heard.borrow(), [("node", true), ("child", true)], "out");

    let failing = node.subscribe(|| panic!("a listener that fails"));
    let moved = catch_unwind(AssertUnwindSafe(|| attachment.reparent(&barred)));
    let payload = moved.expect_err("the listener's panic is resumed");
    flui_foundation::panic::discard_payload(payload);
    assert!(
        attachment.is_attached(),
        "the attachment follows the move it committed"
    );
    drop(failing);
    drop(listening);
}

/// Whether each of `nodes` had the focus inside it each time its listeners ran.
fn hear_focus(
    nodes: &[(&'static str, &Rc<FocusNode>)],
) -> (Heard, Vec<flui_foundation::Subscription>) {
    let heard: Heard = Rc::default();
    let listening = nodes.iter().map(|&(name, node)| {
        let (log, reader) = (Rc::clone(&heard), Rc::downgrade(node));
        node.subscribe(move || {
            let node = reader.upgrade().expect("a node delivering is alive");
            log.borrow_mut().push((name, node.has_focus()));
        })
    });
    let listening = listening.collect();
    (heard, listening)
}

/// Two groups, a node with the focus in the first of them and one beside both.
struct Grouped {
    manager: Rc<FocusManager>,
    first: Rc<FocusNode>,
    second: Rc<FocusNode>,
    node: Rc<FocusNode>,
    beside: Rc<FocusNode>,
    attachment: FocusAttachment,
    _others: [FocusAttachment; 3],
}

fn grouped() -> Grouped {
    let manager = FocusManager::new();
    let [first, second, node, beside] =
        ["first", "second", "node", "beside"].map(FocusNode::with_debug_label);
    for group in [&first, &second] {
        group.set_skip_traversal(true);
    }
    let others = [&first, &second, &beside]
        .map(|node| manager.root_scope().attach_node(node).expect("attach"));
    let attachment = first.attach_node(&node).expect("node");
    let _ = node.request_focus();
    assert!(node.has_primary_focus());
    Grouped {
        manager,
        first,
        second,
        node,
        beside,
        attachment,
        _others: others,
    }
}

/// The ancestors of a focused node that leaves the tree hear the focus go once it settles
/// elsewhere, though the node has them no more by then. The same when it is put back under another
/// parent before that: those it left hear the loss and those it got hear the focus come.
///
/// Red-check: publish the edge from the ancestors the node has at the settlement, and `first`
/// hears nothing.
/// ```diff
/// src/focus/manager.rs
/// -        let (mut previous_path, _) = self.retell_path();
/// -        if let Some(previous) = &previous {
/// -            previous_path.retain(|told| !Rc::ptr_eq(told, previous));
/// -        }
/// +        let _ = self.retell_path();
/// +        let previous_path: FocusPath = previous.iter().flat_map(|node| node.ancestors()).collect();
/// ```
fn the_ancestors_of_a_removed_focused_node_hear_it_go() {
    let g = grouped();
    let (heard, _listening) = hear_focus(&[("first", &g.first), ("second", &g.second)]);
    let _ = g.attachment.detach();
    assert_eq!(*heard.borrow(), [], "a removal runs no listener");
    g.manager.settle_orphaned_focus();
    assert!(g.beside.has_primary_focus());
    assert_eq!(*heard.borrow(), [("first", false)]);

    let g = grouped();
    let (heard, _listening) = hear_focus(&[("first", &g.first), ("second", &g.second)]);
    let _ = g.attachment.detach();
    let _back = g.second.attach_node(&g.node).expect("back in the tree");
    g.manager.settle_orphaned_focus();
    assert!(g.node.has_primary_focus());
    assert_eq!(*heard.borrow(), [("first", false), ("second", true)]);
}

/// A focused node that moves between parents keeps the focus: the parent it left hears the loss,
/// the one it got hears the focus come, and nobody hears an edge of the primary focus. A later
/// change starts from the new parent.
///
/// Red-check: move it without telling the change of its ancestors, and neither parent hears.
/// ```diff
/// src/focus/focus_scope.rs
/// -                    manager.primary_moved_in_tree();
/// +                    drop(manager);
/// ```
fn a_focused_node_that_moves_tells_both_parents() {
    let g = grouped();
    let (edges, _edges) = record_edges(&g.manager);
    let (heard, _listening) = hear_focus(&[("first", &g.first), ("second", &g.second)]);
    g.attachment.reparent(&g.second).expect("moves");
    assert!(g.node.has_primary_focus());
    assert_eq!(*heard.borrow(), [("first", false), ("second", true)]);
    assert_eq!(*edges.borrow(), [], "the primary focus is where it was");

    heard.borrow_mut().clear();
    let _ = g.beside.request_focus();
    assert_eq!(*heard.borrow(), [("second", false)]);
}

/// A listener that closes the manager after another node's listener panicked in the same delivery
/// runs a close that keeps that panic: nobody hears of the close, and the panic is what leaves the
/// call. The same for a node that moves and for a focus that does.
///
/// Red-check: deliver every node under the failure state the round began with, and the close tells
/// another node: the one that closes it, again, or the one that is still to hear.
/// ```diff
/// src/focus/focus_scope.rs
/// -                .map(|manager| manager.notification_failure_scope(recovery.has_failure()));
/// +                .map(|manager| manager.notification_failure_scope(false));
/// +            let began = recovery.has_failure();
///              self.listeners
///                  .notify_listeners_with_recovery_watched(recovery, &|recovery| {
///                      if let Some(latch) = &latch {
/// -                        latch.preserve(recovery.has_failure());
/// +                        latch.preserve(recovery.has_failure() && !began);
/// ```
fn a_close_after_a_failed_focus_listener_keeps_the_failure() {
    let changes: [fn(&Grouped); 2] = [
        |g| g.attachment.reparent(&g.second).expect("moves"),
        |g| {
            let _ = g.beside.request_focus();
        },
    ];
    for (moves, change) in [true, false].into_iter().zip(changes) {
        let g = grouped();
        let closer = if moves { &g.second } else { &g.node };
        let last = if moves { &g.node } else { &g.beside };
        let (heard, _listening) = hear_focus(&[("closer", closer), ("last", last)]);
        let _failing = g.first.subscribe(|| panic!("first failed"));
        let manager = Rc::downgrade(&g.manager);
        let _closing = closer.subscribe(move || manager.upgrade().expect("alive").close());

        let failure = catch_unwind(AssertUnwindSafe(|| change(&g))).expect_err("resumes");
        assert_eq!(failure.downcast_ref::<&str>(), Some(&"first failed"));
        assert!(g.manager.is_closed());
        assert_eq!(*heard.borrow(), [("closer", moves)]);
    }
}

/// The same for two listeners of one node, of a node that changes whether it can take focus, and of
/// the manager.
///
/// Red-check: read the failure once for a channel's delivery, and the close tells the nodes.
/// ```diff
/// src/focus/focus_scope.rs
/// -                        latch.preserve(recovery.has_failure());
/// +                        let _ = (latch, recovery);
/// ```
/// ```diff
/// src/focus/manager.rs
///              &(previous, new),
///              &mut round.scope(),
///              &|recovery| {
/// -                failure_guard.preserve(recovery.has_failure());
/// +                let _ = (&failure_guard, recovery);
/// ```
fn a_close_after_a_failed_listener_of_the_same_channel_keeps_the_failure() {
    type Listen = fn(&Grouped, Box<dyn Fn()>) -> flui_foundation::Subscription;
    type Change = fn(&Grouped);
    let on_node: Listen = |g, heard| g.node.subscribe(heard);
    let on_beside: Listen = |g, heard| g.beside.subscribe(heard);
    let on_manager: Listen = |g, heard| g.manager.listen(move |_, _| heard());
    let focus: Change = |g| {
        let _ = g.beside.request_focus();
    };
    let bar: Change = |g| g.beside.set_can_request_focus(false);
    let cases = [
        ("a node", on_node, focus),
        ("eligibility", on_beside, bar),
        ("the manager", on_manager, focus),
    ];
    for (case, listen, change) in cases {
        let g = grouped();
        let _failing = listen(&g, Box::new(|| panic!("first failed")));
        let (heard, told) = (Rc::<Cell<usize>>::default(), Rc::<Cell<usize>>::default());
        let (manager, before, at) = (
            Rc::downgrade(&g.manager),
            Rc::clone(&told),
            Rc::clone(&heard),
        );
        let _closing = listen(
            &g,
            Box::new(move || {
                let already = before.get();
                manager.upgrade().expect("alive").close();
                at.set(before.get() - already);
            }),
        );
        let _told = [&g.first, &g.node, &g.beside].map(|node| {
            let told = Rc::clone(&told);
            node.subscribe(move || told.set(told.get() + 1))
        });

        let failure = catch_unwind(AssertUnwindSafe(|| change(&g))).expect_err("resumes");
        assert_eq!(
            failure.downcast_ref::<&str>(),
            Some(&"first failed"),
            "{case}"
        );
        assert!(g.manager.is_closed(), "{case}");
        assert_eq!(heard.get(), 0, "{case}: the close told nobody");
    }
}

/// A close whose node listener failed tells neither the nodes after it nor the manager's listeners.
///
/// Red-check: tell the manager's listeners whatever the nodes' did, and they hear the close.
/// ```diff
/// src/focus/manager.rs
/// -            if previous.is_some() && self.notification_depth.get() == 0 && !round.has_failure() {
/// +            if previous.is_some() && self.notification_depth.get() == 0 {
/// ```
fn a_close_that_failed_tells_no_manager_listener() {
    let g = grouped();
    let (edges, _edges) = record_edges(&g.manager);
    let _failing = g.first.subscribe(|| panic!("first failed"));
    let failure = catch_unwind(AssertUnwindSafe(|| g.manager.close())).expect_err("resumes");
    assert_eq!(failure.downcast_ref::<&str>(), Some(&"first failed"));
    assert_eq!(*edges.borrow(), []);
}

/// A parent that asks for the focus elsewhere as a focused node leaves it is served once both
/// parents heard of the move, and the parent the node got hears the focus go again.
///
/// Red-check: tell the parents outside a notification, and the request is applied before the new
/// parent hears the focus come.
/// ```diff
/// src/focus/manager.rs
/// -            let _guard = NotificationDepthGuard::enter(&self.notification_depth);
///              self.tell_path_change(&mut round);
///          }
/// ```
fn a_request_from_the_parent_a_focused_node_left_waits_for_the_move() {
    let g = grouped();
    let (edges, _edges) = record_edges(&g.manager);
    let beside = Rc::clone(&g.beside);
    let _asking = g.first.subscribe(move || {
        let _ = beside.request_focus();
    });
    let (heard, _listening) = hear_focus(&[("first", &g.first), ("second", &g.second)]);
    g.attachment.reparent(&g.second).expect("moves");
    assert!(g.beside.has_primary_focus());
    assert_eq!(
        *heard.borrow(),
        [("first", false), ("second", true), ("second", false)]
    );
    assert_eq!(*edges.borrow(), [(Some(g.node.id()), Some(g.beside.id()))]);
}

/// A focused node that moves under a parent whose descendants cannot take focus gives the focus
/// up, as it does when its parent bars them in place, and that parent never hears a focus come.
///
/// Red-check: keep the focus of a node that cannot take it, and it stays primary.
/// ```diff
/// src/focus/manager.rs
/// -        if !primary.can_request_focus() {
/// +        if false {
/// ```
fn a_focused_node_that_moves_under_a_barred_parent_gives_the_focus_up() {
    let g = grouped();
    g.second.set_descendants_are_focusable(false);
    let (heard, _listening) = hear_focus(&[("first", &g.first), ("second", &g.second)]);
    g.attachment.reparent(&g.second).expect("moves");
    assert!(!g.node.can_request_focus());
    assert!(g.manager.primary_focus().is_none());
    assert_eq!(*heard.borrow(), [("first", false)]);
}

/// A node adopted out of a tree that has no manager yet joins the live one: its attachment is
/// current and what it asked for while it waited is granted.
///
/// Red-check: move it as within one tree, and its attachment is stale from the start.
/// ```diff
/// src/focus/focus_scope.rs
/// -            if manager.is_none() && expected_manager.is_some() {
/// +            if false {
/// ```
fn a_node_adopted_from_a_tree_without_a_manager_joins_the_live_one() {
    let manager = FocusManager::new();
    let (loose, node) = (FocusNode::new(), FocusNode::new());
    let old = loose.attach_node(&node).expect("a tree with no manager");
    let _ = node.request_focus();
    let attachment = manager.root_scope().adopt_node(&node).expect("adopt");
    assert!(attachment.is_attached() && !old.is_attached());
    assert!(node.has_primary_focus());
    assert_eq!(loose.children().len(), 0);
    assert_eq!(
        attachment.detach(),
        flui_interaction::focus::FocusDetachOutcome::Detached
    );
}

/// A listener that requests focus during a notification has its request
/// applied after that notification, and edges are published in order.
fn reentrant_request_during_notification_is_applied_after_and_published_in_order() {
    let (manager, nodes, _attachments) = manager_with_nodes(3);
    let _ = nodes[0].request_focus();
    let (edges, _listening) = record_edges(&manager);

    let next = Rc::clone(&nodes[2]);
    let intermediate = Rc::downgrade(&nodes[1]);
    let _subscription = nodes[1].subscribe(move || {
        if intermediate
            .upgrade()
            .is_some_and(|node| node.has_primary_focus())
        {
            let _ = next.request_focus();
        }
    });

    let _ = nodes[1].request_focus();

    assert!(nodes[2].has_primary_focus());
    assert_eq!(
        edges.borrow().as_slice(),
        &[
            (Some(nodes[0].id()), Some(nodes[1].id())),
            (Some(nodes[1].id()), Some(nodes[2].id())),
        ]
    );
}

/// Replacing a node from a focus listener is refused before anything
/// changes, so no edge for it is published ahead of the one in flight.
fn nested_replacement_publishes_no_stale_edge() {
    let (manager, nodes, mut attachments) = manager_with_nodes(2);
    let _ = nodes[0].request_focus();
    let (edges, _listening) = record_edges(&manager);

    let held = Rc::new(RefCell::new(Some(attachments.remove(1))));
    let replacement = FocusNode::with_debug_label("replacement");
    let outcome = Rc::new(RefCell::new(None));
    let (listener_held, listener_replacement, listener_outcome) = (
        Rc::clone(&held),
        Rc::clone(&replacement),
        Rc::clone(&outcome),
    );
    let _focus_listening = manager.listen(move |_, current| {
        if current.is_some() && listener_outcome.borrow().is_none() {
            let result = listener_held
                .borrow()
                .as_ref()
                .expect("attachment")
                .replace_node(&listener_replacement)
                .map(|_| ());
            *listener_outcome.borrow_mut() = Some(result);
        }
    });

    let _ = nodes[1].request_focus();

    assert_eq!(
        *outcome.borrow(),
        Some(Err(FocusTreeError::NotificationInFlight {
            node: nodes[1].id()
        }))
    );
    assert!(nodes[1].has_primary_focus());
    assert!(!replacement.is_attached());
    assert_eq!(
        edges.borrow().as_slice(),
        &[(Some(nodes[0].id()), Some(nodes[1].id()))]
    );
    // Outside a notification the same replacement goes through.
    let attachment = held.borrow_mut().take().expect("attachment");
    assert!(attachment.replace_node(&replacement).is_ok());
}

/// Every way the primary focus leaves a node counts as a move of it: a request, a traversal's, a
/// node replaced under the focus, and the manager's close. A request for the node that has it does
/// not. A reader that kept the count tells by it whether the focus moved since.
fn every_move_of_the_focus_is_counted() {
    let (manager, nodes, attachments) = manager_with_nodes(2);
    let start = manager.transitions();
    let _ = nodes[0].request_focus();
    let _ = nodes[0].request_focus();
    assert_eq!(manager.transitions(), start + 1, "one move");
    manager.unfocus();
    assert_eq!(manager.transitions(), start + 2, "to nothing");
    let _ = nodes[0].request_focus();
    let _replacement = attachments
        .into_iter()
        .next()
        .expect("the first node's attachment")
        .replace_node(&FocusNode::new())
        .expect("replace");
    assert!(manager.primary_focus().is_none());
    assert_eq!(manager.transitions(), start + 4, "off a replaced node");
    let _ = nodes[1].request_focus();
    manager.close();
    assert_eq!(manager.transitions(), start + 6, "off every node at close");
}

/// A widget's own node answers `Stale` once its widget detached or replaced
/// it, including after an ancestor's removal; an application's node detached
/// with its host still waits for its next attachment.
fn widget_node_let_go_answers_stale() {
    let (manager, nodes, _attachments) = manager_with_nodes(1);
    let _ = nodes[0].request_focus();

    let widget = FocusNode::with_debug_label("widget");
    mark_widget_owned(&widget);
    let attachment = manager.root_scope().attach_node(&widget).expect("attach");
    let _ = attachment.detach();
    assert_eq!(widget.request_focus(), FocusRequestOutcome::Stale);
    assert!(
        nodes[0].has_primary_focus(),
        "a stale request changes nothing"
    );
    manager.root_scope().attach_node(&widget).expect("attach");
    assert!(
        nodes[0].has_primary_focus(),
        "and nothing waits for an attachment"
    );

    let replaced = FocusNode::with_debug_label("replaced");
    mark_widget_owned(&replaced);
    let attachment = manager.root_scope().attach_node(&replaced).expect("attach");
    let _replacement = attachment.replace_node(&FocusNode::new()).expect("replace");
    assert_eq!(replaced.request_focus(), FocusRequestOutcome::Stale);

    let host = FocusNode::with_debug_label("host");
    let host_attachment = manager.root_scope().attach_node(&host).expect("attach");
    let inner = FocusNode::with_debug_label("inner");
    mark_widget_owned(&inner);
    let inner_attachment = host.attach_node(&inner).expect("attach");
    let _ = host_attachment.detach();
    let _ = inner_attachment.detach();
    assert_eq!(inner.request_focus(), FocusRequestOutcome::Stale);

    let external = FocusNode::with_debug_label("external");
    let attachment = manager.root_scope().attach_node(&external).expect("attach");
    let _ = attachment.detach();
    assert_eq!(external.request_focus(), FocusRequestOutcome::Queued);
    manager.root_scope().attach_node(&external).expect("attach");
    assert!(external.has_primary_focus());
}

fn removal_publishes_one_edge_to_the_next_candidate() {
    let (manager, nodes, mut attachments) = manager_with_nodes(3);
    let _ = nodes[1].request_focus();
    let (edges, _listening) = record_edges(&manager);

    let _ = attachments.remove(1).detach();
    assert!(edges.borrow().is_empty(), "removal publishes nothing");
    assert_eq!(primary(&manager), Some(nodes[1].id()));

    manager.settle_orphaned_focus();
    manager.settle_orphaned_focus();
    assert!(nodes[2].has_primary_focus());
    assert_eq!(
        edges.borrow().as_slice(),
        &[(Some(nodes[1].id()), Some(nodes[2].id()))]
    );
}

fn removal_of_the_last_candidate_wraps_to_the_first() {
    let (manager, nodes, mut attachments) = manager_with_nodes(3);
    let _ = nodes[2].request_focus();
    let _ = attachments.remove(2).detach();
    manager.settle_orphaned_focus();
    assert!(nodes[0].has_primary_focus());
}

fn removals_in_one_frame_keep_the_first_position() {
    let (manager, nodes, mut attachments) = manager_with_nodes(4);
    let _ = nodes[1].request_focus();
    let third = attachments.remove(2);
    let _ = attachments.remove(1).detach();
    let _ = third.detach();
    manager.settle_orphaned_focus();
    assert!(nodes[3].has_primary_focus());
}

fn removal_leaves_no_focus_only_without_candidates() {
    let (manager, nodes, mut attachments) = manager_with_nodes(1);
    let _ = nodes[0].request_focus();
    let (edges, _listening) = record_edges(&manager);
    let _ = attachments.remove(0).detach();
    manager.settle_orphaned_focus();
    assert_eq!(primary(&manager), None);
    assert_eq!(edges.borrow().as_slice(), &[(Some(nodes[0].id()), None)]);
}

fn removal_of_the_scope_focuses_the_enclosing_scope() {
    let manager = FocusManager::new();
    let outside = FocusNode::with_debug_label("outside");
    outside.set_rect(Rect::from_xywh(0.0, 0.0, 10.0, 10.0));
    let _outside = manager.root_scope().attach_node(&outside).expect("attach");
    let route = FocusScopeNode::with_debug_label("route");
    let route_attachment = manager
        .root_scope()
        .attach_node(route.as_focus_node())
        .expect("attach");
    let inside = FocusNode::with_debug_label("inside");
    route.attach_node(&inside).expect("attach");
    let _ = inside.request_focus();
    let (edges, _listening) = record_edges(&manager);

    let _ = route_attachment.detach();
    manager.settle_orphaned_focus();
    assert!(outside.has_primary_focus());
    assert_eq!(
        edges.borrow().as_slice(),
        &[(Some(inside.id()), Some(outside.id()))]
    );
}

fn removal_never_parks_focus_on_a_scope() {
    let manager = FocusManager::new();
    let route = FocusScopeNode::with_debug_label("route");
    let route_attachment = manager
        .root_scope()
        .attach_node(route.as_focus_node())
        .expect("attach");
    let inside = FocusNode::with_debug_label("inside");
    route.attach_node(&inside).expect("attach");
    let _ = inside.request_focus();
    let _ = route_attachment.detach();
    manager.settle_orphaned_focus();
    assert_eq!(primary(&manager), None);
}

fn removed_node_put_back_keeps_the_focus() {
    let (manager, nodes, mut attachments) = manager_with_nodes(2);
    let _ = nodes[0].request_focus();
    let (edges, _listening) = record_edges(&manager);
    let _ = attachments.remove(0).detach();
    let _back = manager.root_scope().attach_node(&nodes[0]).expect("attach");
    manager.settle_orphaned_focus();
    assert!(nodes[0].has_primary_focus());
    assert!(edges.borrow().is_empty());
}

fn explicit_request_replaces_the_successor() {
    let (manager, nodes, mut attachments) = manager_with_nodes(3);
    let _ = nodes[1].request_focus();
    let (edges, _listening) = record_edges(&manager);
    let _ = attachments.remove(1).detach();
    let _ = nodes[0].request_focus();
    manager.settle_orphaned_focus();
    assert!(nodes[0].has_primary_focus());
    assert_eq!(
        edges.borrow().as_slice(),
        &[(Some(nodes[1].id()), Some(nodes[0].id()))]
    );
}

fn traversal_settles_the_removal_first() {
    let (manager, nodes, mut attachments) = manager_with_nodes(4);
    let _ = nodes[1].request_focus();
    let (edges, _listening) = record_edges(&manager);
    let _ = attachments.remove(1).detach();
    assert!(manager.focus_next());
    assert_eq!(
        edges.borrow().as_slice(),
        &[
            (Some(nodes[1].id()), Some(nodes[2].id())),
            (Some(nodes[2].id()), Some(nodes[3].id())),
        ]
    );
}

fn removal_inside_a_unit_enters_the_unit() {
    let manager = FocusManager::new();
    let list = FocusNode::with_debug_label("list");
    let _list = manager.root_scope().attach_node(&list).expect("attach");
    let rows: Vec<_> = (0..3)
        .map(|index| FocusNode::with_debug_label(format!("row-{index}")))
        .collect();
    let mut row_attachments: Vec<_> = rows
        .iter()
        .map(|row| list.attach_node(row).expect("attach"))
        .collect();
    let entry_row = Rc::clone(&rows[2]);
    let _entry =
        list.register_traversal_entry(Rc::new(move || EntryTarget::Node(Rc::clone(&entry_row))));
    let _ = rows[0].request_focus();
    let _ = row_attachments.remove(0).detach();
    manager.settle_orphaned_focus();
    assert!(rows[2].has_primary_focus());
}

// â”€â”€ Traversal units â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

/// A list as one Tab stop: `before`, the list with three rows, `after`.
struct ListFixture {
    manager: Rc<FocusManager>,
    before: Rc<FocusNode>,
    list: Rc<FocusNode>,
    rows: Vec<Rc<FocusNode>>,
    after: Rc<FocusNode>,
    _attachments: Vec<FocusAttachment>,
}

fn list_fixture(scope: Option<&Rc<FocusScopeNode>>) -> ListFixture {
    let manager = FocusManager::new();
    let parent = scope.map_or_else(
        || Rc::clone(manager.root_scope().as_focus_node()),
        |scope| Rc::clone(scope.as_focus_node()),
    );
    let mut attachments = Vec::new();
    if let Some(scope) = scope {
        attachments.push(
            manager
                .root_scope()
                .attach_node(scope.as_focus_node())
                .expect("attach"),
        );
    }
    let node = |label: std::borrow::Cow<'static, str>, top: f64| {
        let node = FocusNode::with_debug_label(label);
        node.set_rect(Rect::from_xywh(0.0, top, 100.0, 10.0));
        node
    };
    let before = node("before".into(), 0.0);
    let list = node("list".into(), 20.0);
    let after = node("after".into(), 100.0);
    let rows: Vec<_> = (0..3)
        .map(|index| node(format!("row-{index}").into(), 20.0 + index as f64 * 20.0))
        .collect();
    attachments.push(parent.attach_node(&before).expect("attach"));
    attachments.push(parent.attach_node(&list).expect("attach"));
    for row in &rows {
        attachments.push(list.attach_node(row).expect("attach"));
    }
    attachments.push(parent.attach_node(&after).expect("attach"));
    ListFixture {
        manager,
        before,
        list,
        rows,
        after,
        _attachments: attachments,
    }
}

#[test]
fn traversal_unit_contracts() {
    run_rows(&[
        ("a unit is one tab stop", unit_is_one_tab_stop),
        (
            "an arrow leaves a unit and enters it through its entry",
            an_arrow_leaves_a_unit_and_enters_it_through_its_entry,
        ),
        (
            "pending and unit entries focus the unit",
            pending_and_unit_entries_focus_the_unit,
        ),
        (
            "an entry outside the unit focuses the unit",
            entry_outside_the_unit_focuses_the_unit,
        ),
        (
            "a panicking entry focuses the unit",
            panicking_entry_focuses_the_unit,
        ),
        (
            "scope history restores through the entry",
            scope_history_restores_through_the_entry,
        ),
        (
            "dropping the registration ends the unit",
            dropping_the_registration_ends_the_unit,
        ),
    ]);
}

fn unit_is_one_tab_stop() {
    let fixture = list_fixture(None);
    let entered = Rc::clone(&fixture.rows[1]);
    let _entry = fixture
        .list
        .register_traversal_entry(Rc::new(move || EntryTarget::Node(Rc::clone(&entered))));
    let manager = &fixture.manager;
    assert!(manager.focus_next());
    assert!(fixture.before.has_primary_focus());
    assert!(manager.focus_next());
    assert!(fixture.rows[1].has_primary_focus(), "Tab enters the list");
    assert!(manager.focus_next());
    assert!(
        fixture.after.has_primary_focus(),
        "Tab leaves the list whole"
    );
    assert!(manager.focus_previous());
    assert!(
        fixture.rows[1].has_primary_focus(),
        "Shift+Tab enters it too"
    );
    assert!(manager.focus_previous());
    assert!(fixture.before.has_primary_focus());
}

/// An arrow treats a unit as Tab does. From a row, the list around it is no place to go, though it
/// reaches past the row on every side: the arrow leaves for the node beyond. From outside, the
/// list is one candidate entered where its entry says, not at the row nearest to the arrow.
///
/// Red-check: make every node below the boundary a candidate. Down from the last row lands on the
/// list, whose entry is that row again; Right from beside the last row lands on that row.
/// ```diff
/// src/focus/traversal.rs
/// -        if !unit || inside {
/// +        if true {
///              stack.extend(node.children().rev());
///          }
/// -        if !inside {
/// +        if true {
/// ```
fn an_arrow_leaves_a_unit_and_enters_it_through_its_entry() {
    let fixture = list_fixture(None);
    let ListFixture {
        manager,
        before,
        list,
        rows,
        after,
        ..
    } = &fixture;
    list.set_rect(Rect::from_xywh(0.0, 20.0, 100.0, 70.0));
    let entered = Rc::new(Cell::new(2));
    let _entry = list.register_traversal_entry(Rc::new({
        let (rows, entered) = (rows.clone(), Rc::clone(&entered));
        move || EntryTarget::Node(Rc::clone(&rows[entered.get()]))
    }));
    let _ = rows[2].request_focus();
    assert!(manager.focus_in_direction(FocusDirection::Down));
    assert!(after.has_primary_focus(), "Down leaves past the last row");

    entered.set(0);
    assert!(manager.focus_in_direction(FocusDirection::Up));
    assert!(rows[0].has_primary_focus(), "Up enters through the entry");
    assert!(manager.focus_in_direction(FocusDirection::Down));
    assert!(rows[1].has_primary_focus(), "Down moves between the rows");

    before.set_rect(Rect::from_xywh(-200.0, 40.0, 100.0, 10.0));
    let _ = before.request_focus();
    assert!(manager.focus_in_direction(FocusDirection::Right));
    assert!(rows[0].has_primary_focus(), "Right enters it the same way");
}

fn pending_and_unit_entries_focus_the_unit() {
    for target in [|| EntryTarget::Pending, || EntryTarget::Unit] {
        let fixture = list_fixture(None);
        let _entry = fixture.list.register_traversal_entry(Rc::new(target));
        let _ = fixture.after.request_focus();
        assert!(fixture.manager.focus_previous());
        assert!(
            fixture.list.has_primary_focus(),
            "Shift+Tab lands on the unit, not on its last row"
        );
    }
}

fn entry_outside_the_unit_focuses_the_unit() {
    let fixture = list_fixture(None);
    let outside = Rc::clone(&fixture.after);
    let _entry = fixture
        .list
        .register_traversal_entry(Rc::new(move || EntryTarget::Node(Rc::clone(&outside))));
    let _ = fixture.before.request_focus();
    assert!(fixture.manager.focus_next());
    assert!(fixture.list.has_primary_focus());
}

fn panicking_entry_focuses_the_unit() {
    let fixture = list_fixture(None);
    let _entry = fixture
        .list
        .register_traversal_entry(Rc::new(|| panic!("entry failure")));
    let _ = fixture.before.request_focus();
    let payload = catch_unwind(AssertUnwindSafe(|| fixture.manager.focus_next()))
        .expect_err("the entry's panic propagates");
    assert_eq!(payload.downcast_ref::<&str>(), Some(&"entry failure"));
    assert!(fixture.list.has_primary_focus());
    assert!(fixture.manager.focus_next());
    assert!(fixture.after.has_primary_focus(), "traversal keeps working");
}

fn scope_history_restores_through_the_entry() {
    let route = FocusScopeNode::with_debug_label("route");
    let fixture = list_fixture(Some(&route));
    let entered = Rc::new(RefCell::new(Rc::clone(&fixture.rows[1])));
    let target = Rc::clone(&entered);
    let _entry = fixture.list.register_traversal_entry(Rc::new(move || {
        EntryTarget::Node(Rc::clone(&target.borrow()))
    }));
    let _ = fixture.rows[1].request_focus();
    fixture.manager.unfocus();
    *entered.borrow_mut() = Rc::clone(&fixture.rows[2]);
    assert!(route.set_first_focus());
    assert!(
        fixture.rows[2].has_primary_focus(),
        "the scope remembered the list, and entering it asks the list"
    );
}

fn dropping_the_registration_ends_the_unit() {
    let fixture = list_fixture(None);
    let entry = fixture
        .list
        .register_traversal_entry(Rc::new(|| EntryTarget::Unit));
    drop(entry);
    let _ = fixture.list.request_focus();
    assert!(fixture.manager.focus_next());
    assert!(fixture.rows[0].has_primary_focus());
}

// â”€â”€ Keys â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

fn key(state: KeyState, key: Key, code: Code) -> KeyEvent {
    KeyEvent::new(state, key, code, EventTime::from_nanos(0))
}

fn enter(state: KeyState) -> KeyEvent {
    key(state, Key::Named(NamedKey::Enter), Code::Enter)
}

fn tab(press: KeyPress) -> KeyEvent {
    key(KeyState::Down(press), Key::Named(NamedKey::Tab), Code::Tab)
}

/// Count every key event that reaches `node`'s handler.
fn count_keys(node: &Rc<FocusNode>) -> Rc<Cell<usize>> {
    let count = Rc::new(Cell::new(0));
    let seen = Rc::clone(&count);
    node.set_on_key_event(Rc::new(move |_| {
        seen.set(seen.get() + 1);
        KeyEventResult::Handled
    }));
    count
}

#[test]
fn keyboard_focus_contracts() {
    run_rows(&[
        (
            "key_repeats_follow_their_key_down",
            key_repeats_follow_their_key_down,
        ),
        (
            "a_release_after_focus_moved_only_cancels_its_press",
            a_release_after_focus_moved_only_cancels_its_press,
        ),
        (
            "a_press_again_without_its_release_cancels_the_first",
            a_press_again_without_its_release_cancels_the_first,
        ),
        (
            "a_cancellation_that_moves_focus_takes_the_new_press_along",
            a_cancellation_that_moves_focus_takes_the_new_press_along,
        ),
        (
            "a_cancellation_that_forgets_held_keys_keeps_the_new_press",
            a_cancellation_that_forgets_held_keys_keeps_the_new_press,
        ),
        (
            "a_failing_cancellation_stays_the_first_failure",
            a_failing_cancellation_stays_the_first_failure,
        ),
        (
            "traversal hands repeats to the new focus",
            traversal_hands_repeats_to_the_new_focus,
        ),
        (
            "repeats inside a unit follow the unit",
            repeats_inside_a_unit_follow_the_unit,
        ),
        (
            "orphan releases reach only global handlers",
            orphan_releases_reach_only_global_handlers,
        ),
        (
            "input method keys never reach the walk",
            input_method_keys_never_reach_the_walk,
        ),
        (
            "forgotten keys stop repeating",
            forgotten_keys_stop_repeating,
        ),
        (
            "a key-down no release follows is held by nobody",
            a_key_down_no_release_follows_is_held_by_nobody,
        ),
        (
            "an orphan release is reported with the ledger let go",
            an_orphan_release_is_reported_with_the_ledger_let_go,
        ),
        (
            "a panicking handler keeps its key's record",
            panicking_handler_keeps_its_keys_record,
        ),
        (
            "focus is visible after keyboard and assistive moves",
            focus_is_visible_after_keyboard_and_assistive_moves,
        ),
        (
            "a focused node tells what brought the focus",
            a_focused_node_tells_what_brought_the_focus,
        ),
        (
            "a modality change notifies the focused node",
            modality_change_notifies_the_focused_node,
        ),
    ]);
}

/// Enter's key-down moves focus to another node programmatically (opens a
/// page); the held key's repeats and release do nothing there. A fresh press
/// on the new node repeats normally.
fn key_repeats_follow_their_key_down() {
    let (manager, nodes, _attachments) = manager_with_nodes(2);
    let _ = nodes[0].request_focus();
    let opener = Rc::downgrade(&nodes[1]);
    nodes[0].set_on_key_event(Rc::new(move |_| {
        if let Some(page) = opener.upgrade() {
            let _ = page.request_focus();
        }
        KeyEventResult::Handled
    }));
    let page = count_keys(&nodes[1]);

    assert!(
        manager
            .dispatch_key_event(&enter(KeyState::Down(KeyPress::First)))
            .is_handled()
    );
    assert!(nodes[1].has_primary_focus());
    for _ in 0..5 {
        let _ = manager.dispatch_key_event(&enter(KeyState::Down(KeyPress::AutoRepeat)));
    }
    let _ = manager.dispatch_key_event(&enter(KeyState::Up));
    assert_eq!(
        page.get(),
        0,
        "the held key's repeats and release did nothing"
    );

    let _ = manager.dispatch_key_event(&enter(KeyState::Down(KeyPress::First)));
    let _ = manager.dispatch_key_event(&enter(KeyState::Down(KeyPress::AutoRepeat)));
    let _ = manager.dispatch_key_event(&enter(KeyState::Up));
    assert_eq!(page.get(), 3, "a press on the new focus delivers all of it");
}

/// Record the codes of the presses `node` is told were cancelled.
fn record_cancels(node: &Rc<FocusNode>) -> (Rc<RefCell<Vec<Code>>>, FocusNodeRegistration) {
    let cancelled = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&cancelled);
    let registration = node.register_on_key_cancel(Rc::new(move |press: &KeyEvent| {
        assert_eq!(
            press.state,
            KeyState::Down(KeyPress::First),
            "told of the key-down"
        );
        seen.borrow_mut().push(press.code);
    }));
    (cancelled, registration)
}

/// A key held on one node while focus moves to another unit: its release is
/// no key event anywhere, so nothing on the press's path (a root binding
/// resolving at the primary focus) or at the new focus acts on it. Every node
/// on the press's path is told the key was cancelled instead, which ends what
/// the press began (a keyboard scroll).
fn a_release_after_focus_moved_only_cancels_its_press() {
    let (manager, nodes, _attachments) = manager_with_nodes(2);
    let root = manager.root_scope().as_focus_node();
    let _ = nodes[0].request_focus();
    let presser = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&presser);
    nodes[0].set_on_key_event(Rc::new(move |event| {
        seen.borrow_mut().push(event.state);
        if matches!(event.state, KeyState::Down(_)) {
            KeyEventResult::Handled
        } else {
            KeyEventResult::Ignored
        }
    }));
    let releases = Rc::new(Cell::new(0));
    let bound = Rc::clone(&releases);
    root.set_on_key_event(Rc::new(move |event| {
        if event.state == KeyState::Up {
            bound.set(bound.get() + 1);
        }
        KeyEventResult::Ignored
    }));
    let (pressed_cancels, _pressed) = record_cancels(&nodes[0]);
    let (root_cancels, _root) = record_cancels(root);
    let (since_cancels, _since) = record_cancels(&nodes[1]);
    let since = count_keys(&nodes[1]);
    let arrow = |state| key(state, Key::Named(NamedKey::ArrowDown), Code::ArrowDown);

    let _ = manager.dispatch_key_event(&arrow(KeyState::Down(KeyPress::First)));
    assert!(manager.focus_next(), "focus moves to another unit");
    assert!(nodes[1].has_primary_focus());
    let _ = manager.dispatch_key_event(&arrow(KeyState::Down(KeyPress::AutoRepeat)));
    assert!(
        pressed_cancels.borrow().is_empty(),
        "a held key is not cancelled before its release"
    );
    let _ = manager.dispatch_key_event(&arrow(KeyState::Up));
    assert_eq!(
        *presser.borrow(),
        [KeyState::Down(KeyPress::First)],
        "the press's node hears neither the repeats nor the release"
    );
    assert_eq!(
        releases.get(),
        0,
        "no binding on the path hears the release"
    );
    assert_eq!(since.get(), 0, "the node focused since hears nothing");
    assert_eq!(
        *pressed_cancels.borrow(),
        [Code::ArrowDown],
        "the pressed node is told once"
    );
    assert_eq!(
        *root_cancels.borrow(),
        [Code::ArrowDown],
        "and so is its path"
    );
    assert!(since_cancels.borrow().is_empty(), "but not the new focus");

    // A cancel handler that panics: the rest of the path is still told, and
    // the first panic propagates once.
    let _ = nodes[1].request_focus();
    let _ = manager.dispatch_key_event(&arrow(KeyState::Down(KeyPress::First)));
    let failing = nodes[1].register_on_key_cancel(Rc::new(|_: &KeyEvent| {
        panic!("cancel handler failed");
    }));
    let _ = nodes[0].request_focus();
    let failed = catch_unwind(AssertUnwindSafe(|| {
        manager.dispatch_key_event(&arrow(KeyState::Up))
    }));
    assert!(failed.is_err(), "the panic propagates");
    assert_eq!(
        *root_cancels.borrow(),
        [Code::ArrowDown, Code::ArrowDown],
        "after the panic the path is still told"
    );
    drop(failing);
    let _ = manager.dispatch_key_event(&arrow(KeyState::Down(KeyPress::First)));
    assert_eq!(
        *presser.borrow(),
        [
            KeyState::Down(KeyPress::First),
            KeyState::Down(KeyPress::First)
        ],
        "the next press is delivered"
    );
}

/// A key pressed again while its release never arrived, after focus moved to
/// another unit: the new press belongs to the new focus, and the first
/// press's path is told its key was cancelled, since no release will reach
/// it now.
fn a_press_again_without_its_release_cancels_the_first() {
    let (manager, nodes, _attachments) = manager_with_nodes(2);
    let _ = nodes[0].request_focus();
    let (first_cancels, _first) = record_cancels(&nodes[0]);
    let (second_cancels, _second) = record_cancels(&nodes[1]);
    let second = count_keys(&nodes[1]);
    let arrow = |state| key(state, Key::Named(NamedKey::ArrowDown), Code::ArrowDown);

    let _ = manager.dispatch_key_event(&arrow(KeyState::Down(KeyPress::First)));
    assert!(manager.focus_next(), "focus moves to another unit");
    let _ = manager.dispatch_key_event(&arrow(KeyState::Down(KeyPress::First)));
    assert_eq!(
        *first_cancels.borrow(),
        [Code::ArrowDown],
        "the press whose release was lost is cancelled"
    );
    assert_eq!(second.get(), 1, "the new press reaches the new focus");
    let _ = manager.dispatch_key_event(&arrow(KeyState::Up));
    assert_eq!(second.get(), 2, "and so does its release");
    assert!(second_cancels.borrow().is_empty());
    assert_eq!(first_cancels.borrow().len(), 1, "told once");

    // Pressed again in the same unit, the next release still reaches the
    // press's path: nothing is cancelled.
    let _ = manager.dispatch_key_event(&arrow(KeyState::Down(KeyPress::First)));
    let _ = manager.dispatch_key_event(&arrow(KeyState::Down(KeyPress::First)));
    let _ = manager.dispatch_key_event(&arrow(KeyState::Up));
    assert!(second_cancels.borrow().is_empty());
}

/// The cancelled press's handler moves focus: the new press is delivered to
/// that focus, and so is its release.
fn a_cancellation_that_moves_focus_takes_the_new_press_along() {
    let (manager, nodes, _attachments) = manager_with_nodes(3);
    let _ = nodes[0].request_focus();
    let mover = Rc::downgrade(&nodes[2]);
    let _cancel = nodes[0].register_on_key_cancel(Rc::new(move |_: &KeyEvent| {
        if let Some(node) = mover.upgrade() {
            let _ = node.request_focus();
        }
    }));
    let (moved_cancels, _moved) = record_cancels(&nodes[2]);
    let moved = count_keys(&nodes[2]);
    let arrow = |state| key(state, Key::Named(NamedKey::ArrowDown), Code::ArrowDown);

    let _ = manager.dispatch_key_event(&arrow(KeyState::Down(KeyPress::First)));
    let _ = nodes[1].request_focus();
    let _ = manager.dispatch_key_event(&arrow(KeyState::Down(KeyPress::First)));
    assert!(nodes[2].has_primary_focus(), "the cancellation moved focus");
    assert_eq!(
        moved.get(),
        1,
        "the new press reaches the focus it moved to"
    );
    let _ = manager.dispatch_key_event(&arrow(KeyState::Up));
    assert_eq!(moved.get(), 2, "and so does its release");
    assert!(moved_cancels.borrow().is_empty(), "nothing cancels it");
}

/// The cancelled press's handler forgets every held key: the new press is
/// admitted after it, so its release still reaches the focus.
fn a_cancellation_that_forgets_held_keys_keeps_the_new_press() {
    let (manager, nodes, _attachments) = manager_with_nodes(2);
    let _ = nodes[0].request_focus();
    let forgetter = Rc::downgrade(&manager);
    let _cancel = nodes[0].register_on_key_cancel(Rc::new(move |_: &KeyEvent| {
        if let Some(manager) = forgetter.upgrade() {
            manager.forget_pressed_keys();
        }
    }));
    let (second_cancels, _second) = record_cancels(&nodes[1]);
    let second = count_keys(&nodes[1]);
    let arrow = |state| key(state, Key::Named(NamedKey::ArrowDown), Code::ArrowDown);

    let _ = manager.dispatch_key_event(&arrow(KeyState::Down(KeyPress::First)));
    let _ = nodes[1].request_focus();
    let _ = manager.dispatch_key_event(&arrow(KeyState::Down(KeyPress::First)));
    let _ = manager.dispatch_key_event(&arrow(KeyState::Up));
    assert_eq!(
        second.get(),
        2,
        "the new press and its release reach the focus"
    );
    assert!(
        second_cancels.borrow().is_empty(),
        "the new press was not forgotten"
    );
}

/// The cancelled press's handler fails, and so does a listener hearing the
/// new press show focus: the cancellation's failure is the one that
/// propagates, and the new press is still delivered.
fn a_failing_cancellation_stays_the_first_failure() {
    let (manager, nodes, _attachments) = manager_with_nodes(2);
    let _ = nodes[0].request_focus();
    let _cancel = nodes[0].register_on_key_cancel(Rc::new(|_: &KeyEvent| {
        panic!("cancel failure");
    }));
    let second = count_keys(&nodes[1]);
    let arrow = |state| key(state, Key::Named(NamedKey::ArrowDown), Code::ArrowDown);

    let _ = manager.dispatch_key_event(&arrow(KeyState::Down(KeyPress::First)));
    let _ = nodes[1].request_focus();
    manager.note_pointer_input();
    let _subscription = nodes[1].subscribe(|| panic!("modality failure"));
    let failure = catch_unwind(AssertUnwindSafe(|| {
        manager.dispatch_key_event(&arrow(KeyState::Down(KeyPress::First)))
    }))
    .expect_err("the failures propagate");
    assert_eq!(
        flui_foundation::panic::payload_text(failure.as_ref()),
        Some("cancel failure")
    );
    assert_eq!(second.get(), 1, "the new press was delivered");
}

/// Tab moves focus by traversal; its repeats keep moving it.
fn traversal_hands_repeats_to_the_new_focus() {
    let (manager, nodes, _attachments) = manager_with_nodes(4);
    let tabber = Rc::downgrade(&manager);
    manager
        .root_scope()
        .as_focus_node()
        .set_on_key_event(Rc::new(move |_| {
            if let Some(manager) = tabber.upgrade() {
                manager.focus_next();
            }
            KeyEventResult::Handled
        }));
    let _ = nodes[0].request_focus();
    let _ = manager.dispatch_key_event(&tab(KeyPress::First));
    let _ = manager.dispatch_key_event(&tab(KeyPress::AutoRepeat));
    let _ = manager.dispatch_key_event(&tab(KeyPress::AutoRepeat));
    assert!(nodes[3].has_primary_focus());
}

/// A key held on a list row keeps repeating when focus moves to another row
/// of the same list.
fn repeats_inside_a_unit_follow_the_unit() {
    let fixture = list_fixture(None);
    let _entry = fixture
        .list
        .register_traversal_entry(Rc::new(|| EntryTarget::Unit));
    let rows: Vec<_> = fixture.rows.iter().map(Rc::downgrade).collect();
    let presses = Rc::new(Cell::new(0));
    let seen = Rc::clone(&presses);
    fixture.list.set_on_key_event(Rc::new(move |_| {
        seen.set(seen.get() + 1);
        if let Some(row) = rows.get(seen.get()).and_then(std::rc::Weak::upgrade) {
            let _ = row.request_focus();
        }
        KeyEventResult::Handled
    }));
    let _ = fixture.rows[0].request_focus();
    let down = key(
        KeyState::Down(KeyPress::First),
        Key::Named(NamedKey::ArrowDown),
        Code::ArrowDown,
    );
    let _ = fixture.manager.dispatch_key_event(&down);
    let mut repeat = down;
    repeat.state = KeyState::Down(KeyPress::AutoRepeat);
    let _ = fixture.manager.dispatch_key_event(&repeat);
    assert_eq!(presses.get(), 2);
    assert!(fixture.rows[2].has_primary_focus());
}

fn orphan_releases_reach_only_global_handlers() {
    let (manager, nodes, _attachments) = manager_with_nodes(1);
    let _ = nodes[0].request_focus();
    let node_keys = count_keys(&nodes[0]);
    let global = Rc::new(Cell::new(0));
    let seen = Rc::clone(&global);
    manager.add_global_key_handler(Rc::new(move |_| {
        seen.set(seen.get() + 1);
        KeyEventResult::Ignored
    }));
    let _ = manager.dispatch_key_event(&enter(KeyState::Up));
    let _ = manager.dispatch_key_event(&enter(KeyState::Down(KeyPress::AutoRepeat)));
    assert_eq!(node_keys.get(), 0);
    assert_eq!(global.get(), 2);
}

fn input_method_keys_never_reach_the_walk() {
    let (manager, nodes, _attachments) = manager_with_nodes(1);
    let _ = nodes[0].request_focus();
    let node_keys = count_keys(&nodes[0]);
    let composing = enter(KeyState::Down(KeyPress::First)).with_composition(ImeComposition::Active);
    let _ = manager.dispatch_key_event(&composing);
    let _ = manager.dispatch_key_event(&enter(KeyState::Down(KeyPress::AutoRepeat)));
    let _ = manager.dispatch_key_event(&enter(KeyState::Up));
    let process = key(
        KeyState::Down(KeyPress::First),
        Key::Named(NamedKey::Process),
        Code::KeyA,
    );
    let _ = manager.dispatch_key_event(&process);
    let _ = manager.dispatch_key_event(&key(KeyState::Up, Key::character("a"), Code::KeyA));
    assert_eq!(node_keys.get(), 0);
}

fn forgotten_keys_stop_repeating() {
    let (manager, nodes, _attachments) = manager_with_nodes(1);
    let _ = nodes[0].request_focus();
    let node_keys = count_keys(&nodes[0]);
    let (cancelled, _registration) = record_cancels(&nodes[0]);
    let _ = manager.dispatch_key_event(&enter(KeyState::Down(KeyPress::First)));
    manager.forget_pressed_keys();
    assert_eq!(
        *cancelled.borrow(),
        [Code::Enter],
        "the held key's path is told it ended"
    );
    let _ = manager.dispatch_key_event(&enter(KeyState::Down(KeyPress::AutoRepeat)));
    let _ = manager.dispatch_key_event(&enter(KeyState::Up));
    assert_eq!(node_keys.get(), 1);
    assert_eq!(cancelled.borrow().len(), 1, "once");
}

/// A character a host posts without a key (Windows' Alt+numpad entry) reaches
/// the focus as a press, and nothing holds it: no release follows, so losing
/// activation later cancels nothing on its path.
fn a_key_down_no_release_follows_is_held_by_nobody() {
    let (manager, nodes, _attachments) = manager_with_nodes(1);
    let _ = nodes[0].request_focus();
    let node_keys = count_keys(&nodes[0]);
    let (cancelled, _registration) = record_cancels(&nodes[0]);
    let stray = key(
        KeyState::Down(KeyPress::Unpaired),
        Key::character("é"),
        Code::Unidentified,
    );
    assert!(manager.dispatch_key_event(&stray).is_handled());
    assert_eq!(node_keys.get(), 1, "the character reaches the focus");
    manager.forget_pressed_keys();
    assert!(
        cancelled.borrow().is_empty(),
        "a key nobody holds is not cancelled"
    );
}

thread_local! {
    /// What `ReenteringWarning` runs at a focus warning, once.
    static AT_FOCUS_WARNING: RefCell<Option<Rc<dyn Fn()>>> = const { RefCell::new(None) };
}

/// A log subscriber that calls back into the focus manager at its first
/// warning, as a subscriber that forwards to the app may.
struct ReenteringWarning;

impl tracing::Subscriber for ReenteringWarning {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.target().contains("::focus::") && *metadata.level() == tracing::Level::WARN
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
    fn event(&self, _: &tracing::Event<'_>) {
        if let Some(action) = AT_FOCUS_WARNING.with(|slot| slot.borrow_mut().take()) {
            action();
        }
    }
}

/// The release of a code-less key nobody holds is reported, and the report
/// may call back into the manager: the ledger is let go before it.
fn an_orphan_release_is_reported_with_the_ledger_let_go() {
    let (manager, nodes, _attachments) = manager_with_nodes(1);
    let _ = nodes[0].request_focus();
    let node_keys = count_keys(&nodes[0]);
    let reentered = Rc::new(Cell::new(false));
    let seen = Rc::clone(&reentered);
    let reentrant = Rc::clone(&manager);
    AT_FOCUS_WARNING.with(|slot| {
        *slot.borrow_mut() = Some(Rc::new(move || {
            reentrant.forget_pressed_keys();
            seen.set(true);
        }));
    });
    flui_testing::log_capture::disarm_interest_cache();
    let release = key(KeyState::Up, Key::character("é"), Code::Unidentified);
    let result = tracing::subscriber::with_default(ReenteringWarning, || {
        catch_unwind(AssertUnwindSafe(|| manager.dispatch_key_event(&release)))
    });
    AT_FOCUS_WARNING.with(|slot| *slot.borrow_mut() = None);
    assert!(
        !result
            .expect("the report may reenter the manager")
            .is_handled(),
        "an orphan release is no key event"
    );
    assert!(reentered.get(), "the release was reported");
    assert_eq!(node_keys.get(), 0, "the walk does not see it");
}

fn panicking_handler_keeps_its_keys_record() {
    let (manager, nodes, _attachments) = manager_with_nodes(1);
    let _ = nodes[0].request_focus();
    let calls = Rc::new(Cell::new(0));
    let seen = Rc::clone(&calls);
    nodes[0].set_on_key_event(Rc::new(move |_| {
        seen.set(seen.get() + 1);
        assert!(seen.get() > 1, "first press fails");
        KeyEventResult::Handled
    }));
    let failed = catch_unwind(AssertUnwindSafe(|| {
        manager.dispatch_key_event(&enter(KeyState::Down(KeyPress::First)))
    }));
    assert!(failed.is_err());
    let _ = manager.dispatch_key_event(&enter(KeyState::Down(KeyPress::AutoRepeat)));
    let _ = manager.dispatch_key_event(&enter(KeyState::Up));
    assert_eq!(calls.get(), 3);
}

fn focus_is_visible_after_keyboard_and_assistive_moves() {
    let (manager, nodes, _attachments) = manager_with_nodes(2);
    let _ = nodes[0].request_focus();
    assert!(
        !nodes[0].has_visible_focus(),
        "a programmatic focus is not shown"
    );
    assert!(manager.focus_next());
    assert!(nodes[1].has_visible_focus(), "traversal shows focus");
    let _ = nodes[0].request_focus();
    assert!(
        nodes[0].has_visible_focus(),
        "programmatic keeps the modality"
    );
    assert!(!nodes[1].has_visible_focus());

    manager.note_pointer_input();
    assert!(!nodes[0].has_visible_focus(), "a pointer press hides it");
    let alt = key(
        KeyState::Down(KeyPress::First),
        Key::Named(NamedKey::Alt),
        Code::AltLeft,
    );
    let _ = manager.dispatch_key_event(&alt);
    let _ =
        manager.dispatch_key_event(&key(KeyState::Up, Key::Named(NamedKey::Alt), Code::AltLeft));
    assert!(
        !nodes[0].has_visible_focus(),
        "a modifier alone does not show it"
    );
    let _ = manager.dispatch_key_event(&key(
        KeyState::Down(KeyPress::First),
        Key::character("a"),
        Code::KeyA,
    ));
    assert!(nodes[0].has_visible_focus(), "any other key-down shows it");

    manager.note_pointer_input();
    assert_eq!(
        nodes[1].request_focus_with(FocusCause::Assistive),
        FocusRequestOutcome::Focused
    );
    assert!(
        nodes[1].has_visible_focus(),
        "assistive technology shows it"
    );
}

fn a_focused_node_tells_what_brought_the_focus() {
    let (manager, nodes, _attachments) = manager_with_nodes(2);
    assert_eq!(nodes[0].focus_cause(), None);
    let _ = nodes[0].request_focus();
    assert_eq!(nodes[0].focus_cause(), Some(FocusCause::Programmatic));
    let heard = Rc::new(Cell::new(None));
    let _subscription = nodes[1].subscribe({
        let (heard, node) = (Rc::clone(&heard), Rc::downgrade(&nodes[1]));
        move || heard.set(node.upgrade().and_then(|node| node.focus_cause()))
    });
    assert!(manager.focus_next());
    assert_eq!(heard.get(), Some(FocusCause::Traversal), "a listener reads");
    assert_eq!(nodes[0].focus_cause(), None);
    assert!(manager.focus_previous());
    assert_eq!(nodes[0].focus_cause(), Some(FocusCause::TraversalBack));
    // The root scope goes round.
    assert!(nodes[0].previous_focus());
    assert_eq!(nodes[1].focus_cause(), Some(FocusCause::TraversalBack));
}

fn modality_change_notifies_the_focused_node() {
    let (manager, nodes, _attachments) = manager_with_nodes(1);
    assert!(manager.focus_next());
    let notified = Rc::new(Cell::new(0));
    let seen = Rc::clone(&notified);
    let _subscription = nodes[0].subscribe(move || seen.set(seen.get() + 1));
    manager.note_pointer_input();
    manager.note_pointer_input();
    assert_eq!(notified.get(), 1, "only a change notifies");
    assert!(manager.focus_next(), "Tab wraps onto the only node");
    assert_eq!(notified.get(), 2, "and shows its focus again");
    assert!(nodes[0].has_visible_focus());
}

/// A key is tapped when its press stands alone until its release.
#[test]
fn a_tap_is_a_press_nothing_went_with() {
    let down = |named, code| key(KeyState::Down(KeyPress::First), Key::Named(named), code);
    let up = |named, code| key(KeyState::Up, Key::Named(named), code);
    let alt = || down(NamedKey::Alt, Code::AltLeft).with_modifiers(Modifiers::ALT);
    let release = || up(NamedKey::Alt, Code::AltLeft);
    let manager = FocusManager::new();
    let taps = |between: &dyn Fn()| {
        let _ = manager.dispatch_key_event(&alt());
        between();
        manager.is_tap(&release())
    };
    assert!(taps(&|| {}));
    assert!(!manager.is_tap(&alt()), "a press ends nothing");
    assert!(!manager.is_tap(&up(NamedKey::Alt, Code::AltRight)));
    let again = key(
        KeyState::Down(KeyPress::AutoRepeat),
        Key::Named(NamedKey::Alt),
        Code::AltLeft,
    );
    let hold = || {
        let _ = manager.dispatch_key_event(&again);
    };
    assert!(taps(&hold), "held");

    assert!(!taps(&|| manager.note_pointer_input()), "a press with it");
    assert!(!taps(&|| manager.interrupt_tap()), "a wheel with it");
    assert!(!taps(&|| manager.forget_pressed_keys()), "the window left");
    let tab = down(NamedKey::Tab, Code::Tab).with_modifiers(Modifiers::ALT);
    let tab_up = up(NamedKey::Tab, Code::Tab).with_modifiers(Modifiers::ALT);
    assert!(!taps(&|| {
        let _ = manager.dispatch_key_event(&tab);
        let _ = manager.dispatch_key_event(&tab_up);
    }));
    let screenshot = up(NamedKey::PrintScreen, Code::PrintScreen);
    assert!(
        !taps(&|| {
            let _ = manager.dispatch_key_event(&screenshot);
        }),
        "a chord the system took leaves its release"
    );
    assert!(taps(&|| {}));
    let _ = manager.dispatch_key_event(&release());
    assert!(!manager.is_tap(&release()), "a tap ends once");
    let with_control = alt().with_modifiers(Modifiers::ALT | Modifiers::CONTROL);
    let _ = manager.dispatch_key_event(&with_control);
    assert!(!manager.is_tap(&release()), "Control was held");
    let _ = manager.dispatch_key_event(&release());

    let letter = |state| key(state, Key::character("a"), Code::KeyA);
    let _ = manager.dispatch_key_event(&letter(KeyState::Down(KeyPress::First)));
    assert!(!taps(&|| {}), "a letter was held");
    let _ = manager.dispatch_key_event(&letter(KeyState::Up));
    let _ = manager.dispatch_key_event(&release());
    let repeat = letter(KeyState::Down(KeyPress::AutoRepeat));
    assert!(
        !taps(&|| {
            let _ = manager.dispatch_key_event(&repeat);
        }),
        "a letter pressed in another window is held"
    );
    let right = down(NamedKey::Alt, Code::AltRight).with_modifiers(Modifiers::ALT);
    assert!(!taps(&|| {
        let _ = manager.dispatch_key_event(&right);
        assert!(!manager.is_tap(&up(NamedKey::Alt, Code::AltRight)));
        let _ = manager.dispatch_key_event(&up(NamedKey::Alt, Code::AltRight));
    }));
}

/// A tap ends with its release though a handler of that panics.
#[test]
fn a_tap_ends_as_a_handler_of_its_release_panics() {
    let alt = |state| key(state, Key::Named(NamedKey::Alt), Code::AltLeft);
    let manager = FocusManager::new();
    manager.add_global_key_handler(Rc::new(|event: &KeyEvent| {
        assert_ne!(event.state, KeyState::Up, "the handler's own failure");
        KeyEventResult::Ignored
    }));
    let _ = manager.dispatch_key_event(&alt(KeyState::Down(KeyPress::First)));
    assert!(manager.is_tap(&alt(KeyState::Up)));
    let release = std::panic::AssertUnwindSafe(|| manager.dispatch_key_event(&alt(KeyState::Up)));
    assert!(std::panic::catch_unwind(release).is_err());
    assert!(!manager.is_tap(&alt(KeyState::Up)));
}

/// `ReadingOrderPolicy` goes by the reading place alone. What has none, a drawn node of a
/// [`RectOnly`] or one nothing positions, follows in the order of attachment, wherever it is drawn.
#[test]
fn tab_goes_by_place_and_then_by_attachment() {
    use flui_foundation::ReadingPlace;
    use flui_foundation::geometry::Rect;
    use flui_interaction::focus::{FocusPosition, RectOnly};

    struct InSlot(usize);
    impl FocusPosition for InSlot {
        fn rect(&self) -> Option<Rect<f64>> {
            None
        }

        fn reading_place(&self) -> Option<ReadingPlace> {
            let mut place = ReadingPlace::default();
            place.enter_child(self.0, 0);
            Some(place)
        }
    }

    let manager = FocusManager::new();
    let nodes =
        ["drawn first", "third", "unplaced", "first", "second"].map(FocusNode::with_debug_label);
    let _attachments = nodes
        .each_ref()
        .map(|node| manager.root_scope().attach_node(node).expect("attach"));
    nodes[0].set_position(Rc::new(RectOnly(|| {
        Some(Rect::from_xywh(0.0, 0.0, 10.0, 10.0))
    })));
    for (node, slot) in [(1, 3), (3, 1), (4, 2)] {
        nodes[node].set_position(Rc::new(InSlot(slot)));
    }
    let visited: Vec<_> = manager
        .traversal_order()
        .iter()
        .map(|node| {
            nodes
                .iter()
                .position(|other| Rc::ptr_eq(other, node))
                .expect("a node of this test")
        })
        .collect();
    assert_eq!(visited, [3, 4, 1, 0, 2]);
}
