//! [`Focus`], [`FocusScope`] and [`ExcludeFocus`] against a mounted tree:
//! attachment, autofocus, focus-change callbacks, exclusion and
//! groups. The order Tab visits them in is `tab_order`.

use std::cell::Cell;
use std::rc::Rc;

use flui_interaction::focus::{FocusNode, FocusScopeNode};
use flui_view::ViewExt;
use flui_view::element::ElementKind;
use flui_view::prelude::*;
use flui_widgets::{Focus, FocusChangeHandler, FocusScope};
use flui_widgets::{Positioned, SizedBox, Stack};

use flui_protocol::geometry::LogicalPoint;
use flui_testing::scenario::{HeldPointer, TestWindow, Tester, WindowSpec, find};

fn traversal_field(node: &Rc<FocusNode>, x: f64, y: f64) -> BoxedView {
    Positioned::new(Focus::new(SizedBox::new(10.0, 10.0)).focus_node(Rc::clone(node)))
        .left(x)
        .top(y)
        .width(10.0)
        .height(10.0)
        .into_view()
        .boxed()
}

#[test]
pub(crate) fn traversal_groups_order_blocks_without_creating_focus_scopes() {
    use flui_interaction::focus::{
        FocusTraversalPolicy, ReadingOrderPolicy, TraversalEdgeBehavior,
    };
    use flui_widgets::FocusTraversalGroup;
    #[derive(Debug)]
    struct Reverse;
    impl FocusTraversalPolicy for Reverse {
        fn order(&self, nodes: &mut [Rc<FocusNode>]) {
            ReadingOrderPolicy.order(nodes);
            nodes.reverse();
        }
    }
    let scope = FocusScopeNode::new();
    let nodes: Vec<_> = (0..4).map(|_| FocusNode::new()).collect();
    let group = FocusTraversalGroup::new(Stack::new(vec![
        traversal_field(&nodes[1], 20.0, 0.0),
        traversal_field(&nodes[2], 40.0, 0.0),
    ]))
    .policy(Rc::new(Reverse))
    .edge_behavior(TraversalEdgeBehavior::ParentScope);
    let mut t = Tester::mount(FocusScope::with_external_node(
        Rc::clone(&scope),
        Stack::new(vec![
            traversal_field(&nodes[0], 0.0, 0.0),
            group.into_view().boxed(),
            traversal_field(&nodes[3], 60.0, 0.0),
        ]),
    ));
    assert!(
        Rc::ptr_eq(&nodes[1].enclosing_scope().expect("existing scope"), &scope),
        "a policy group does not introduce focus history or autofocus scope semantics"
    );
    let manager = t.platform().focus_manager();
    let _ = nodes[0].request_focus();
    for index in [2, 1, 3, 0] {
        assert!(manager.dispatch_key_event(&tab_event(false)).is_handled());
        assert!(
            nodes[index].has_primary_focus(),
            "forward group target {index}"
        );
    }
    for index in [3, 1, 2, 0] {
        assert!(manager.dispatch_key_event(&tab_event(true)).is_handled());
        assert!(
            nodes[index].has_primary_focus(),
            "reverse group target {index}"
        );
    }
    t.finish();
}

#[test]
pub(crate) fn nested_scope_edges_visit_the_containing_group_and_reuse_policy_order() {
    use flui_interaction::focus::{
        FocusTraversalPolicy, KeyEventResult, ReadingOrderPolicy, TraversalEdgeBehavior,
    };
    use flui_widgets::FocusTraversalGroup;
    use std::cell::Cell;
    #[derive(Debug)]
    struct CountingPolicy(Rc<Cell<usize>>);
    impl FocusTraversalPolicy for CountingPolicy {
        fn order(&self, nodes: &mut [Rc<FocusNode>]) {
            self.0.set(self.0.get() + 1);
            ReadingOrderPolicy.order(nodes);
        }
    }
    for edge in [
        TraversalEdgeBehavior::Stop,
        TraversalEdgeBehavior::ParentScope,
    ] {
        let source = FocusNode::new();
        let outside = FocusNode::new();
        let calls = Rc::new(Cell::new(0));
        let inner = FocusTraversalGroup::new(
            Focus::new(SizedBox::new(10.0, 10.0)).focus_node(Rc::clone(&source)),
        )
        .policy(Rc::new(CountingPolicy(Rc::clone(&calls))))
        .edge_behavior(TraversalEdgeBehavior::ParentScope);
        let outer = FocusTraversalGroup::new(
            FocusScope::new(inner).edge_behavior(TraversalEdgeBehavior::ParentScope),
        )
        .edge_behavior(edge);
        let mut t = Tester::mount(Stack::new(vec![
            Positioned::new(outer)
                .left(0.0)
                .top(0.0)
                .width(10.0)
                .height(10.0)
                .into_view()
                .boxed(),
            traversal_field(&outside, 100.0, 0.0),
        ]));
        let manager = t.platform().focus_manager();
        let _ = source.request_focus();
        let result = manager.dispatch_key_event(&tab_event(false));
        assert_eq!(
            calls.get(),
            1,
            "parent retries reuse the inner group's in-flight policy order"
        );
        match edge {
            TraversalEdgeBehavior::Stop => {
                assert_eq!(result, KeyEventResult::SkipRemainingHandlers);
                assert!(source.has_primary_focus());
            }
            TraversalEdgeBehavior::ParentScope => {
                assert_eq!(result, KeyEventResult::Handled);
                assert!(outside.has_primary_focus());
            }
            _ => unreachable!(),
        }
        t.finish();
    }
}

#[test]
pub(crate) fn typed_focus_overrides_fall_back_after_target_invalidation() {
    use flui_interaction::focus::FocusTraversalOverrides;
    let nodes = [FocusNode::new(), FocusNode::new(), FocusNode::new()];
    let scope = FocusScopeNode::new();
    let first = Positioned::new(
        Focus::new(SizedBox::new(10.0, 10.0))
            .focus_node(Rc::clone(&nodes[0]))
            .traversal_overrides(FocusTraversalOverrides::default().with_next(&nodes[2])),
    )
    .left(0.0)
    .top(0.0)
    .width(10.0)
    .height(10.0)
    .into_view()
    .boxed();
    let mut t = Tester::mount(FocusScope::with_external_node(
        scope,
        Stack::new(vec![
            first,
            traversal_field(&nodes[1], 20.0, 0.0),
            traversal_field(&nodes[2], 40.0, 0.0),
        ]),
    ));
    let manager = t.platform().focus_manager();
    let _ = nodes[0].request_focus();
    assert!(manager.dispatch_key_event(&tab_event(false)).is_handled());
    assert!(
        nodes[2].has_primary_focus(),
        "explicit weak target wins over reading order"
    );
    nodes[2].set_can_request_focus(false);
    let _ = nodes[0].request_focus();
    assert!(manager.dispatch_key_event(&tab_event(false)).is_handled());
    assert!(
        nodes[1].has_primary_focus(),
        "disabled override falls back to policy"
    );
    let foreign = FocusNode::new();
    let foreign_manager = flui_interaction::focus::FocusManager::new();
    let _attachment = foreign_manager
        .root_scope()
        .attach_node(&foreign)
        .expect("foreign attachment");
    let _replacement = nodes[0]
        .register_traversal_overrides(FocusTraversalOverrides::default().with_next(&foreign));
    let _ = nodes[0].request_focus();
    assert!(manager.dispatch_key_event(&tab_event(false)).is_handled());
    assert!(nodes[1].has_primary_focus());
    assert!(
        !foreign.has_primary_focus(),
        "an override cannot cross presentation ownership"
    );
    t.finish();
}

#[test]
pub(crate) fn arrow_traversal_prefers_the_beam_and_respects_group_edges() {
    use flui_interaction::focus::{KeyEventResult, TraversalEdgeBehavior};
    use flui_platform::{
        EventTime,
        input::keyboard::{Code, Key, KeyEvent, KeyPress, KeyState, NamedKey},
    };
    use flui_widgets::FocusTraversalGroup;
    let origin = FocusNode::new();
    let diagonal = FocusNode::new();
    let beam = FocusNode::new();
    let outside = FocusNode::new();
    let group = FocusTraversalGroup::new(Stack::new(vec![
        traversal_field(&origin, 0.0, 0.0),
        traversal_field(&diagonal, 20.0, 30.0),
        traversal_field(&beam, 80.0, 0.0),
    ]))
    .edge_behavior(TraversalEdgeBehavior::Stop);
    let mut t = Tester::mount(Stack::new(vec![
        group.into_view().boxed(),
        traversal_field(&outside, 120.0, 0.0),
    ]));
    let manager = t.platform().focus_manager();
    let right = KeyEvent::new(
        KeyState::Down(KeyPress::First),
        Key::Named(NamedKey::ArrowRight),
        Code::ArrowRight,
        EventTime::from_nanos(0),
    );
    let left = KeyEvent::new(
        KeyState::Down(KeyPress::First),
        Key::Named(NamedKey::ArrowLeft),
        Code::ArrowLeft,
        EventTime::from_nanos(0),
    );
    let _ = origin.request_focus();
    assert_eq!(manager.dispatch_key_event(&right), KeyEventResult::Handled);
    assert!(
        beam.has_primary_focus(),
        "beam overlap beats a closer diagonal candidate"
    );
    assert_eq!(
        manager.dispatch_key_event(&right),
        KeyEventResult::SkipRemainingHandlers
    );
    assert!(
        beam.has_primary_focus(),
        "Stop does not leave the group or consume native default handling"
    );
    assert_eq!(manager.dispatch_key_event(&left), KeyEventResult::Handled);
    assert!(origin.has_primary_focus());
    t.finish();
}

#[test]
pub(crate) fn widget_scope_edge_configuration_reaches_the_tab_path() {
    use flui_interaction::focus::{KeyEventResult, TraversalEdgeBehavior};
    for edge in [
        TraversalEdgeBehavior::Stop,
        TraversalEdgeBehavior::LeaveView,
        TraversalEdgeBehavior::ClosedLoop,
    ] {
        let nodes = [FocusNode::new(), FocusNode::new()];
        let mut t = Tester::mount(
            FocusScope::new(Stack::new(vec![
                traversal_field(&nodes[0], 0.0, 0.0),
                traversal_field(&nodes[1], 20.0, 0.0),
            ]))
            .edge_behavior(edge),
        );
        let manager = t.platform().focus_manager();
        let _ = nodes[1].request_focus();
        let result = manager.dispatch_key_event(&tab_event(false));
        match edge {
            TraversalEdgeBehavior::ClosedLoop => {
                assert_eq!(result, KeyEventResult::Handled);
                assert!(nodes[0].has_primary_focus());
            }
            TraversalEdgeBehavior::Stop => {
                assert_eq!(result, KeyEventResult::SkipRemainingHandlers);
                assert!(nodes[1].has_primary_focus());
            }
            TraversalEdgeBehavior::LeaveView => {
                assert_eq!(result, KeyEventResult::SkipRemainingHandlers);
                assert!(manager.primary_focus().is_none());
            }
            TraversalEdgeBehavior::ParentScope => {
                unreachable!("the row never builds a parent scope")
            }
            _ => unreachable!("this row lists only the behaviors above"),
        }
        t.finish();
    }

    // A page with nothing to focus holds the focus itself, and Tab takes it out of the view.
    let scope = FocusScopeNode::new();
    let page = SizedBox::new(10.0, 10.0);
    let mut t = Tester::mount(
        FocusScope::with_external_node(Rc::clone(&scope), page)
            .edge_behavior(TraversalEdgeBehavior::LeaveView),
    );
    assert!(scope.set_first_focus() && scope.as_focus_node().has_primary_focus());
    let result = t
        .platform()
        .focus_manager()
        .dispatch_key_event(&tab_event(false));
    assert_eq!(result, KeyEventResult::SkipRemainingHandlers);
    assert!(t.platform().focus_manager().primary_focus().is_none());
    // What the page shows later does not take it back.
    let late = FocusNode::new();
    let _late = scope.attach_node(&late).expect("a field of the page");
    assert!(t.platform().focus_manager().primary_focus().is_none());
    t.finish();
}

/// A root that can drop the focus subtree without changing its own type —
/// `swap_root` dispatches by `TypeId`.
#[derive(Clone)]
struct Host {
    show: bool,
    scope: Rc<FocusScopeNode>,
    node: Rc<FocusNode>,
    autofocus: bool,
    on_focus_change: Option<FocusChangeHandler>,
}

impl View for Host {
    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::stateless(self)
    }
}

impl StatelessView for Host {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        if !self.show {
            return SizedBox::new(1.0, 1.0).into_view().boxed();
        }
        let mut focus = Focus::new(SizedBox::new(10.0, 10.0))
            .focus_node(Rc::clone(&self.node))
            .autofocus(self.autofocus);
        if let Some(handler) = &self.on_focus_change {
            let handler = Rc::clone(handler);
            focus = focus.on_focus_change(move |ctx, focused| handler(ctx, focused));
        }
        FocusScope::with_external_node(Rc::clone(&self.scope), focus)
            .into_view()
            .boxed()
    }
}

/// The mount shape: the widget scope hangs under the
/// presentation's standard shortcut focus, the node hangs under the
/// widget scope, and unmounting detaches both and releases primary focus.
///
/// Also covers autofocus on mount.
///
/// Red-check: have the nearest focus node always be the root scope; the node
/// parents to the root and the first assertion fails.
/// ```diff
/// src/interaction/focus.rs
/// -    ctx.depend_on::<FocusParent, _>(|provider| Rc::clone(&provider.parent))
/// -        .or_else(|| FocusTreeRoot::maybe_of(ctx))
/// +    FocusTreeRoot::maybe_of(ctx)
/// ```
#[test]
pub(crate) fn a_focus_widget_attaches_under_the_nearest_scope_and_unmount_releases() {
    let scope = FocusScopeNode::with_debug_label("host-scope");
    let node = FocusNode::with_debug_label("host-node");
    let mut t = Tester::mount(Host {
        show: true,
        scope: Rc::clone(&scope),
        node: Rc::clone(&node),
        autofocus: true,
        on_focus_change: None,
    });
    let manager = t.platform().focus_manager();

    assert_eq!(
        node.parent().map(|parent| parent.id()),
        Some(scope.as_focus_node().id()),
        "the node hangs under the widget scope, not the root"
    );
    let traversal_parent = scope
        .as_focus_node()
        .parent()
        .expect("the widget scope has the presentation traversal parent");
    assert_eq!(traversal_parent.debug_label(), Some("Shortcuts"));
    assert_eq!(
        traversal_parent.parent().map(|parent| parent.id()),
        Some(manager.root_scope().as_focus_node().id()),
        "the presentation traversal focus hangs under the root scope"
    );
    assert!(
        node.has_primary_focus(),
        "autofocus focused the node on mount"
    );
    assert_eq!(
        scope.focused_child().map(|focused| focused.id()),
        Some(node.id())
    );

    t.replace_root(Host {
        show: false,
        scope: Rc::clone(&scope),
        node: Rc::clone(&node),
        autofocus: true,
        on_focus_change: None,
    });

    assert!(!node.is_attached(), "unmount detached the node");
    assert!(
        !scope.as_focus_node().is_attached(),
        "unmount detached the widget scope"
    );
    // Disposal publishes nothing; the frame's settling step moves the focus
    // to a successor, and with no candidate left it releases it.
    assert!(
        manager.primary_focus().is_none(),
        "a disposed focused widget releases the primary focus"
    );
    t.finish();
}

/// A keyed focusable field: its key keeps its element, and so its widget-owned
/// focus node, across a rebuild that reorders the fields.
#[derive(Clone, StatelessView)]
struct Field {
    #[view(key)]
    key: flui_foundation::ValueKey<&'static str>,
    on_focus_change: Option<FocusChangeHandler>,
}

impl Field {
    fn new(name: &'static str) -> Self {
        Self {
            key: flui_foundation::ValueKey::new(name),
            on_focus_change: None,
        }
    }
}

impl StatelessView for Field {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let mut focus = Focus::new(SizedBox::new(10.0, 10.0)).debug_label(self.key.value());
        if let Some(handler) = &self.on_focus_change {
            let handler = Rc::clone(handler);
            focus = focus.on_focus_change(move |ctx, focused| handler(ctx, focused));
        }
        focus
    }
}

/// The fields of one screen, top to bottom.
#[derive(Clone)]
struct Fields(Vec<&'static str>);

impl View for Fields {
    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::stateless(self)
    }
}

impl StatelessView for Fields {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        flui_widgets::Column::new(
            self.0
                .iter()
                .map(|&name| Field::new(name).into_view().boxed())
                .collect::<Vec<_>>(),
        )
    }
}

/// Where focus is after `after` replaces `before` with the field named
/// `focused` in focus, and every focus edge the replacement published, by
/// debug label.
type Edge = (Option<String>, Option<String>);

fn focus_after_rebuild(
    before: &[&'static str],
    focused: &str,
    after: &[&'static str],
) -> (Option<String>, Vec<Edge>) {
    let label = |node: Option<Rc<FocusNode>>| node.and_then(|n| n.debug_label().map(String::from));
    let mut t = Tester::mount(Fields(before.to_vec()));
    let manager = t.platform().focus_manager();
    while label(manager.primary_focus()).as_deref() != Some(focused) {
        assert!(manager.focus_next(), "Tab reaches {focused}");
    }
    let edges = Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = Rc::clone(&edges);
    let _listener = manager.listen(move |old, new| {
        seen.borrow_mut().push((label(old), label(new)));
    });
    t.replace_root(Fields(after.to_vec()));
    let edges = edges.borrow().clone();
    let focused = label(manager.primary_focus());
    t.finish();
    (focused, edges)
}

#[test]
pub(crate) fn rebuild_with_the_same_keys_keeps_focus() {
    let (focused, edges) = focus_after_rebuild(&["a", "b", "c"], "b", &["c", "a", "b"]);
    assert_eq!(focused.as_deref(), Some("b"));
    assert!(edges.is_empty(), "no edge for a kept field: {edges:?}");
}

/// A removed focused field hands focus, in the frame that removed it and
/// without any input, to the next field in order in one edge that never
/// passes through `None` while a field remains.
///
/// Red-check: drop the settling step from the runtime's frame: the removed
/// field stays primary until the next input, and this test fails.
/// ```diff
/// /crates/flui-runtime/src/ui_runtime/frame.rs
/// -        if Self::settle_orphaned_focus(presentation) {
/// +        if false {
/// ```
#[test]
pub(crate) fn removal_moves_focus_to_the_next_field() {
    let (focused, edges) = focus_after_rebuild(&["a", "b", "c"], "b", &["a", "c"]);
    assert_eq!(focused.as_deref(), Some("c"));
    assert_eq!(
        edges,
        [(Some("b".to_owned()), Some("c".to_owned()))],
        "one edge, never through None"
    );
}

#[test]
pub(crate) fn removing_the_last_field_moves_focus_to_the_first() {
    let (focused, edges) = focus_after_rebuild(&["a", "b", "c"], "c", &["a", "b"]);
    assert_eq!(focused.as_deref(), Some("a"));
    assert_eq!(edges, [(Some("c".to_owned()), Some("a".to_owned()))]);
}

#[test]
pub(crate) fn reload_of_every_key_publishes_one_edge() {
    let (focused, edges) = focus_after_rebuild(&["a", "b", "c"], "b", &["d", "e", "f"]);
    assert!(
        matches!(focused.as_deref(), Some("d" | "e" | "f")),
        "focus lands on a reloaded field, got {focused:?}"
    );
    assert_eq!(edges.len(), 1, "one edge for the whole reload: {edges:?}");
    assert_eq!(edges[0].0.as_deref(), Some("b"));
    assert_eq!(edges[0].1, focused);
}

#[test]
pub(crate) fn removing_every_field_releases_focus() {
    let (focused, edges) = focus_after_rebuild(&["a", "b"], "a", &[]);
    assert_eq!(focused, None);
    assert_eq!(edges, [(Some("a".to_owned()), None)]);
}

/// The successor's focus callback writes state; the frame that removed the
/// focused field rebuilds that state's reader before it paints, once: when
/// that rebuild removes the successor too, the next frame moves focus on.
#[test]
pub(crate) fn the_successor_rebuilds_in_the_frame_that_moved_focus() {
    use crate::common::{ProbeSignals, SignalProbe};
    use std::cell::Cell;

    let show_first = Rc::new(Cell::new(true));
    let shown = Rc::clone(&show_first);
    let probe = SignalProbe::new(move |ProbeSignals { count, .. }| {
        let mut second = Field::new("b");
        // Only the gain writes: teardown's loss arrives after the owner closed.
        second.on_focus_change = Some(Rc::new(move |ctx, focused| {
            if focused {
                count
                    .set(ctx, 1)
                    .expect("the focus edge may write the probe signal");
            }
        }));
        let mut fields = Vec::new();
        if shown.get() {
            fields.push(Field::new("a").into_view().boxed());
        }
        fields.push(second.into_view().boxed());
        flui_widgets::Column::new(fields)
    });
    let mut t = Tester::mount(probe.view());
    let manager = t.platform().focus_manager();
    assert!(manager.focus_next());
    assert_eq!(probe.reads(), [0]);

    show_first.set(false);
    t.replace_root(probe.view());
    assert_eq!(
        probe.reads(),
        [0, 0, 1],
        "one frame: the removal's build, then the successor's rebuild"
    );

    // The successor's rebuild removes the successor itself: the frame has had
    // its one repeat, so focus leaves it only in the next frame.
    let label = |node: Option<Rc<FocusNode>>| node.and_then(|n| n.debug_label().map(String::from));
    let (show_a, show_b) = (Rc::new(Cell::new(true)), Rc::new(Cell::new(true)));
    let (shown_a, shown_b) = (Rc::clone(&show_a), Rc::clone(&show_b));
    let probe = SignalProbe::new(move |ProbeSignals { count, .. }| {
        let mut fields = Vec::new();
        if shown_a.get() {
            fields.push(Field::new("a").into_view().boxed());
        }
        if shown_b.get() {
            let mut second = Field::new("b");
            let hide = Rc::clone(&shown_b);
            second.on_focus_change = Some(Rc::new(move |ctx, focused| {
                if focused && hide.replace(false) {
                    count
                        .set(ctx, 1)
                        .expect("the focus edge may write the probe signal");
                }
            }));
            fields.push(second.into_view().boxed());
        }
        fields.push(Field::new("c").into_view().boxed());
        flui_widgets::Column::new(fields)
    });
    t.finish();

    let mut t = Tester::mount(probe.view());
    let manager = t.platform().focus_manager();
    assert!(manager.focus_next());
    assert_eq!(label(manager.primary_focus()).as_deref(), Some("a"));
    let edges = Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = Rc::clone(&edges);
    let _listener = manager.listen(move |old, new| {
        seen.borrow_mut().push((label(old), label(new)));
    });
    let pair = |old: &str, new: &str| (Some(old.to_owned()), Some(new.to_owned()));

    show_a.set(false);
    t.replace_root(probe.view());
    assert!(!show_b.get(), "the successor's focus callback removed it");
    assert_eq!(
        *edges.borrow(),
        [pair("a", "b")],
        "the frame repeats once: the successor's own removal waits"
    );
    t.pump();
    assert_eq!(
        *edges.borrow(),
        [pair("a", "b"), pair("b", "c")],
        "the next frame moves focus on"
    );
    t.finish();
}

// ------------------------------------------------------------------
// Focus::of / Focus::maybe_of / FocusScope::of
// ------------------------------------------------------------------

fn tab_event(backward: bool) -> flui_platform::input::keyboard::KeyEvent {
    use flui_platform::{
        EventTime,
        input::keyboard::{Code, Key, KeyEvent, KeyPress, KeyState, Modifiers, NamedKey},
    };
    KeyEvent::new(
        KeyState::Down(KeyPress::First),
        Key::Named(NamedKey::Tab),
        Code::Tab,
        EventTime::from_nanos(0),
    )
    .with_modifiers(if backward {
        Modifiers::SHIFT
    } else {
        Modifiers::NONE
    })
}

/// Event context (ADR-0086): the focus edge and the key handler run inside a
/// write the `Focus` opens from the writer source it acquired in
/// `init_state`.
pub(crate) mod event_context {
    use std::cell::RefCell;
    use std::rc::Rc;

    use flui_interaction::focus::FocusNode;
    use flui_view::prelude::*;
    use flui_widgets::Focus;
    use flui_widgets::SizedBox;

    use crate::common::{ProbeSignals, SignalProbe};
    use flui_testing::scenario::Tester;

    #[test]
    pub(crate) fn replacing_a_focused_node_delivers_a_writable_loss_and_new_gain() {
        let old_node = FocusNode::with_debug_label("old-signal-focus");
        let new_node = FocusNode::with_debug_label("new-signal-focus");
        let selected = Rc::new(RefCell::new(Rc::clone(&old_node)));
        let configuration = Rc::clone(&selected);
        let edges = Rc::new(RefCell::new(Vec::new()));
        let recorded = Rc::clone(&edges);
        let probe = SignalProbe::new(move |ProbeSignals { count, .. }| {
            let recorded = Rc::clone(&recorded);
            Focus::new(SizedBox::new(10.0, 10.0))
                .focus_node(Rc::clone(&configuration.borrow()))
                .on_focus_change(move |ctx, focused| {
                    recorded.borrow_mut().push(focused);
                    count.set(ctx, u32::from(focused))
                })
        });
        let mut t = Tester::mount(probe.view());
        let _ = old_node.request_focus();
        assert_eq!(probe.value(), Ok(1));

        *selected.borrow_mut() = Rc::clone(&new_node);
        t.replace_root(probe.view());
        assert!(!old_node.has_focus());
        assert_eq!(probe.value(), Ok(0), "replacement delivered its loss");
        let _ = new_node.request_focus();
        assert_eq!(probe.value(), Ok(1));
        assert_eq!(*edges.borrow(), [true, false, true]);
        let _ = old_node.request_focus();
        assert_eq!(
            *edges.borrow(),
            [true, false, true],
            "the retired node cannot notify its old widget"
        );
        t.finish();
    }

    #[test]
    pub(crate) fn a_refused_write_in_a_focus_edge_is_reported_not_panicked() {
        let node = FocusNode::with_debug_label("probe");
        let probe_node = Rc::clone(&node);
        let probe = SignalProbe::new(move |ProbeSignals { released, .. }| {
            Focus::new(SizedBox::new(10.0, 10.0))
                .focus_node(Rc::clone(&probe_node))
                .on_focus_change(move |ctx, _focused| released.set(ctx, 1))
        });
        let _t = Tester::mount(probe.view());

        let (_, log) = flui_testing::log_capture::capture(|| node.request_focus());

        assert!(
            log.contains("an event callback's signal write was refused"),
            "the refusal is logged at the dispatch boundary: {log}"
        );
        assert_eq!(probe.value(), Ok(0));
    }
}

/// An assistive focus request uses the actual mounted focus node, then publishes it.
#[test]
pub(crate) fn platform_focus_requests_the_mounted_node_and_rejects_disabled_focus() {
    use flui_testing::a11y::{Action, ActionRequest, TreeId};
    use flui_widgets::Semantics;

    let node = FocusNode::with_debug_label("assistive-target");
    let mut t = Tester::mount(
        Focus::new(
            Semantics::new()
                .label("assistive target")
                .child(SizedBox::new(10.0, 10.0)),
        )
        .focus_node(Rc::clone(&node)),
    );
    t.pump();
    assert!(!node.has_primary_focus());
    let tree = t.platform().accessibility_tree();
    let target = tree
        .find_by_label("assistive target")
        .expect("named focus target");
    assert!(
        target.supports_action(Action::Focus),
        "focusable control must expose the action"
    );
    let listener = t.platform().accessibility_listener();
    listener(ActionRequest {
        action: Action::Focus,
        target_tree: TreeId::ROOT,
        target_node: target.id(),
        data: None,
    });
    t.pump();
    assert!(
        node.has_primary_focus(),
        "the actual FocusNode accepted assistive focus"
    );
    let tree = t.platform().accessibility_tree();
    assert_eq!(
        tree.raw().focus,
        tree.find_by_label("assistive target")
            .expect("live target")
            .id()
    );

    let refused = FocusNode::with_debug_label("disabled-assistive-target");
    t.finish();

    let mut t = Tester::mount(
        Focus::new(
            Semantics::new()
                .label("disabled target")
                .child(SizedBox::new(10.0, 10.0)),
        )
        .focus_node(Rc::clone(&refused))
        .can_request_focus(false),
    );
    let tree = t.platform().accessibility_tree();
    let target = tree
        .find_by_label("disabled target")
        .expect("named disabled target");
    assert!(!target.supports_action(Action::Focus));
    assert!(
        t.platform()
            .accessibility_action(ActionRequest {
                action: Action::Focus,
                target_tree: TreeId::ROOT,
                target_node: target.id(),
                data: None
            })
            .is_err()
    );
    assert!(!refused.has_primary_focus());
    t.finish();
}

/// A rebuild that swaps a host's caller-owned node for one of its own while a
/// focus notification runs is refused, and the next rebuild asking for the
/// same swap makes it: the caller's node leaves the tree then. `Focus` and
/// `FocusScope` each host the node under test beside a trigger whose focus
/// gain rebuilds the tree from inside the notification.
#[test]
pub(crate) fn a_refused_node_replacement_is_made_by_the_next_rebuild() {
    use std::cell::RefCell;

    type Host = Rc<dyn Fn() -> BoxedView>;
    fn field() -> SizedBox {
        SizedBox::new(10.0, 10.0)
    }
    let caller_node = FocusNode::with_debug_label("caller-node");
    let caller_scope = FocusScopeNode::with_debug_label("caller-scope");
    let rows: [(&str, Host, Host, Rc<FocusNode>); 2] = [
        (
            "Focus",
            {
                let node = Rc::clone(&caller_node);
                Rc::new(move || {
                    Focus::new(field())
                        .focus_node(Rc::clone(&node))
                        .into_view()
                        .boxed()
                })
            },
            Rc::new(|| Focus::new(field()).into_view().boxed()),
            Rc::clone(&caller_node),
        ),
        (
            "FocusScope",
            {
                let scope = Rc::clone(&caller_scope);
                Rc::new(move || {
                    FocusScope::with_external_node(Rc::clone(&scope), field())
                        .into_view()
                        .boxed()
                })
            },
            Rc::new(|| FocusScope::new(field()).into_view().boxed()),
            Rc::clone(caller_scope.as_focus_node()),
        ),
    ];
    for (label, before, after, caller) in rows {
        let trigger = FocusNode::with_debug_label("trigger");
        let tree = {
            let trigger = Rc::clone(&trigger);
            move |host: &Host| {
                Stack::new(vec![
                    host(),
                    Focus::new(field())
                        .focus_node(Rc::clone(&trigger))
                        .into_view()
                        .boxed(),
                ])
            }
        };
        let mounted = Tester::mount(tree(&before));
        let mounted = Rc::new(RefCell::new(mounted));
        let manager = mounted.borrow_mut().platform().focus_manager();
        assert!(caller.is_attached(), "{label}: the caller's node is hosted");

        let armed = Rc::new(Cell::new(true));
        let (listener_tester, listener_armed, listener_after, listener_tree) = (
            Rc::clone(&mounted),
            Rc::clone(&armed),
            Rc::clone(&after),
            tree.clone(),
        );
        let listening = manager.listen(move |_, _| {
            if listener_armed.replace(false) {
                let mut t = listener_tester.borrow_mut();
                t.replace_root(listener_tree(&listener_after));
            }
        });
        let _ = trigger.request_focus();
        assert!(!armed.get(), "{label}: the trigger's gain rebuilt the tree");
        assert!(
            caller.is_attached(),
            "{label}: the replacement was refused inside the notification"
        );

        mounted.borrow_mut().replace_root(tree(&after));
        assert!(
            !caller.is_attached(),
            "{label}: the next rebuild asking for the swap made it"
        );
        drop(listening);
        let t = Rc::try_unwrap(mounted).expect("the listener let it go");
        t.into_inner().finish();
    }
}

/// A `Focus` whose external node another owner adopted no longer focuses it
/// on an assistive request: the request reaches the old element, which no
/// longer owns the attachment.
#[test]
pub(crate) fn an_adopted_external_node_ignores_the_old_elements_focus_action() {
    use flui_testing::a11y::{Action, ActionRequest, TreeId};
    use flui_widgets::Semantics;

    let node = FocusNode::with_debug_label("adopted-target");
    let mut t = Tester::mount(
        Focus::new(
            Semantics::new()
                .label("adopted target")
                .child(SizedBox::new(10.0, 10.0)),
        )
        .focus_node(Rc::clone(&node)),
    );
    t.pump();
    let target = t
        .platform()
        .accessibility_tree()
        .find_by_label("adopted target")
        .expect("named focus target")
        .id();
    let adopter = node
        .parent()
        .and_then(|parent| parent.parent())
        .expect("the mounted node hangs below a scope with a parent");
    let _adopted = adopter
        .adopt_node(&node)
        .expect("a live node moves under another owner");

    let listener = t.platform().accessibility_listener();
    listener(ActionRequest {
        action: Action::Focus,
        target_tree: TreeId::ROOT,
        target_node: target,
        data: None,
    });
    t.pump();
    assert!(
        !node.has_primary_focus(),
        "the old element focused a node another owner adopted"
    );
    t.finish();
}

/// A `Focus` disposed after its caller-owned node was adopted elsewhere
/// takes what it installed on the node with it: the node must not keep the
/// old host's focus or key handler alive, and a `Shortcuts` above must not
/// resolve through the old host's actions chain.
#[test]
pub(crate) fn a_superseded_focus_takes_its_record_and_callbacks_when_disposed() {
    use flui_interaction::focus::KeyEventResult;
    use flui_platform::{
        EventTime,
        input::keyboard::{Code, Key, KeyEvent, KeyPress, KeyState, Modifiers},
    };
    use flui_widgets::{Actions, CallbackAction, Intent, Shortcuts, SingleActivator};

    struct SaveIntent;
    impl Intent for SaveIntent {}

    let node = FocusNode::with_debug_label("superseded-host-target");
    // Each is held by one of the old host's handlers alone once its view is
    // gone.
    let captured = Rc::new(());
    let key_captured = Rc::new(());
    let saves = Rc::new(Cell::new(0_u32));
    let tree = |hosted: bool| {
        let child = if hosted {
            let captured = Rc::clone(&captured);
            let key_captured = Rc::clone(&key_captured);
            let saves = Rc::clone(&saves);
            Actions::new(
                Focus::new(SizedBox::new(10.0, 10.0))
                    .focus_node(Rc::clone(&node))
                    .on_focus_change(move |_ctx, _focused| {
                        let _ = &captured;
                    })
                    .on_key_event(move |_ctx, _event| {
                        let _ = &key_captured;
                        KeyEventResult::Ignored
                    }),
            )
            .action(CallbackAction::new(move |_ctx, _intent: &SaveIntent| {
                saves.set(saves.get() + 1);
            }))
            .into_view()
            .boxed()
        } else {
            SizedBox::new(10.0, 10.0).into_view().boxed()
        };
        Shortcuts::new(child).shortcut(SingleActivator::character("s").control(), SaveIntent)
    };
    let ctrl_s = || {
        KeyEvent::new(
            KeyState::Down(KeyPress::First),
            Key::character("s"),
            Code::KeyS,
            EventTime::from_nanos(0),
        )
        .with_modifiers(Modifiers::CONTROL)
    };

    let mut t = Tester::mount(tree(true));
    t.pump();
    let manager = t.platform().focus_manager();
    let _ = node.request_focus();
    assert!(
        manager.dispatch_key_event(&ctrl_s()).is_handled(),
        "the shortcut resolves through the host's chain while it hosts the node"
    );
    assert_eq!(saves.get(), 1, "the host's action ran");

    // The caller takes the node over where it hangs, so the host no longer
    // owns its attachment when it goes.
    let parent = node
        .parent()
        .expect("the mounted node hangs below a parent");
    let _adopted = parent
        .adopt_node(&node)
        .expect("a live node moves under its caller");
    t.replace_root(tree(false));
    t.pump();

    assert_eq!(
        Rc::strong_count(&captured),
        1,
        "the node keeps the disposed host's focus handler alive"
    );
    assert_eq!(
        Rc::strong_count(&key_captured),
        1,
        "the node keeps the disposed host's key handler alive"
    );
    let _ = node.request_focus();
    assert!(node.has_primary_focus(), "the adopted node takes focus");
    let _ = manager.dispatch_key_event(&ctrl_s());
    assert_eq!(
        saves.get(),
        1,
        "the shortcut resolved through the disposed host's chain"
    );
    t.finish();
}

/// Counts how often its state is created, which is how often the subtree
/// under it was torn down and mounted again.
#[derive(Clone, StatefulView)]
struct MountProbe {
    mounts: Rc<Cell<usize>>,
}

struct MountProbeState {
    mounts: Rc<Cell<usize>>,
}

impl std::fmt::Debug for MountProbe {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MountProbe")
    }
}

impl StatefulView for MountProbe {
    type State = MountProbeState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        MountProbeState {
            mounts: Rc::clone(&self.mounts),
        }
    }
}

impl ViewState<MountProbe> for MountProbeState {
    fn init_state(&mut self, _ctx: &dyn LifecycleContext) {
        self.mounts.set(self.mounts.get() + 1);
    }

    fn build(&self, _view: &MountProbe, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(10.0, 10.0)
    }
}

/// Whether a `Focus` can take focus changes nothing about the elements under
/// it: a popup route that makes the page below unfocusable, or an owner that
/// disables one field, must not tear the subtree down and mount it again
/// (which cancels a gesture in flight under it).
///
/// Red-check: wrap the child in `Semantics` only while the node can take
/// focus — the probe mounts a second time on every row.
/// ```diff
/// src/interaction/focus.rs
///  } else {
/// -    Semantics::new()
/// +    return BoxedView::new(
/// +        AnchoredBox::new(self.anchor.clone(), view.child.clone()).into_view(),
/// +    );
///  };
/// ```
#[test]
pub(crate) fn a_focus_keeps_its_subtree_when_it_stops_being_focusable() {
    let own = FocusNode::with_debug_label("own flag");
    let page = FocusScopeNode::new();
    type Flip = Box<dyn Fn(bool)>;
    let rows: [(&str, Flip, Rc<Cell<usize>>, BoxedView); 2] = {
        let (own_mounts, page_mounts) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
        let own_flip = Rc::clone(&own);
        let page_flip = Rc::clone(&page);
        [
            (
                "the node's own flag",
                Box::new(move |can| own_flip.set_can_request_focus(can)),
                Rc::clone(&own_mounts),
                Focus::new(MountProbe { mounts: own_mounts })
                    .focus_node(Rc::clone(&own))
                    .into_view()
                    .boxed(),
            ),
            (
                "the page's scope above it",
                Box::new(move |can| page_flip.as_focus_node().set_can_request_focus(can)),
                Rc::clone(&page_mounts),
                FocusScope::with_external_node(
                    Rc::clone(&page),
                    Focus::new(MountProbe {
                        mounts: page_mounts,
                    }),
                )
                .into_view()
                .boxed(),
            ),
        ]
    };
    for (name, flip, mounts, view) in rows {
        let mut t = Tester::mount(view);
        assert_eq!(mounts.get(), 1, "{name}: mounted once");
        for can in [false, true, false] {
            flip(can);
            t.pump();
            assert_eq!(
                mounts.get(),
                1,
                "{name}: the subtree survives can_request_focus = {can}"
            );
        }
        t.finish();
    }
}

/// A stateless root that makes its scroll controller inside `build`.
#[derive(Clone, Debug, StatelessView)]
struct ControllerInBuild;

impl StatelessView for ControllerInBuild {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        use flui_widgets::{ListView, ScrollController, ScrollView, Text};

        let rows: Vec<_> = (0..40)
            .map(|row| {
                SizedBox::height(50.0)
                    .child(Text::new(format!("row {row}")))
                    .into_view()
                    .boxed()
            })
            .collect();
        ListView::new(50.0, rows).controller(ScrollController::new())
    }
}

/// The first focus gain, which a drag's start causes by focusing its scroll
/// view, flips `has_focus` on every enclosing scope. They update their
/// dependents and nothing else: a root that makes a scroll controller in
/// `build` is not built again under the drag, so its position is the one the
/// contact moves and every step of a held drag paints new content.
///
/// Red-check: have an element's update rebuild its child whether or not the view offered is the
/// one it holds or an equal one; the frames freeze after the first step.
/// ```diff
/// /crates/flui-view/src/element/dispatch.rs
/// -        && core.is_taken_from(shared)
/// +        && false
/// +        && core.is_taken_from(shared)
/// @@
/// -    if new_ref.should_skip_rebuild(core.view()) {
/// +    if false && new_ref.should_skip_rebuild(core.view()) {
/// ```
#[test]
pub(crate) fn the_first_focus_gain_does_not_rebuild_the_app_under_a_drag() {
    let window = TestWindow::new(WindowSpec::new(400, 300));
    let mut t = Tester::mount_in(ControllerInBuild, window);
    let row_top = |t: &mut Tester| {
        t.read(&find::text("row 3"))
            .surface_rect
            .expect("laid out")
            .y
    };
    let finger = HeldPointer::touch();
    finger.press(&mut t, LogicalPoint::new(200.0, 250.0));
    let mut previous = row_top(&mut t);
    for step in 1..=8 {
        finger.move_to(
            &mut t,
            LogicalPoint::new(200.0, 250.0 - 15.0 * f64::from(step)),
        );
        let top = row_top(&mut t);
        if step > 1 {
            assert!(
                top < previous,
                "step {step} of the held drag left the row at {top}, where step {} had it at \
                 {previous}",
                step - 1
            );
        }
        previous = top;
    }
    finger.release(&mut t);
    t.finish();
}

/// A frame request that panics while focus moves still lets every focus
/// widget hear its edge: the failure is reported, not unwound into the
/// listener, the losing widget's `on_focus_change` runs, and the owed wake
/// is retried.
///
/// Red-check: let a scheduled rebuild's wake unwind into its caller (the
/// losing widget never hears it lost focus).
/// ```diff
/// /crates/flui-view/src/owner/external_build_inbox.rs
/// -        wake.contain(|| self.request_frame_if_needed(has_fresh_work, request_frame));
/// +        self.request_frame_if_needed(has_fresh_work, request_frame);
/// ```
#[test]
pub(crate) fn a_failing_frame_request_still_delivers_every_focus_edge() {
    use std::cell::RefCell;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use crate::common::{lay_out, loose};
    use flui_widgets::Column;

    // An element keeps the frame-request hook of its mount, so the hook is
    // installed before the widgets mount and armed once they have.
    let armed = Arc::new(AtomicBool::new(false));
    let woken = Arc::new(AtomicUsize::new(0));
    let woke = Arc::clone(&woken);
    let mut laid = lay_out(SizedBox::new(1.0, 1.0), loose(100.0));
    let arm = Arc::clone(&armed);
    laid.with_build_owner_mut(|owner| {
        owner.set_on_build_scheduled(move || {
            assert!(!arm.load(Ordering::SeqCst), "the frame request failed");
            woke.fetch_add(1, Ordering::SeqCst);
        });
    });
    let first = FocusNode::with_debug_label("first");
    let second = FocusNode::with_debug_label("second");
    let edges = Rc::new(RefCell::new(Vec::new()));
    let field = |node: &Rc<FocusNode>, name: &'static str| {
        let edges = Rc::clone(&edges);
        Focus::new(SizedBox::new(10.0, 10.0))
            .focus_node(Rc::clone(node))
            .on_focus_change(move |_ctx, focused| edges.borrow_mut().push((name, focused)))
    };
    laid.pump_widget(Column::new((
        field(&first, "first"),
        field(&second, "second"),
    )));
    laid.tick();
    let _ = first.request_focus();
    laid.tick();
    edges.borrow_mut().clear();

    armed.store(true, Ordering::SeqCst);
    let woken_before = woken.load(Ordering::SeqCst);
    let ((), log) = flui_testing::log_capture::capture(|| {
        let _ = second.request_focus();
    });
    armed.store(false, Ordering::SeqCst);
    assert!(
        log.contains("a frame request failed"),
        "the frame request's failure is reported: {log}"
    );
    let mut heard = edges.borrow().clone();
    heard.sort_unstable();
    assert_eq!(
        heard,
        [("first", false), ("second", true)],
        "both widgets heard their edge"
    );
    laid.tick();
    assert!(second.has_primary_focus());
    assert!(
        woken.load(Ordering::SeqCst) > woken_before,
        "the owed wake was retried once the hook healed"
    );
}

/// A field in a scope of its own, under a view that is equal on every build of
/// its parent: a rebuild of the page's scope stops at it, and the inner scope
/// learns of the page's change only from its own node.
#[derive(Clone, Debug, PartialEq, StatelessView)]
struct SettledField;

impl StatelessView for SettledField {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        use flui_widgets::Semantics;

        FocusScope::new(Focus::new(
            Semantics::new()
                .label("field under the page")
                .child(SizedBox::new(10.0, 10.0)),
        ))
    }
}

/// A `Focus` under a scope that stops taking focus withdraws its focus action
/// from assistive technology, and offers it again once the scope takes focus:
/// the scope's flag changes what the field can do while the field's own flag
/// stays set. The inner scope hears the page through its node alone, so the
/// field is refreshed only when the page's change reaches its descendants.
///
/// Red-check: leave the scope's descendants out of the delivery of its
/// eligibility change; the field keeps offering focus under a barred scope.
/// ```diff
/// /crates/flui-interaction/src/focus/focus_scope.rs
/// -        if descendants
/// +        if false
/// +            && descendants
/// ```
#[test]
pub(crate) fn a_scope_that_stops_taking_focus_withdraws_the_focus_action_below_it() {
    use flui_protocol::wire::ActionName;

    let page = FocusScopeNode::new();
    let mut t = Tester::mount(FocusScope::with_external_node(
        Rc::clone(&page),
        SettledField,
    ));
    let field = find::text("field under the page");
    for can in [true, false, true] {
        page.as_focus_node().set_can_request_focus(can);
        t.pump();
        let actions = t.read(&field).actions;
        assert_eq!(
            actions.contains(&ActionName::Focus),
            can,
            "the field offers focus exactly while its page's scope takes it: {actions:?}"
        );
    }
    t.finish();
}

/// Refusing a duplicate `FocusNode` / `FocusScopeNode` attach or replacement must leave the
/// existing live widget's flags and key/context/position registrations untouched.
#[test]
pub(crate) fn refused_focus_node_replacement_preserves_live_owners_flags_and_handlers() {
    use std::cell::Cell;

    use flui_interaction::focus::{FocusPosition, KeyEventResult, TraversalEdgeBehavior};
    use flui_platform::EventTime;
    use flui_platform::input::keyboard::{Code, Key, KeyEvent, KeyPress, KeyState, NamedKey};
    use flui_view::ViewExt;
    use flui_widgets::Column;

    let node_a = FocusNode::new();
    let node_b = FocusNode::new();
    let handled_a = Rc::new(Cell::new(0_usize));
    let handled_a_cb = Rc::clone(&handled_a);

    let make_root = |second_node: Rc<FocusNode>, second_can_request: bool| {
        let handled_a_inner = Rc::clone(&handled_a_cb);
        Column::new(vec![
            Focus::new(SizedBox::new(20.0, 20.0))
                .focus_node(Rc::clone(&node_a))
                .can_request_focus(true)
                .on_key_event(move |_ctx, _ev| {
                    handled_a_inner.set(handled_a_inner.get() + 1);
                    KeyEventResult::Handled
                })
                .boxed(),
            Focus::new(SizedBox::new(20.0, 20.0))
                .focus_node(second_node)
                .can_request_focus(second_can_request)
                .on_key_event(|_ctx, _ev| KeyEventResult::Ignored)
                .boxed(),
        ])
    };

    let mut harness = crate::common::harness::mount(make_root(Rc::clone(&node_b), true));
    harness.tick();

    // 1. Refused Focus replacement must not mutate `node_a`'s flags or key handler.
    harness.swap_root(make_root(Rc::clone(&node_a), false));
    harness.tick();

    assert!(
        node_a.can_request_focus(),
        "refused Focus replacement must not mutate the live owner's can_request_focus"
    );
    let _ = node_a.request_focus();
    harness.tick();
    assert!(
        node_a.has_primary_focus(),
        "live owner's node must still take focus after refused replacement"
    );
    let key = KeyEvent::new(
        KeyState::Down(KeyPress::First),
        Key::Named(NamedKey::Enter),
        Code::Enter,
        EventTime::from_nanos(1),
    );
    assert!(
        harness
            .focus_manager()
            .dispatch_key_event(&key)
            .is_handled(),
        "refused Focus replacement must not wipe the live owner's key handler"
    );
    assert_eq!(handled_a.get(), 1);

    // 2. Refused initial mount of a second Focus onto `node_a` must not mutate `node_a`'s flags
    //    or key handler either.
    {
        let handled_a_inner = Rc::clone(&handled_a_cb);
        harness.swap_root(Column::new(vec![
            Focus::new(SizedBox::new(20.0, 20.0))
                .focus_node(Rc::clone(&node_a))
                .can_request_focus(true)
                .on_key_event(move |_ctx, _ev| {
                    handled_a_inner.set(handled_a_inner.get() + 1);
                    KeyEventResult::Handled
                })
                .boxed(),
            Focus::new(SizedBox::new(20.0, 20.0))
                .focus_node(Rc::clone(&node_b))
                .boxed(),
            Focus::new(SizedBox::new(20.0, 20.0))
                .focus_node(Rc::clone(&node_a))
                .can_request_focus(false)
                .on_key_event(|_ctx, _ev| KeyEventResult::Ignored)
                .boxed(),
        ]));
        harness.tick();
    }
    assert!(
        node_a.can_request_focus(),
        "refused Focus initial attach must not mutate the live owner's can_request_focus"
    );
    assert!(
        node_a.has_primary_focus(),
        "refused Focus initial attach must not unfocus the live owner"
    );
    assert!(
        harness
            .focus_manager()
            .dispatch_key_event(&key)
            .is_handled(),
        "refused Focus initial attach must not wipe the live owner's key handler"
    );
    assert_eq!(handled_a.get(), 2);

    // 3. Same invariant for `FocusScope`: both refused replacement and refused initial attach
    //    must leave `scope_a`'s edge behavior untouched.
    let scope_a = FocusScopeNode::new();
    let scope_b = FocusScopeNode::new();
    let make_scopes = |second_scope: Rc<FocusScopeNode>, edge: TraversalEdgeBehavior| {
        Column::new(vec![
            FocusScope::with_external_node(Rc::clone(&scope_a), SizedBox::new(20.0, 20.0))
                .edge_behavior(TraversalEdgeBehavior::ClosedLoop)
                .boxed(),
            FocusScope::with_external_node(second_scope, SizedBox::new(20.0, 20.0))
                .edge_behavior(edge)
                .boxed(),
        ])
    };
    let mut scope_harness = crate::common::harness::mount(make_scopes(
        Rc::clone(&scope_b),
        TraversalEdgeBehavior::LeaveView,
    ));
    scope_harness.tick();
    assert_eq!(
        scope_a.traversal_edge_behavior(),
        TraversalEdgeBehavior::ClosedLoop
    );
    scope_harness.swap_root(make_scopes(
        Rc::clone(&scope_a),
        TraversalEdgeBehavior::ParentScope,
    ));
    scope_harness.tick();
    assert_eq!(
        scope_a.traversal_edge_behavior(),
        TraversalEdgeBehavior::ClosedLoop,
        "refused FocusScope replacement must not mutate the live scope's edge behavior"
    );
    scope_harness.swap_root(Column::new(vec![
        FocusScope::with_external_node(Rc::clone(&scope_a), SizedBox::new(20.0, 20.0))
            .edge_behavior(TraversalEdgeBehavior::ClosedLoop)
            .boxed(),
        FocusScope::with_external_node(Rc::clone(&scope_b), SizedBox::new(20.0, 20.0))
            .edge_behavior(TraversalEdgeBehavior::LeaveView)
            .boxed(),
        FocusScope::with_external_node(Rc::clone(&scope_a), SizedBox::new(20.0, 20.0))
            .edge_behavior(TraversalEdgeBehavior::Stop)
            .boxed(),
    ]));
    scope_harness.tick();
    assert_eq!(
        scope_a.traversal_edge_behavior(),
        TraversalEdgeBehavior::ClosedLoop,
        "refused FocusScope initial attach must not mutate the live scope's edge behavior"
    );

    // 4. Replacing a Focus node with one that flips `descendants_are_focusable` must notify
    //    grandchild eligibility listeners so descendants update their effective focusability.
    let outer_1 = FocusNode::new();
    let outer_2 = FocusNode::new();
    let mid = FocusNode::new();
    let leaf = FocusNode::new();
    let leaf_notified = Rc::new(Cell::new(0_usize));
    let leaf_notified_cb = Rc::clone(&leaf_notified);
    let _leaf_sub = leaf.subscribe(move || {
        leaf_notified_cb.set(leaf_notified_cb.get() + 1);
    });
    let mut elig_harness = crate::common::harness::mount(
        Focus::new(
            Focus::new(Focus::new(SizedBox::new(20.0, 20.0)).focus_node(Rc::clone(&leaf)))
                .focus_node(Rc::clone(&mid)),
        )
        .focus_node(Rc::clone(&outer_1))
        .descendants_are_focusable(true),
    );
    elig_harness.tick();
    let before_notifications = leaf_notified.get();
    elig_harness.swap_root(
        Focus::new(
            Focus::new(Focus::new(SizedBox::new(20.0, 20.0)).focus_node(Rc::clone(&leaf)))
                .focus_node(Rc::clone(&mid)),
        )
        .focus_node(Rc::clone(&outer_2))
        .descendants_are_focusable(false),
    );
    elig_harness.tick();
    assert!(
        !leaf.can_request_focus(),
        "grandchild must inherit descendants_are_focusable=false after ancestor replacement"
    );
    assert!(
        leaf_notified.get() > before_notifications,
        "replacing an ancestor FocusNode with flipped descendants_are_focusable must notify grandchild listeners"
    );

    // 5. A panicking `Drop` on a caller-installed `FocusPosition` replaced during `Focus` mount
    //    or replacement must not leak the node attached or leave focus transitions unsettled.
    struct PanickingPosition(Rc<Cell<bool>>);
    impl FocusPosition for PanickingPosition {
        fn rect(&self) -> Option<flui_foundation::geometry::Rect> {
            None
        }

        fn reading_place(&self) -> Option<flui_foundation::ReadingPlace> {
            None
        }
    }
    impl Drop for PanickingPosition {
        fn drop(&mut self) {
            assert!(!self.0.replace(false), "caller FocusPosition drop boom");
        }
    }
    let pos_node = FocusNode::new();
    let armed_drop = Rc::new(Cell::new(true));
    pos_node.set_position(Rc::new(PanickingPosition(Rc::clone(&armed_drop))));
    let mut pos_harness = crate::common::harness::mount(Focus::with_external_node(
        Rc::clone(&pos_node),
        SizedBox::new(20.0, 20.0),
    ));
    pos_harness.tick();
    assert!(!armed_drop.get(), "setup: prior FocusPosition dropped");
    assert!(
        !pos_node.is_attached(),
        "Focus must detach the node when replacing a caller FocusPosition panics during init_state"
    );

    // Also verify `Registered::write_registered`: when replacing a caller's key handler panics
    // in the old handler's `Drop`, the newly installed widget handler must not leak unowned on
    // the external node.
    struct PanickingKeyGuard(Rc<Cell<bool>>);
    impl Drop for PanickingKeyGuard {
        fn drop(&mut self) {
            assert!(!self.0.replace(false), "caller key handler drop boom");
        }
    }
    let key_node = FocusNode::new();
    let armed_key_drop = Rc::new(Cell::new(true));
    let guard = PanickingKeyGuard(Rc::clone(&armed_key_drop));
    key_node.set_on_key_event(Rc::new(move |_| {
        let _keep = &guard;
        KeyEventResult::Ignored
    }));
    let mut key_drop_harness = crate::common::harness::mount(
        Focus::new(SizedBox::new(20.0, 20.0))
            .focus_node(Rc::clone(&key_node))
            .on_key_event(|_ctx, _ev| KeyEventResult::Handled),
    );
    key_drop_harness.tick();
    assert!(!armed_key_drop.get(), "setup: prior key handler dropped");
    assert!(
        !key_node.is_attached(),
        "Focus must detach key_node when replacing a caller key handler panics during init_state"
    );
    // Re-mounting `key_node` as an external source must not inherit the dead widget's Handled
    // key handler.
    let mut verify_key_harness = crate::common::harness::mount(Focus::with_external_node(
        Rc::clone(&key_node),
        SizedBox::new(20.0, 20.0),
    ));
    verify_key_harness.tick();
    let _ = key_node.request_focus();
    verify_key_harness.tick();
    assert!(
        !verify_key_harness
            .focus_manager()
            .dispatch_key_event(&key)
            .is_handled(),
        "panicking key-handler replacement must not leave an unowned widget key handler on the node"
    );

    let live_a = FocusNode::new();
    let live_b = FocusNode::new();
    let mut replace_pos_harness = crate::common::harness::mount(Focus::with_external_node(
        Rc::clone(&live_a),
        SizedBox::new(20.0, 20.0),
    ));
    replace_pos_harness.tick();
    let _ = live_a.request_focus();
    replace_pos_harness.tick();
    let saw_blur = Rc::new(Cell::new(false));
    let saw_blur_cb = Rc::clone(&saw_blur);
    let _mgr_sub = replace_pos_harness
        .focus_manager()
        .listen(move |prev, next| {
            if prev.as_ref().is_some_and(|n| Rc::ptr_eq(n, &live_a)) && next.is_none() {
                saw_blur_cb.set(true);
            }
        });
    let armed_replace_drop = Rc::new(Cell::new(true));
    live_b.set_position(Rc::new(PanickingPosition(Rc::clone(&armed_replace_drop))));
    replace_pos_harness.swap_root(Focus::with_external_node(
        Rc::clone(&live_b),
        SizedBox::new(20.0, 20.0),
    ));
    replace_pos_harness.tick();
    assert!(
        !armed_replace_drop.get(),
        "setup: replacement FocusPosition dropped and panicked"
    );
    assert!(
        saw_blur.get(),
        "FocusManager focus-loss settlement must run before replacement registration Drop panics"
    );
    replace_pos_harness.swap_root(SizedBox::new(10.0, 10.0));
    replace_pos_harness.tick();
    assert!(
        !live_b.is_attached(),
        "Focus must retain replacement attachment when replacement FocusPosition Drop panics"
    );
}

/// A focus listener panic during `Focus` or `FocusScope` attach or node replacement must not
/// discard the committed `FocusAttachment` or leave a `RefCell` borrow active; subsequent unmount
/// must cleanly detach the node.
#[test]
pub(crate) fn focus_listener_panic_during_attach_or_replace_preserves_attachment() {
    use std::cell::Cell;

    // 1. Panic during initial Focus attach (pre-mount `request_focus()` fulfilled on attach).
    let node = FocusNode::new();
    let armed = Rc::new(Cell::new(true));
    let armed_cb = Rc::clone(&armed);
    let _sub = node.subscribe(move || {
        assert!(!armed_cb.replace(false), "attach focus listener boom");
    });
    let _ = node.request_focus();

    let mut harness = crate::common::harness::mount(SizedBox::new(10.0, 10.0));
    harness.tick();
    let _ = flui_foundation::panic::catch(|| {
        harness.swap_root(Focus::with_external_node(
            Rc::clone(&node),
            SizedBox::new(20.0, 20.0),
        ));
        harness.tick();
    });
    assert!(!armed.get(), "setup: attach listener ran and panicked");

    // Whether BuildOwner already substituted the failed element with ErrorView or we unmount it
    // explicitly, Focus must have retained its FocusAttachment so dispose detaches `node`.
    harness.swap_root(SizedBox::new(10.0, 10.0));
    harness.tick();
    assert!(
        !node.is_attached(),
        "Focus must retain FocusAttachment on attach listener panic so dispose detaches the node"
    );

    // 2. Panic during Focus node replacement (`FocusHost::update`).
    let node_1 = FocusNode::new();
    let node_2 = FocusNode::new();
    let mut replace_harness = crate::common::harness::mount(Focus::with_external_node(
        Rc::clone(&node_1),
        SizedBox::new(20.0, 20.0),
    ));
    replace_harness.tick();
    let _ = node_1.request_focus();
    replace_harness.tick();
    assert!(node_1.has_primary_focus());

    let replace_armed = Rc::new(Cell::new(true));
    let replace_armed_cb = Rc::clone(&replace_armed);
    let _sub1 = node_1.subscribe(move || {
        assert!(
            !replace_armed_cb.replace(false),
            "replace focus listener boom"
        );
    });
    let _ = flui_foundation::panic::catch(|| {
        replace_harness.swap_root(Focus::with_external_node(
            Rc::clone(&node_2),
            SizedBox::new(20.0, 20.0),
        ));
        replace_harness.tick();
    });
    assert!(
        !replace_armed.get(),
        "setup: replace listener ran and panicked"
    );

    // Unmounting must cleanly detach `node_2` (no leaked live subtree, no missing attachment).
    replace_harness.swap_root(SizedBox::new(10.0, 10.0));
    replace_harness.tick();
    assert!(
        !node_2.is_attached(),
        "Focus must retain replacement FocusAttachment on listener panic so dispose detaches node_2"
    );

    // 3. Panic during FocusScope initial attach.
    let scope = FocusScopeNode::new();
    let scope_armed = Rc::new(Cell::new(true));
    let scope_armed_cb = Rc::clone(&scope_armed);
    let _scope_sub = scope.as_focus_node().subscribe(move || {
        assert!(
            !scope_armed_cb.replace(false),
            "scope attach focus listener boom"
        );
    });
    let _ = scope.as_focus_node().request_focus();
    let mut scope_harness = crate::common::harness::mount(FocusScope::with_external_node(
        Rc::clone(&scope),
        SizedBox::new(20.0, 20.0),
    ));
    scope_harness.tick();
    assert!(
        !scope_armed.get(),
        "setup: scope attach listener ran and panicked"
    );
    assert!(
        !scope.as_focus_node().is_attached(),
        "FocusScope must detach its scope node when an attach focus listener panics"
    );

    // 4. Panic during FocusScope replacement (`FocusScopeState::did_update_view`).
    let scope_1 = FocusScopeNode::new();
    let scope_2 = FocusScopeNode::new();
    let mut scope_replace_harness = crate::common::harness::mount(FocusScope::with_external_node(
        Rc::clone(&scope_1),
        SizedBox::new(20.0, 20.0),
    ));
    scope_replace_harness.tick();
    let _ = scope_1.as_focus_node().request_focus();
    scope_replace_harness.tick();
    assert!(scope_1.as_focus_node().has_primary_focus());

    let scope_replace_armed = Rc::new(Cell::new(true));
    let scope_replace_armed_cb = Rc::clone(&scope_replace_armed);
    let _scope_sub_1 = scope_1.as_focus_node().subscribe(move || {
        assert!(
            !scope_replace_armed_cb.replace(false),
            "scope replace focus listener boom"
        );
    });
    scope_replace_harness.swap_root(FocusScope::with_external_node(
        Rc::clone(&scope_2),
        SizedBox::new(20.0, 20.0),
    ));
    scope_replace_harness.tick();
    assert!(
        !scope_replace_armed.get(),
        "setup: scope replace listener ran and panicked"
    );
    scope_replace_harness.swap_root(SizedBox::new(10.0, 10.0));
    scope_replace_harness.tick();
    assert!(
        !scope_2.as_focus_node().is_attached(),
        "FocusScope must retain replacement FocusAttachment on listener panic so dispose detaches scope_2"
    );
}
