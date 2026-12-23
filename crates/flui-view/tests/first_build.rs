//! How a subtree that was never built is built: depth first, each child whole
//! before its next sibling mounts, and nothing of it waiting in the dirty queue.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_foundation::{ElementId, RebuildReasons, ViewKey};
use flui_objects::RenderSizedBox;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_rendering::protocol::BoxProtocol;
use flui_view::__runtime::{BuildOwner, ElementTree, LifecycleHook};
use flui_view::{
    BoxedView, BuildContext, ErrorViewBuilder, GlobalKey, IntoView, LifecycleContext,
    RebuildHandle, RebuildReason, RenderView, StatefulView, StatelessView, View, ViewExt,
    ViewState,
};

/// The names of the views built so far, in order.
type BuildLog = Rc<RefCell<Vec<&'static str>>>;

/// A render element over `children`.
#[derive(Clone, Default)]
struct Row {
    children: Vec<BoxedView>,
}

impl RenderView for Row {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderSizedBox::shrink()
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }

    fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        for child in &self.children {
            visitor(child);
        }
    }
}

impl View for Row {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// A component that logs its build by `name`.
#[derive(Clone)]
struct Named {
    name: &'static str,
    log: BuildLog,
    child: BoxedView,
}

impl StatelessView for Named {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.log.borrow_mut().push(self.name);
        self.child.clone()
    }
}

impl View for Named {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

/// A component whose state cannot be initialized while `fails` is set, logging
/// the build of one that was.
#[derive(Clone)]
struct FailsToStart {
    fails: Rc<Cell<bool>>,
    log: BuildLog,
}

/// The state of a [`FailsToStart`].
struct Starting {
    fails: Rc<Cell<bool>>,
}

impl StatefulView for FailsToStart {
    type State = Starting;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Starting {
        Starting {
            fails: Rc::clone(&self.fails),
        }
    }
}

impl ViewState<FailsToStart> for Starting {
    fn init_state(&mut self, _ctx: &dyn LifecycleContext) {
        assert!(!self.fails.get(), "the state cannot start");
    }

    fn build(&self, view: &FailsToStart, _ctx: &dyn BuildContext) -> impl IntoView {
        view.log.borrow_mut().push("started");
        Row::default().boxed()
    }
}

impl View for FailsToStart {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

/// The state of a [`Keyed`].
struct KeyedState;

/// A component with a `GlobalKey`, logging its builds.
#[derive(Clone)]
struct Keyed {
    key: GlobalKey<KeyedState>,
    log: BuildLog,
}

impl StatefulView for Keyed {
    type State = KeyedState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> KeyedState {
        KeyedState
    }
}

impl ViewState<Keyed> for KeyedState {
    fn build(&self, view: &Keyed, _ctx: &dyn BuildContext) -> impl IntoView {
        view.log.borrow_mut().push("keyed");
        Row::default().boxed()
    }
}

impl View for Keyed {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }

    fn key(&self) -> Option<&dyn ViewKey> {
        Some(&self.key)
    }
}

/// A value and the elements that show it.
#[derive(Default)]
struct Channel {
    value: Cell<u32>,
    listeners: RefCell<Vec<RebuildHandle>>,
}

impl Channel {
    fn raise(&self) {
        self.value.set(self.value.get() + 1);
        for listener in &*self.listeners.borrow() {
            listener.schedule(RebuildReason::StateChange);
        }
    }
}

/// A component that shows the value of `channel` in `shown`, once a build, over
/// `child`.
#[derive(Clone)]
struct Listens {
    channel: Rc<Channel>,
    shown: Rc<RefCell<Vec<u32>>>,
    child: BoxedView,
}

/// The state of a [`Listens`].
struct Listening;

impl StatefulView for Listens {
    type State = Listening;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Listening {
        self.channel
            .listeners
            .borrow_mut()
            .push(ctx.rebuild_handle());
        Listening
    }
}

impl ViewState<Listens> for Listening {
    fn build(&self, view: &Listens, _ctx: &dyn BuildContext) -> impl IntoView {
        view.shown.borrow_mut().push(view.channel.value.get());
        view.child.clone()
    }
}

impl View for Listens {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

/// A component that raises the value of `channel` as its state starts.
#[derive(Clone)]
struct Raises {
    channel: Rc<Channel>,
}

/// The state of a [`Raises`].
struct Raising {
    channel: Rc<Channel>,
}

impl StatefulView for Raises {
    type State = Raising;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Raising {
        Raising {
            channel: Rc::clone(&self.channel),
        }
    }
}

impl ViewState<Raises> for Raising {
    fn init_state(&mut self, _ctx: &dyn LifecycleContext) {
        self.channel.raise();
    }

    fn build(&self, _view: &Raises, _ctx: &dyn BuildContext) -> impl IntoView {
        Row::default().boxed()
    }
}

impl View for Raises {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

/// Panics when dropped, once, while `armed`.
struct PanicsWhenDropped {
    armed: Rc<Cell<bool>>,
}

impl Drop for PanicsWhenDropped {
    fn drop(&mut self) {
        assert!(!self.armed.replace(false), "the view cannot be dropped");
    }
}

/// A view that makes no element while `fails` is set.
#[derive(Clone)]
struct FailsToMount {
    fails: Rc<Cell<bool>>,
    _guard: Rc<PanicsWhenDropped>,
}

impl View for FailsToMount {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        assert!(!self.fails.get(), "the element cannot be made");
        flui_view::element::ElementKind::render_variable(Rc::new(Row::default()))
    }
}

/// A `GlobalKey` that cannot be copied while `fails` is set, so its element is
/// mounted and never registered.
struct FailsToCopy {
    fails: Rc<Cell<bool>>,
}

impl ViewKey for FailsToCopy {
    fn key_eq(&self, other: &dyn ViewKey) -> bool {
        (other as &dyn Any)
            .downcast_ref::<Self>()
            .is_some_and(|other| Rc::ptr_eq(&self.fails, &other.fails))
    }

    fn key_hash(&self) -> u64 {
        1
    }

    fn clone_key(&self) -> Box<dyn ViewKey> {
        assert!(!self.fails.get(), "the key cannot be copied");
        Box::new(Self {
            fails: Rc::clone(&self.fails),
        })
    }

    fn debug_fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FailsToCopy")
    }

    fn is_global_key(&self) -> bool {
        true
    }
}

/// A render element without children under a key.
#[derive(Clone)]
struct KeyedRow {
    key: Rc<FailsToCopy>,
}

impl View for KeyedRow {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(Rc::new(Row::default()))
    }

    fn key(&self) -> Option<&dyn ViewKey> {
        Some(&*self.key)
    }
}

/// A component that makes its child in its build, which nothing else holds.
#[derive(Clone)]
struct MakesChild {
    make: Rc<dyn Fn() -> BoxedView>,
}

impl StatelessView for MakesChild {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        (self.make)()
    }
}

impl View for MakesChild {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

/// One presentation's trees, with a [`Row`] at the root.
struct Trees {
    pipeline: PipelineCell,
    tree: ElementTree,
    owner: BuildOwner,
    root: ElementId,
}

impl Trees {
    /// An empty root, built.
    fn new() -> Self {
        let pipeline = PipelineCell::new(PipelineOwner::new(
            flui_rendering::TextContextHandle::standalone(),
        ));
        let mut tree = ElementTree::new();
        let mut owner = BuildOwner::new();
        let root = tree.mount_root_with_pipeline_owner(
            &Row::default().boxed(),
            Some(pipeline.clone()),
            &mut owner.element_owner_mut(),
        );
        owner.schedule_build_for(root, 0, RebuildReason::InitialMount);
        owner.build_scope(&mut tree);
        Self {
            pipeline,
            tree,
            owner,
            root,
        }
    }

    /// Gives the root `children`, queued and not built yet.
    fn declare(&mut self, children: Vec<BoxedView>) {
        self.tree.update(
            self.root,
            &Row { children },
            &mut self.owner.element_owner_mut(),
        );
        self.owner
            .schedule_build_for(self.root, 0, RebuildReason::ParentUpdate);
    }

    fn build(&mut self) {
        self.owner.build_scope(&mut self.tree);
    }

    fn children(&self, id: ElementId) -> Vec<ElementId> {
        self.tree
            .get(id)
            .expect("the element is live")
            .child_ids()
            .to_vec()
    }

    fn slot(&self, id: ElementId) -> usize {
        self.tree.get(id).expect("the element is live").slot()
    }

    /// Asserts that the render object of `parent` holds one render object an
    /// element child, in slot order.
    #[track_caller]
    fn assert_render_children_follow_slots(&self, parent: ElementId) {
        let render_of = |id: ElementId| {
            let element = self.tree.get(id).expect("the element is live").element();
            element.child_render_id()
        };
        let expected: Vec<_> = self
            .children(parent)
            .into_iter()
            .map(|child| {
                // A component's render object is the first one below it.
                let mut id = child;
                while self
                    .tree
                    .get(id)
                    .is_some_and(|node| node.element().render_id().is_none())
                {
                    id = self.children(id)[0];
                }
                render_of(id).expect("a render element owns its render object")
            })
            .collect();
        let render_parent = render_of(parent).expect("the parent owns its render object");
        self.pipeline.with(|pipeline| {
            assert_eq!(
                pipeline.render_tree().children(render_parent),
                &expected[..]
            );
        });
    }
}

fn named(name: &'static str, log: &BuildLog, child: impl ViewExt) -> BoxedView {
    Named {
        name,
        log: Rc::clone(log),
        child: child.boxed(),
    }
    .boxed()
}

/// A child is built with everything below it before its next sibling mounts,
/// so the builds of a mount follow the tree in slot order.
#[test]
fn a_first_build_goes_depth_first_in_slot_order() {
    let log = BuildLog::default();
    let mut trees = Trees::new();
    trees.declare(vec![
        named("a", &log, named("a.0", &log, Row::default())),
        named(
            "b",
            &log,
            Row {
                children: vec![
                    named("b.0", &log, Row::default()),
                    named("b.1", &log, Row::default()),
                ],
            },
        ),
        named("c", &log, Row::default()),
    ]);
    trees.build();

    assert_eq!(*log.borrow(), ["a", "a.0", "b", "b.0", "b.1", "c"]);
    assert_eq!(trees.children(trees.root).len(), 3);
    trees.assert_render_children_follow_slots(trees.root);
    assert_eq!(trees.owner.dirty_count(), 0);
}

/// What a mount builds never enters the dirty queue, so the queue and its
/// reasons hold the same room after a thousand rows as after one.
#[test]
fn a_mount_grows_no_queue_however_many_elements_it_builds() {
    let room_after = |rows: usize| {
        let log = BuildLog::default();
        let mut trees = Trees::new();
        trees.declare(
            (0..rows)
                .map(|_| named("row", &log, Row::default()))
                .collect::<Vec<BoxedView>>(),
        );
        trees.build();
        assert_eq!(log.borrow().len(), rows);
        let report = trees.owner.last_frame_build_report();
        assert_eq!(report.elements_built, 1 + 2 * rows, "{rows} rows");
        trees.owner.dirty_queue_room_bytes()
    };
    assert_eq!(room_after(1_000), room_after(1));
}

/// A panic no error view stands in for goes on, and every element that misses
/// a child waits in the queue: the next build mounts the rest and builds no
/// finished element again.
#[test]
fn a_first_build_that_panics_is_finished_by_the_next_one() {
    let log = BuildLog::default();
    let fails = Rc::new(Cell::new(true));
    let mut trees = Trees::new();
    trees.owner.capabilities_mut().error_view_builder =
        Some(|_| panic!("the error view cannot be made"));
    trees.declare(vec![
        named("before", &log, Row::default()),
        named(
            "around",
            &log,
            Row {
                children: vec![
                    FailsToStart {
                        fails: Rc::clone(&fails),
                        log: Rc::clone(&log),
                    }
                    .boxed(),
                    named("inner after", &log, Row::default()),
                ],
            },
        ),
        named("after", &log, Row::default()),
    ]);

    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| trees.build()))
        .expect_err("the panic of the error view factory goes on");
    assert_eq!(
        flui_foundation::panic::payload_text(payload.as_ref()),
        Some("the error view cannot be made")
    );
    assert_eq!(*log.borrow(), ["before", "around"]);
    assert_eq!(
        trees.owner.dirty_count(),
        3,
        "the root, the row around the failure and the element that failed"
    );
    assert!(
        trees
            .owner
            .pending_rebuild_reasons(trees.root)
            .is_some_and(|reasons| reasons.contains(RebuildReason::ParentUpdate)),
        "the root keeps the cause it was built for"
    );
    let row = trees.children(trees.children(trees.root)[1])[0];
    assert_eq!(
        trees.owner.pending_rebuild_reasons(row),
        Some(RebuildReasons::from_reason(RebuildReason::InitialMount)),
        "the row waits for its own first build"
    );

    fails.set(false);
    trees.build();

    assert_eq!(
        *log.borrow(),
        ["before", "around", "after", "started", "inner after"]
    );
    let [_, around, _] = trees.children(trees.root)[..] else {
        panic!("the root misses a child: {:?}", trees.children(trees.root));
    };
    trees.assert_render_children_follow_slots(trees.root);
    let row = trees.children(around)[0];
    assert_eq!(trees.children(row).len(), 2);
    trees.assert_render_children_follow_slots(row);
    assert_eq!(trees.owner.dirty_count(), 0);
    assert!(trees.owner.take_recovered_panics().is_empty());
}

/// A child whose lifecycle hook panics leaves its place to the error view, and
/// the siblings after it are built in the same pass.
#[test]
fn a_child_that_fails_in_a_first_build_leaves_its_place_to_the_error_view() {
    let log = BuildLog::default();
    let mut trees = Trees::new();
    trees.declare(vec![
        named("before", &log, Row::default()),
        FailsToStart {
            fails: Rc::new(Cell::new(true)),
            log: Rc::clone(&log),
        }
        .boxed(),
        named("after", &log, Row::default()),
    ]);
    trees.build();

    assert_eq!(*log.borrow(), ["before", "after"]);
    let records = trees.owner.take_recovered_panics();
    let [record] = &records[..] else {
        panic!("one panic, one record: {records:?}");
    };
    assert_eq!(record.hook, LifecycleHook::InitState);
    assert_eq!(trees.children(trees.root).len(), 3);
    trees.assert_render_children_follow_slots(trees.root);
    assert_eq!(trees.owner.dirty_count(), 0);
}

/// A `GlobalKey` two parents declare in one first build stands under the later
/// one, whose claim is reported, and the parent that lost it keeps the slots of
/// the children it mounts afterwards.
#[test]
fn a_key_declared_twice_in_one_first_build_stands_under_the_later_parent() {
    let log = BuildLog::default();
    let key = GlobalKey::<KeyedState>::new();
    let keyed = || {
        Keyed {
            key: key.clone(),
            log: Rc::clone(&log),
        }
        .boxed()
    };
    let mut trees = Trees::new();
    trees.declare(vec![
        keyed(),
        named(
            "claims it too",
            &log,
            Row {
                children: vec![keyed()],
            },
        ),
        named("last", &log, Row::default()),
    ]);
    trees.build();

    // The second declaration updates the element, which the queue then builds.
    assert_eq!(*log.borrow(), ["keyed", "claims it too", "last", "keyed"]);
    let [claimant, last] = trees.children(trees.root)[..] else {
        panic!(
            "the root lost the keyed child: {:?}",
            trees.children(trees.root)
        );
    };
    let row = trees.children(claimant)[0];
    assert_eq!(trees.children(row).len(), 1, "the later parent holds it");
    assert_eq!(trees.slot(last), 2);
    trees.assert_render_children_follow_slots(trees.root);

    trees.owner.finalize_tree(&mut trees.tree);
    assert_eq!(trees.owner.take_global_key_diagnostics().len(), 1);
}

/// An element a `GlobalKey` brings into a first build with a rebuild pending is
/// built once, in the same pass.
#[test]
fn a_dirty_element_moved_into_a_first_build_is_built_in_that_pass() {
    let log = BuildLog::default();
    let key = GlobalKey::<KeyedState>::new();
    let keyed = || {
        Keyed {
            key: key.clone(),
            log: Rc::clone(&log),
        }
        .boxed()
    };
    let mut trees = Trees::new();
    trees.declare(vec![keyed()]);
    trees.build();
    let moved = trees.children(trees.root)[0];
    let subtree = trees.children(moved);
    log.borrow_mut().clear();

    trees.tree.mark_needs_build(moved);
    trees.declare(vec![named(
        "around",
        &log,
        Row {
            children: vec![keyed()],
        },
    )]);
    trees.build();
    trees.owner.finalize_tree(&mut trees.tree);

    assert_eq!(*log.borrow(), ["around", "keyed"]);
    let around = trees.children(trees.root)[0];
    let row = trees.children(around)[0];
    assert_eq!(
        trees.children(row),
        [moved],
        "the element moved, state and all"
    );
    assert_eq!(trees.children(moved), subtree);
    assert_eq!(trees.owner.dirty_count(), 0);
}

/// A child that fails beside one a `GlobalKey` took away is still found by its
/// slot, which is past its position in the shortened list.
#[test]
fn a_child_that_fails_beside_a_child_that_left_leaves_its_place_to_the_error_view() {
    let log = BuildLog::default();
    let key = GlobalKey::<KeyedState>::new();
    let keyed = || {
        Keyed {
            key: key.clone(),
            log: Rc::clone(&log),
        }
        .boxed()
    };
    let mut trees = Trees::new();
    trees.declare(vec![
        keyed(),
        named(
            "claims it too",
            &log,
            Row {
                children: vec![keyed()],
            },
        ),
        FailsToStart {
            fails: Rc::new(Cell::new(true)),
            log: Rc::clone(&log),
        }
        .boxed(),
    ]);
    trees.build();

    let records = trees.owner.take_recovered_panics();
    let [record] = &records[..] else {
        panic!("one panic, one record: {records:?}");
    };
    assert_eq!(record.hook, LifecycleHook::InitState);
    let [_, error] = trees.children(trees.root)[..] else {
        panic!(
            "the root lost the keyed child and shows the error view: {:?}",
            trees.children(trees.root)
        );
    };
    assert_eq!(trees.slot(error), 2);
    trees.assert_render_children_follow_slots(trees.root);
    assert_eq!(trees.owner.dirty_count(), 0);
}

/// What a child of the parent that loses the keyed ones is, by its position in
/// one build.
#[derive(Clone, Copy)]
enum Child {
    /// Holds one of two `GlobalKey`s.
    Keyed(usize),
    Component,
    Render,
}

/// The children a `GlobalKey` leaves behind are matched by the slots they were
/// built at, whichever of the two parents is built first.
#[test]
fn a_donor_matches_its_children_alike_before_and_after_the_move() {
    use Child::{Component, Render};
    const K: Child = Child::Keyed(0);
    const L: Child = Child::Keyed(1);

    // The donor's children in its two builds, and which of the first ones
    // stands at each slot of the second.
    type Case = (&'static [Child], &'static [Child], &'static [Option<usize>]);
    let cases: [Case; 5] = [
        (
            &[K, Component, Component],
            &[Component, Component, Component],
            &[None, Some(1), Some(2)],
        ),
        (
            &[Component, K, Component],
            &[Component, Component, Component],
            &[Some(0), None, Some(2)],
        ),
        (&[Component, K], &[Render, Component], &[None, None]),
        (&[Component, K], &[Component], &[Some(0)]),
        (
            &[K, L, Component],
            &[Component, Component, Component],
            &[None, None, Some(2)],
        ),
    ];
    for (case, (before, after, expected)) in cases.into_iter().enumerate() {
        for (donor_first, grown) in [(true, false), (false, false), (true, true), (false, true)] {
            let log = BuildLog::default();
            let keys = [
                GlobalKey::<KeyedState>::new(),
                GlobalKey::<KeyedState>::new(),
            ];
            let keyed = |key: usize| {
                Keyed {
                    key: keys[key].clone(),
                    log: Rc::clone(&log),
                }
                .boxed()
            };
            let donor = |children: &[Child]| {
                Row {
                    children: children
                        .iter()
                        .map(|child| match child {
                            Child::Keyed(key) => keyed(*key),
                            Component => named("component", &log, Row::default()),
                            Render => Row::default().boxed(),
                        })
                        .collect(),
                }
                .boxed()
            };
            let mut trees = Trees::new();
            if grown {
                // The last child joins the donor in a build of its own.
                trees.declare(vec![donor(&before[..before.len() - 1])]);
                trees.build();
            }
            trees.declare(vec![donor(before)]);
            trees.build();
            let donor_id = trees.children(trees.root)[0];
            let built = trees.children(donor_id);

            // The new parent holds the children deeper than the donor stands.
            let taker = named(
                "taker",
                &log,
                Row {
                    children: before
                        .iter()
                        .filter_map(|child| match child {
                            Child::Keyed(key) => Some(keyed(*key)),
                            _ => None,
                        })
                        .collect(),
                },
            );
            trees.declare(if donor_first {
                vec![donor(after), taker]
            } else {
                vec![taker, donor(after)]
            });
            trees.build();
            trees.owner.finalize_tree(&mut trees.tree);

            assert!(trees.children(trees.root).contains(&donor_id));
            let matched: Vec<Option<usize>> = trees
                .children(donor_id)
                .iter()
                .map(|child| built.iter().position(|old| old == child))
                .collect();
            assert_eq!(
                matched, expected,
                "case {case}, donor first: {donor_first}, grown: {grown}"
            );
            trees.assert_render_children_follow_slots(donor_id);
            assert_eq!(trees.owner.take_global_key_diagnostics(), []);
        }
    }
}

/// A component a `GlobalKey` left empty mounts its next child between the
/// render objects its siblings already hold.
#[test]
fn a_component_that_lost_its_child_mounts_the_next_one_in_its_slot() {
    let log = BuildLog::default();
    let key = GlobalKey::<KeyedState>::new();
    let keyed = || {
        Keyed {
            key: key.clone(),
            log: Rc::clone(&log),
        }
        .boxed()
    };
    let mut trees = Trees::new();
    let loses = named(
        "loses it",
        &log,
        Keyed {
            key: key.clone(),
            log: Rc::clone(&log),
        },
    );
    let sibling = Row::default().boxed();
    trees.declare(vec![loses.clone(), sibling.clone()]);
    trees.build();
    let component = trees.children(trees.root)[0];

    let taker = Row {
        children: vec![keyed()],
    }
    .boxed();
    trees.declare(vec![loses, sibling.clone(), taker.clone()]);
    trees.build();
    trees.owner.finalize_tree(&mut trees.tree);
    assert_eq!(trees.children(component), []);

    trees.declare(vec![
        named("loses it", &log, named("around", &log, Row::default())),
        sibling,
        taker,
    ]);
    trees.build();

    assert_eq!(trees.children(trees.root)[0], component);
    assert_eq!(trees.children(component).len(), 1);
    trees.assert_render_children_follow_slots(trees.root);
}

/// A sibling that changes a shared value as it starts reaches every listener
/// built before it in the same pass, in one frame after another: no two of
/// them show different values.
#[test]
fn a_late_sibling_reaches_every_listener_built_before_it() {
    const LISTENERS: usize = 300;
    let channel = Rc::new(Channel::default());
    let shown: Vec<_> = (0..LISTENERS)
        .map(|_| Rc::new(RefCell::new(Vec::new())))
        .collect();
    let mut trees = Trees::new();
    // The second frame adds a sibling that raises the value again, after every
    // listener is built again.
    for (raising, expected) in [(1, &[0, 1][..]), (2, &[0, 1, 1, 2][..])] {
        let listeners = shown.iter().map(|shown| {
            Listens {
                channel: Rc::clone(&channel),
                shown: Rc::clone(shown),
                child: Row::default().boxed(),
            }
            .boxed()
        });
        let raising = (0..raising).map(|_| {
            Raises {
                channel: Rc::clone(&channel),
            }
            .boxed()
        });
        trees.declare(listeners.chain(raising).collect());
        trees.build();

        for (listener, shown) in shown.iter().enumerate() {
            assert_eq!(*shown.borrow(), expected, "listener {listener}");
        }
        assert_eq!(trees.owner.pending_external_builds(), 0);
        assert_eq!(trees.owner.dirty_count(), 0);
    }
}

/// A listener the first notification of a frame has built is reached by the
/// next one as well: what was not built yet in the frame does not come back.
#[test]
fn a_listener_notified_before_and_after_its_build_shows_the_last_value() {
    const LISTENERS: usize = 300;
    let channel = Rc::new(Channel::default());
    let shown: Vec<_> = (0..LISTENERS)
        .map(|_| Rc::new(RefCell::new(Vec::new())))
        .collect();
    let armed = Rc::new(Cell::new(false));
    let raises = || {
        let (channel, armed) = (Rc::clone(&channel), Rc::clone(&armed));
        MakesChild {
            make: Rc::new(move || {
                if armed.get() {
                    channel.raise();
                }
                Row::default().boxed()
            }),
        }
        .boxed()
    };
    let mut trees = Trees::new();
    let mut children = vec![
        raises(),
        Row {
            children: vec![raises()],
        }
        .boxed(),
    ];
    children.extend(shown.iter().map(|shown| {
        Listens {
            channel: Rc::clone(&channel),
            shown: Rc::clone(shown),
            child: Row::default().boxed(),
        }
        .boxed()
    }));
    trees.declare(children);
    trees.build();

    // The second one stands deeper than the listeners, so it is built after them.
    let above = trees.children(trees.root)[0];
    let below = trees.children(trees.children(trees.root)[1])[0];
    armed.set(true);
    for (id, depth) in [(above, 1), (below, 2)] {
        trees.tree.mark_needs_build(id);
        trees
            .owner
            .schedule_build_for(id, depth, RebuildReason::StateChange);
    }
    trees.build();

    for (listener, shown) in shown.iter().enumerate() {
        assert_eq!(*shown.borrow(), [0, 1, 2], "listener {listener}");
    }
    assert_eq!(trees.owner.pending_external_builds(), 0);
    assert_eq!(trees.owner.dirty_count(), 0);
}

/// Children that notify one ancestor while they start cost it one rebuild
/// between them, which the report shows as a build beyond the elements built.
#[test]
fn children_that_notify_one_ancestor_cost_it_one_rebuild() {
    let channel = Rc::new(Channel::default());
    let shown = Rc::new(RefCell::new(Vec::new()));
    let raises = || {
        Raises {
            channel: Rc::clone(&channel),
        }
        .boxed()
    };
    let mut trees = Trees::new();
    trees.declare(vec![
        Listens {
            channel: Rc::clone(&channel),
            shown: Rc::clone(&shown),
            child: Row {
                children: vec![raises(), raises(), raises()],
            }
            .boxed(),
        }
        .boxed(),
    ]);
    trees.build();

    assert_eq!(*shown.borrow(), [0, 3]);
    let report = trees.owner.last_frame_build_report();
    assert_eq!(report.builds_run, report.elements_built + 1);
}

/// A mount changes what a saved premise was taken from and owes the frame that
/// shows it, though none of its elements was scheduled.
#[test]
fn a_mount_owes_a_frame_and_outdates_the_premise() {
    for (rows, frames, premise_holds) in [(0, 0, true), (2, 1, false)] {
        let mut trees = Trees::new();
        trees.declare(vec![Row::default().boxed(); rows]);
        let requested = Arc::new(AtomicUsize::new(0));
        let request = Arc::clone(&requested);
        trees.owner.set_on_build_scheduled(move || {
            request.fetch_add(1, Ordering::Relaxed);
        });
        let premise = trees.owner.build_premise();
        trees.build();

        assert_eq!(
            requested.load(Ordering::Relaxed),
            frames,
            "frames requested by a mount of {rows} rows"
        );
        assert_eq!(
            trees.owner.accepts_build_premise(&premise),
            premise_holds,
            "the premise saved before a mount of {rows} rows"
        );
    }
}

/// The frame a pass owes for the children it queued is requested once every
/// element of the pass is built.
#[test]
fn the_frame_a_pass_owes_is_requested_once_the_pass_ended() {
    let requested = Arc::new(AtomicUsize::new(0));
    let mut trees = Trees::new();
    trees.declare(vec![Row::default().boxed()]);
    trees.build();
    let request = Arc::clone(&requested);
    trees.owner.set_on_build_scheduled(move || {
        request.fetch_add(1, Ordering::Relaxed);
    });

    let requested_before = Rc::new(RefCell::new(Vec::new()));
    let (seen, asked) = (Rc::clone(&requested_before), Arc::clone(&requested));
    trees.declare(vec![
        Row::default().boxed(),
        MakesChild {
            make: Rc::new(move || {
                seen.borrow_mut().push(asked.load(Ordering::Relaxed));
                Row::default().boxed()
            }),
        }
        .boxed(),
    ]);
    let declared = requested.load(Ordering::Relaxed);
    trees.build();

    assert_eq!(*requested_before.borrow(), [declared]);
    assert_eq!(requested.load(Ordering::Relaxed), declared + 1);
}

/// A view no element was made from is dropped once its parent waits for the
/// next build, and a panic of its `Drop` does not replace the one that stopped
/// the mount.
#[test]
fn a_view_that_panics_when_dropped_loses_neither_the_rebuild_nor_the_first_panic() {
    let fails = Rc::new(Cell::new(true));
    let armed = Rc::new(Cell::new(true));
    let mut trees = Trees::new();
    trees.owner.capabilities_mut().error_view_builder =
        Some(|_| panic!("the error view cannot be made"));
    let (child_fails, child_armed) = (Rc::clone(&fails), Rc::clone(&armed));
    trees.declare(vec![
        MakesChild {
            make: Rc::new(move || {
                FailsToMount {
                    fails: Rc::clone(&child_fails),
                    _guard: Rc::new(PanicsWhenDropped {
                        armed: Rc::clone(&child_armed),
                    }),
                }
                .boxed()
            }),
        }
        .boxed(),
    ]);

    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| trees.build()))
        .expect_err("the panic of the error view factory goes on");
    assert_eq!(
        flui_foundation::panic::payload_text(payload.as_ref()),
        Some("the error view cannot be made")
    );
    assert!(!armed.get(), "the view was dropped, and panicked");
    let component = trees.children(trees.root)[0];
    assert_eq!(trees.children(component), []);
    assert_eq!(trees.owner.dirty_count(), 1, "the component waits");

    fails.set(false);
    trees.build();

    assert_eq!(trees.children(component).len(), 1);
    assert_eq!(trees.owner.dirty_count(), 0);
}

/// An error view no element can be made from.
#[derive(Clone)]
struct NoElementError;

impl View for NoElementError {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        panic!("the error view has no element")
    }
}

/// An error view whose render object cannot be created.
#[derive(Clone)]
struct NoRenderObjectError;

impl RenderView for NoRenderObjectError {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        panic!("the error view has no render object")
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }
}

impl View for NoRenderObjectError {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// A child that fails while it is built, whose error view cannot be mounted
/// either, leaves its place empty and its parent waiting: the next build mounts
/// the child, whether a first build or the queue built it, and the siblings
/// after it that a first build did not reach.
#[test]
fn an_error_view_that_cannot_be_mounted_leaves_the_parent_queued() {
    // One fails before it has an element, the other once its element stands in the tree.
    let no_element: ErrorViewBuilder = |_| NoElementError.boxed();
    let no_render_object: ErrorViewBuilder = |_| NoRenderObjectError.boxed();
    let errors = [
        (no_element, "the error view has no element"),
        (no_render_object, "the error view has no render object"),
    ];
    for ((error_view, message), (built_before, after)) in errors
        .into_iter()
        .flat_map(|error| [(0, 0), (1, 0), (0, 1)].map(|place| (error, place)))
    {
        let fails = Rc::new(Cell::new(true));
        let log = BuildLog::default();
        let mut trees = Trees::new();
        trees.owner.capabilities_mut().error_view_builder = Some(error_view);
        let rows = || vec![Row::default().boxed(); built_before];
        trees.declare(rows());
        trees.build();
        let kept = trees.children(trees.root);
        let elements = trees.tree.len();

        let mut children = rows();
        children.push(
            FailsToStart {
                fails: Rc::clone(&fails),
                log: Rc::clone(&log),
            }
            .boxed(),
        );
        children.extend(vec![Row::default().boxed(); after]);
        trees.declare(children);
        let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| trees.build()))
            .expect_err("the panic of the error view goes on");
        assert_eq!(
            flui_foundation::panic::payload_text(payload.as_ref()),
            Some(message)
        );
        assert_eq!(trees.children(trees.root), kept, "the place is empty");
        assert_eq!(trees.tree.len(), elements, "neither view left an element");
        assert_eq!(trees.owner.dirty_count(), 1, "the root waits");
        assert_eq!(
            trees
                .owner
                .pending_rebuild_reasons(trees.root)
                .is_some_and(|reasons| reasons.contains(RebuildReason::ParentUpdate)),
            after > 0,
            "the root keeps the cause of a build that did not finish"
        );

        fails.set(false);
        trees.build();

        assert_eq!(*log.borrow(), ["started"]);
        let children = trees.children(trees.root);
        assert_eq!(children.len(), built_before + 1 + after);
        assert_eq!(children[..built_before], kept);
        trees.assert_render_children_follow_slots(trees.root);
        assert_eq!(trees.owner.dirty_count(), 0);
    }
}

/// A child whose mount fails after its render object was attached is in no
/// child list. The render object leaves with the panic, so the build that
/// mounts the child again attaches the only one, whether that is a first build
/// again or, with a sibling before the child, a reconcile, which builds the
/// sibling no second time.
#[test]
fn a_mount_that_fails_after_it_attached_leaves_no_render_object_behind() {
    for before in [0, 1] {
        let fails = Rc::new(Cell::new(true));
        let log = BuildLog::default();
        let mut trees = Trees::new();
        let mut children = vec![named("before", &log, Row::default()); before];
        children.push(
            KeyedRow {
                key: Rc::new(FailsToCopy {
                    fails: Rc::clone(&fails),
                }),
            }
            .boxed(),
        );
        trees.declare(vec![Row { children }.boxed()]);
        let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| trees.build()))
            .expect_err("the panic of the key goes on");
        assert_eq!(
            flui_foundation::panic::payload_text(payload.as_ref()),
            Some("the key cannot be copied")
        );
        let row = trees.children(trees.root)[0];
        assert_eq!(trees.children(row).len(), before);

        fails.set(false);
        trees.build();

        assert_eq!(*log.borrow(), vec!["before"; before]);
        assert_eq!(trees.children(row).len(), before + 1);
        trees.assert_render_children_follow_slots(row);
    }
}
