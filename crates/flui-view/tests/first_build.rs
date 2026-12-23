//! How a subtree that was never built is built: depth first, each child whole
//! before its next sibling mounts, and nothing of it waiting in the dirty queue.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::{ElementId, ViewKey};
use flui_objects::RenderSizedBox;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_rendering::protocol::BoxProtocol;
use flui_view::__runtime::{BuildOwner, ElementTree, LifecycleHook};
use flui_view::{
    BoxedView, BuildContext, GlobalKey, IntoView, LifecycleContext, RebuildReason, RenderView,
    StatefulView, StatelessView, View, ViewExt, ViewState,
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

/// A component whose state cannot be initialized while `fails` is set.
#[derive(Clone)]
struct FailsToStart {
    fails: Rc<Cell<bool>>,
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

    fn build(&self, _view: &FailsToStart, _ctx: &dyn BuildContext) -> impl IntoView {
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

    /// Asserts that the render tree under the root holds one render object an
    /// element child, in slot order.
    #[track_caller]
    fn assert_render_children_follow_slots(&self) {
        let render_of = |id: ElementId| {
            let element = self.tree.get(id).expect("the element is live").element();
            element.child_render_id()
        };
        let expected: Vec<_> = self
            .children(self.root)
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
        let root = render_of(self.root).expect("the root owns its render object");
        self.pipeline.with(|pipeline| {
            assert_eq!(pipeline.render_tree().children(root), &expected[..]);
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
    trees.assert_render_children_follow_slots();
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

    fails.set(false);
    trees.build();

    assert_eq!(*log.borrow(), ["before", "around", "after", "inner after"]);
    assert_eq!(trees.children(trees.root).len(), 3);
    trees.assert_render_children_follow_slots();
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
    trees.assert_render_children_follow_slots();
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
    assert_eq!(
        trees
            .tree
            .get(last)
            .map(flui_view::__runtime::ElementNode::slot),
        Some(2)
    );
    trees.assert_render_children_follow_slots();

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
