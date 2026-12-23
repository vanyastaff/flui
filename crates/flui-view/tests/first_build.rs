//! How a subtree that was never built is built: depth first, each child whole
//! before its next sibling mounts, and nothing of it waiting in the dirty queue.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use flui_foundation::geometry::{Offset, Size};
use flui_foundation::observe::{ElementRebuilt, TreeObserver};
use flui_foundation::{ElementId, RebuildReasons, RenderId, ViewKey};
use flui_objects::RenderSizedBox;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::constraints::{BoxConstraints, SliverConstraints};
use flui_rendering::delegates::{SliverGridDelegate, SliverGridLayout};
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_rendering::protocol::BoxProtocol;
use flui_view::__runtime::{BuildOwner, ElementTree, LifecycleHook};
use flui_view::element::SliverGrid;
use flui_view::{
    BoxedView, BuildContext, GlobalKey, IntoView, LifecycleContext, ParentDataView, RebuildHandle,
    RebuildReason, RenderView, SignalWriteExt, StatefulView, StatelessView, View, ViewExt,
    ViewState,
};

/// The names of the views built so far, in order.
pub(crate) type BuildLog = Rc<RefCell<Vec<&'static str>>>;

/// A render element over `children`.
#[derive(Clone, Default)]
pub(crate) struct Row {
    pub(crate) children: Vec<BoxedView>,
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
pub(crate) struct FailsToStart {
    pub(crate) fails: Rc<Cell<bool>>,
    pub(crate) log: BuildLog,
}

/// The state of a [`FailsToStart`].
pub(crate) struct Starting {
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
pub(crate) struct KeyedState;

/// A component with a `GlobalKey`, logging its builds.
#[derive(Clone)]
pub(crate) struct Keyed {
    pub(crate) key: GlobalKey<KeyedState>,
    pub(crate) log: BuildLog,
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
pub(crate) struct Channel {
    value: Cell<u32>,
    listeners: RefCell<Vec<RebuildHandle>>,
}

impl Channel {
    /// The first value again, with nobody listening.
    pub(crate) fn reset(&self) {
        self.value.set(0);
        self.listeners.borrow_mut().clear();
    }

    pub(crate) fn raise(&self) {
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
pub(crate) struct Listening;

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
pub(crate) struct PanicsWhenDropped {
    pub(crate) armed: Rc<Cell<bool>>,
}

impl Drop for PanicsWhenDropped {
    fn drop(&mut self) {
        assert!(!self.armed.replace(false), "the view cannot be dropped");
    }
}

/// A view that makes no element while `fails` is set.
#[derive(Clone)]
pub(crate) struct FailsToMount {
    pub(crate) fails: Rc<Cell<bool>>,
    pub(crate) _guard: Rc<PanicsWhenDropped>,
}

impl View for FailsToMount {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        assert!(!self.fails.get(), "the element cannot be made");
        flui_view::element::ElementKind::render_variable(Rc::new(Row::default()))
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

/// A component whose build panics without something to show.
#[derive(Clone, Default)]
struct FailsToBuild {
    shows: Option<Row>,
}

impl StatelessView for FailsToBuild {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.shows.clone().expect("the view cannot be built")
    }
}

impl View for FailsToBuild {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

/// One presentation's trees, with a [`Row`] at the root.
pub(crate) struct Trees {
    pub(crate) pipeline: PipelineCell,
    pub(crate) tree: ElementTree,
    pub(crate) owner: BuildOwner,
    pub(crate) root: ElementId,
}

impl Trees {
    /// An empty root, built.
    pub(crate) fn new() -> Self {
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
    pub(crate) fn declare(&mut self, children: Vec<BoxedView>) {
        self.tree.update(
            self.root,
            &Row { children },
            &mut self.owner.element_owner_mut(),
        );
        self.owner
            .schedule_build_for(self.root, 0, RebuildReason::ParentUpdate);
    }

    pub(crate) fn build(&mut self) {
        self.owner.build_scope(&mut self.tree);
    }

    /// Lays the page out, so that the next mark wakes the host, whose wake
    /// panics while `wake_panics` is set.
    pub(crate) fn lay_out_for_a_host_that_fails(&mut self, wake_panics: &Arc<AtomicBool>) {
        let render_root = self.tree.get(self.root).expect("the root is live");
        let render_root = render_root.element().render_id();
        self.pipeline.with_mut(|pipeline| {
            pipeline.set_root_id(render_root);
            pipeline.set_root_constraints(Some(BoxConstraints::loose(Size::new(100.0, 100.0))));
        });
        self.pipeline.run_layout().expect("the page is laid out");
        let wake_panics = Arc::clone(wake_panics);
        self.pipeline.with_mut(|pipeline| {
            pipeline.set_on_need_visual_update(move || {
                assert!(!wake_panics.load(Ordering::Relaxed), "the host cannot wake");
            });
        });
    }

    pub(crate) fn children(&self, id: ElementId) -> Vec<ElementId> {
        self.tree
            .get(id)
            .expect("the element is live")
            .child_ids()
            .to_vec()
    }

    pub(crate) fn slot(&self, id: ElementId) -> usize {
        self.tree.get(id).expect("the element is live").slot()
    }

    /// The render objects under the one of `parent`.
    pub(crate) fn render_children(&self, parent: ElementId) -> Vec<RenderId> {
        let element = self.tree.get(parent).expect("the element is live");
        let render_id = element
            .element()
            .render_id()
            .expect("the parent owns its render object");
        self.pipeline
            .with(|pipeline| pipeline.render_tree().children(render_id).to_vec())
    }

    /// Asserts that the render object of `parent` holds one render object an
    /// element child, in slot order.
    #[track_caller]
    pub(crate) fn assert_render_children_follow_slots(&self, parent: ElementId) {
        let render_of = |id: ElementId| {
            let element = self.tree.get(id).expect("the element is live").element();
            element.render_id()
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
        assert_eq!(self.render_children(parent), expected);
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

/// Places the render object below it at `x`.
#[derive(Clone)]
struct PlacedAt {
    x: f64,
    child: BoxedView,
}

impl ParentDataView for PlacedAt {
    type ParentData = BoxParentData;

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn create_parent_data(&self) -> BoxParentData {
        BoxParentData::new(Offset::new(self.x, 0.0))
    }

    fn apply_parent_data(&self, _parent_data: &mut BoxParentData) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }
}

flui_view::impl_parent_data_view!(PlacedAt);

/// Of two views that place one render object the nearer one does.
#[test]
fn a_render_object_takes_the_parent_data_of_the_nearest_view() {
    let placed_at = |x: f64, child: BoxedView| PlacedAt { x, child }.boxed();
    let mut trees = Trees::new();
    trees.declare(vec![placed_at(1.0, placed_at(2.0, Row::default().boxed()))]);
    trees.build();

    let [render_id] = trees.render_children(trees.root)[..] else {
        panic!("one render object below the root");
    };
    let offset = trees.pipeline.with(|pipeline| {
        let node = pipeline.render_tree().get(render_id)?;
        Some(node.parent_data()?.downcast_ref::<BoxParentData>()?.offset)
    });
    assert_eq!(offset, Some(Offset::new(2.0, 0.0)));
}

/// A grid delegate that counts how often the render object compares it with the one it holds.
#[derive(Debug)]
struct CountsComparisons(Rc<Cell<u32>>);

impl SliverGridDelegate for CountsComparisons {
    fn layout(&self, _constraints: SliverConstraints) -> SliverGridLayout {
        unreachable!("the grid is built, not laid out")
    }

    fn should_relayout(&self, _old_delegate: &dyn SliverGridDelegate) -> bool {
        self.0.set(self.0.get() + 1);
        false
    }
}

/// The first build of a lazy sliver creates its render object configured, and no update follows.
#[test]
fn a_lazy_sliver_is_configured_once_in_its_first_build() {
    let compared = Rc::new(Cell::new(0));
    let grid = || {
        let delegate = CountsComparisons(Rc::clone(&compared));
        SliverGrid::new(delegate, 3, Rc::new(|_| None)).boxed()
    };
    let mut trees = Trees::new();

    trees.declare(vec![grid()]);
    trees.build();
    assert_eq!(compared.get(), 0);

    trees.declare(vec![grid()]);
    trees.build();
    assert_eq!(compared.get(), 1, "an update compares the delegates");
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

/// An error view that fails too, itself or in something it builds, has nothing to stand in for it:
/// it leaves the place it took, the panic goes on, and every later build tries the child again. It
/// does so whether the child failed in its first build or as it was mounted.
#[test]
fn an_error_view_that_fails_too_leaves_its_place_to_the_child() {
    fn fails() -> BoxedView {
        FailsToStart {
            fails: Rc::new(Cell::new(true)),
            log: BuildLog::default(),
        }
        .boxed()
    }
    fn fails_to_start(fails: Rc<Cell<bool>>) -> BoxedView {
        let log = BuildLog::default();
        FailsToStart { fails, log }.boxed()
    }
    fn fails_to_mount(fails: Rc<Cell<bool>>) -> BoxedView {
        FailsToMount {
            fails,
            _guard: Rc::new(PanicsWhenDropped {
                armed: Rc::default(),
            }),
        }
        .boxed()
    }
    let builders: [flui_view::ErrorViewBuilder; 4] = [
        |_| fails(),
        |_| {
            Row {
                children: vec![fails()],
            }
            .boxed()
        },
        |_| FailsToBuild::default().boxed(),
        |_| {
            Row {
                children: vec![FailsToBuild::default().boxed()],
            }
            .boxed()
        },
    ];
    for (error_view, as_it_mounts) in builders
        .into_iter()
        .flat_map(|builder| [(builder, false), (builder, true)])
    {
        let child = if as_it_mounts {
            fails_to_mount
        } else {
            fails_to_start
        };
        let mut trees = Trees::new();
        trees.owner.capabilities_mut().error_view_builder = Some(error_view);
        let elements = trees.tree.len();
        let child_fails = Rc::new(Cell::new(true));
        trees.declare(vec![child(Rc::clone(&child_fails))]);

        for _ in 0..2 {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| trees.build()))
                .expect_err("the panic goes on");
            let records = trees.owner.take_recovered_panics();
            assert_eq!(records.len(), 1, "the element it replaced: {records:?}");
            assert_eq!(trees.children(trees.root), []);
            assert_eq!(trees.tree.len(), elements, "neither view left an element");
            assert_eq!(trees.owner.dirty_count(), 1, "the root waits");
        }

        child_fails.set(false);
        trees.build();

        assert_eq!(trees.children(trees.root).len(), 1);
        assert!(trees.owner.take_recovered_panics().is_empty());
        trees.assert_render_children_follow_slots(trees.root);
        assert_eq!(trees.owner.dirty_count(), 0);
    }
}

/// A component that cannot take a view with another value.
#[derive(Clone, Default)]
pub(crate) struct KeepsValue {
    pub(crate) value: u32,
    /// Set as it fails.
    pub(crate) failed: Arc<AtomicBool>,
}

/// The state of a [`KeepsValue`].
pub(crate) struct Keeping;

impl StatefulView for KeepsValue {
    type State = Keeping;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Keeping {
        Keeping
    }
}

impl ViewState<KeepsValue> for Keeping {
    fn did_update_view(&mut self, old: &KeepsValue, new: &KeepsValue) {
        if old.value != new.value {
            new.failed.store(true, Ordering::Relaxed);
            panic!("the state cannot take the view");
        }
    }

    fn build(&self, _view: &KeepsValue, _ctx: &dyn BuildContext) -> impl IntoView {
        Row::default()
    }
}

impl View for KeepsValue {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

/// An error view that stood and fails later, when what it shows changes, leaves its place to the
/// child in the same way: it cannot be built, a child of it refuses its new view, or the child it
/// shows instead cannot be made. The build it stopped in is over, so an event writes a signal.
#[test]
fn an_error_view_that_fails_in_a_later_drain_leaves_its_place_to_the_child() {
    thread_local! {
        /// What the error view shows, since the builder of one captures nothing.
        static SHOWN: Rc<Channel> = Rc::default();
    }

    fn switches(first: impl ViewExt, then: impl ViewExt) -> BoxedView {
        Switches {
            channel: SHOWN.with(Rc::clone),
            first: first.boxed(),
            then: then.boxed(),
        }
        .boxed()
    }

    /// Shows the first value of [`SHOWN`] and cannot show another.
    #[derive(Clone)]
    struct ShowsOneValue;

    struct Showing {
        channel: Rc<Channel>,
    }

    impl StatefulView for ShowsOneValue {
        type State = Showing;

        fn create_state(&self, ctx: &dyn LifecycleContext) -> Showing {
            let channel = SHOWN.with(Rc::clone);
            channel.listeners.borrow_mut().push(ctx.rebuild_handle());
            Showing { channel }
        }
    }

    impl ViewState<ShowsOneValue> for Showing {
        fn build(&self, _view: &ShowsOneValue, _ctx: &dyn BuildContext) -> impl IntoView {
            assert_eq!(self.channel.value.get(), 0, "another value cannot be shown");
            Row::default()
        }
    }

    impl View for ShowsOneValue {
        fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
            flui_view::element::ElementKind::stateful(self)
        }
    }

    let error_views: [flui_view::ErrorViewBuilder; 3] = [
        |_| ShowsOneValue.boxed(),
        |_| {
            let another = KeepsValue {
                value: 1,
                ..KeepsValue::default()
            };
            switches(KeepsValue::default(), another)
        },
        |_| {
            let fails = FailsToMount {
                fails: Rc::new(Cell::new(true)),
                _guard: Rc::new(PanicsWhenDropped {
                    armed: Rc::default(),
                }),
            };
            switches(Row::default(), fails)
        },
    ];
    for error_view in error_views {
        SHOWN.with(|shown| shown.reset());
        let child_fails = Rc::new(Cell::new(true));
        let log = BuildLog::default();
        let mut trees = Trees::new();
        let signal = trees.owner.signal_graph().signal(0u32);
        trees.owner.capabilities_mut().error_view_builder = Some(error_view);
        let elements = trees.tree.len();
        trees.declare(vec![
            FailsToStart {
                fails: Rc::clone(&child_fails),
                log: Rc::clone(&log),
            }
            .boxed(),
        ]);
        trees.build();
        assert_eq!(trees.children(trees.root).len(), 1, "the error view stands");
        assert_eq!(trees.owner.take_recovered_panics().len(), 1);

        SHOWN.with(|shown| shown.raise());
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| trees.build()))
            .expect_err("the panic of the error view goes on");

        assert_eq!(trees.children(trees.root), []);
        assert_eq!(trees.tree.len(), elements, "the error view left no element");
        assert_eq!(trees.owner.dirty_count(), 1, "the root waits");
        assert!(trees.owner.take_recovered_panics().is_empty());
        let events = trees.owner.writer_source();
        events
            .write(|ctx| signal.set(ctx, 1))
            .expect("no build goes on");

        child_fails.set(false);
        trees.build();

        assert_eq!(*log.borrow(), ["started"]);
        trees.assert_render_children_follow_slots(trees.root);
        assert_eq!(trees.owner.dirty_count(), 0);
    }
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

/// Shows `first` until the value of `channel` changes, and `then` after it.
#[derive(Clone)]
pub(crate) struct Switches {
    pub(crate) channel: Rc<Channel>,
    pub(crate) first: BoxedView,
    pub(crate) then: BoxedView,
}

impl StatefulView for Switches {
    type State = Listening;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Listening {
        let mut listeners = self.channel.listeners.borrow_mut();
        listeners.push(ctx.rebuild_handle());
        Listening
    }
}

impl ViewState<Switches> for Listening {
    fn build(&self, view: &Switches, _ctx: &dyn BuildContext) -> impl IntoView {
        match view.channel.value.get() {
            0 => view.first.clone(),
            _ => view.then.clone(),
        }
    }
}

impl View for Switches {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

/// A component under a `GlobalKey` that shows a [`Row`], and once `grown` is
/// set raises the value of `channel` and shows a component over one instead.
#[derive(Clone)]
struct Grows {
    key: GlobalKey<Self>,
    channel: Rc<Channel>,
    grown: Rc<Cell<bool>>,
}

impl StatelessView for Grows {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        if self.grown.get() {
            self.channel.raise();
            FailsToMount {
                fails: Rc::default(),
                _guard: Rc::new(PanicsWhenDropped {
                    armed: Rc::default(),
                }),
            }
            .boxed()
        } else {
            Row::default().boxed()
        }
    }
}

impl View for Grows {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }

    fn key(&self) -> Option<&dyn ViewKey> {
        Some(&self.key)
    }
}

/// The build an element owes is its first one until that has run, however often it is marked
/// before.
#[test]
fn an_element_awaits_its_first_build_until_it_ran() {
    let mut owner = BuildOwner::new();
    let mut tree = ElementTree::new();
    let pipeline = PipelineCell::new(PipelineOwner::new(
        flui_rendering::TextContextHandle::standalone(),
    ));
    let root = tree.mount_root_with_pipeline_owner(
        &Row::default().boxed(),
        Some(pipeline),
        &mut owner.element_owner_mut(),
    );
    let owes = |tree: &ElementTree| {
        let element = tree.get(root).expect("the root is live").element();
        (element.is_dirty(), element.awaits_first_build())
    };
    assert_eq!(owes(&tree), (true, true));
    tree.mark_needs_build(root);
    assert_eq!(owes(&tree), (true, true), "marked before it was built");

    owner.schedule_build_for(root, 0, RebuildReason::InitialMount);
    owner.build_scope(&mut tree);
    assert_eq!(owes(&tree), (false, false));
    tree.mark_needs_build(root);
    assert_eq!(owes(&tree), (true, false));
}

/// A child whose parent leaves the tree before the queue comes to it is built
/// when a `GlobalKey` brings the parent back later in the drain, though the
/// parent itself has nothing to build. That is its first build.
#[test]
fn a_child_mounted_before_its_parent_moved_is_built_where_the_parent_went() {
    let log = BuildLog::default();
    let channel = Rc::new(Channel::default());
    let grown = Rc::new(Cell::new(false));
    let moves = Grows {
        key: GlobalKey::new(),
        channel: Rc::clone(&channel),
        grown: Rc::clone(&grown),
    }
    .boxed();
    let switches = |first: BoxedView, then: BoxedView| Switches {
        channel: Rc::clone(&channel),
        first,
        then,
    };
    let mut trees = Trees::new();
    // The one that gives the parent up is built before the child, the one that takes it after.
    let mut taker = switches(Row::default().boxed(), moves.clone()).boxed();
    for _ in 0..4 {
        taker = named("around", &log, taker);
    }
    trees.declare(vec![switches(moves, Row::default().boxed()).boxed(), taker]);
    trees.build();
    let moved = trees.children(trees.children(trees.root)[0])[0];

    let causes = Rc::new(BuildCauses::default());
    trees
        .owner
        .set_tree_observer(Rc::clone(&causes) as Rc<dyn TreeObserver>);
    grown.set(true);
    trees.tree.mark_needs_build(moved);
    trees
        .owner
        .schedule_build_for(moved, 2, RebuildReason::StateChange);
    trees.build();
    trees.owner.finalize_tree(&mut trees.tree);

    let node = trees.tree.get(moved).expect("the parent moved");
    assert_eq!(node.depth(), 6);
    let child = trees.children(moved)[0];
    let element = trees.tree.get(child).expect("the child is live").element();
    assert!(element.render_id().is_some(), "the child was built");
    assert!(!element.is_dirty());
    assert_eq!(
        causes.of(child),
        [RebuildReasons::from_reason(RebuildReason::InitialMount)]
    );
    trees.assert_render_children_follow_slots(trees.root);
    assert_eq!(trees.owner.dirty_count(), 0);
}

/// A component under a key, over `child`.
#[derive(Clone)]
struct Moves {
    key: GlobalKey<Self>,
    child: BoxedView,
}

impl StatelessView for Moves {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.child.clone()
    }
}

impl View for Moves {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }

    fn key(&self) -> Option<&dyn ViewKey> {
        Some(&self.key)
    }
}

/// Why each element was built, in order.
#[derive(Default)]
struct BuildCauses(RefCell<Vec<(ElementId, RebuildReasons)>>);

impl BuildCauses {
    fn of(&self, element: ElementId) -> Vec<RebuildReasons> {
        let causes = self.0.borrow();
        let of_element = causes.iter().filter(|(id, _)| *id == element);
        of_element.map(|(_, reasons)| *reasons).collect()
    }
}

impl TreeObserver for BuildCauses {
    fn element_rebuilt(&self, event: &ElementRebuilt) {
        self.0.borrow_mut().push((event.element, event.reasons));
    }
}

/// An element that was built before and waits for another build as a `GlobalKey` moves what is
/// above it is built once, and not as one that was just mounted: with the cause it waits for while
/// the queue holds it, and as part of what moved once the queue came to it out of the tree.
#[test]
fn an_element_that_waited_as_its_parent_moved_is_not_built_as_a_new_one() {
    for (levels_above_taker, cause) in [
        (0, RebuildReason::StateChange),
        (4, RebuildReason::ParentUpdate),
    ] {
        let log = BuildLog::default();
        let channel = Rc::new(Channel::default());
        let shown = Rc::new(RefCell::new(Vec::new()));
        let moves = Moves {
            key: GlobalKey::new(),
            child: Listens {
                channel: Rc::clone(&channel),
                shown: Rc::clone(&shown),
                child: Row::default().boxed(),
            }
            .boxed(),
        }
        .boxed();
        let switches = |first: BoxedView, then: BoxedView| Switches {
            channel: Rc::clone(&channel),
            first,
            then,
        };
        let mut trees = Trees::new();
        let mut taker = switches(Row::default().boxed(), moves.clone()).boxed();
        for _ in 0..levels_above_taker {
            taker = named("around", &log, taker);
        }
        trees.declare(vec![switches(moves, Row::default().boxed()).boxed(), taker]);
        trees.build();
        let moved = trees.children(trees.children(trees.root)[0])[0];
        let listens = trees.children(moved)[0];
        shown.borrow_mut().clear();

        let causes = Rc::new(BuildCauses::default());
        trees
            .owner
            .set_tree_observer(Rc::clone(&causes) as Rc<dyn TreeObserver>);
        channel.raise();
        trees.build();
        trees.owner.finalize_tree(&mut trees.tree);

        assert_eq!(trees.children(moved), [listens], "it moved along");
        assert_eq!(*shown.borrow(), [1]);
        assert_eq!(causes.of(listens), [RebuildReasons::from_reason(cause)]);
        assert_eq!(trees.owner.dirty_count(), 0);
    }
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
