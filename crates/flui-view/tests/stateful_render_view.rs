//! A `StatefulRenderView` mounts one element that holds a state and one
//! render object (ADR-0322 §4).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_objects::{RenderOpacity, RenderSizedBox, RenderWrap};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::layout::Mounted;
use flui_rendering::protocol::BoxProtocol;
use flui_testing::scenario::{InspectLevel, InspectNode, Tester};
use flui_view::__runtime::{BuildOwner, ElementTree, LifecycleHook};
use flui_view::{
    BuildContext, BuildContextExt, ChildViews, IntoView, LifecycleContext, ProvidedSlot,
    ProvidedValue, RebuildHandle, RebuildReason, RenderObjectContext, RenderUpdate, RenderView,
    RenderViewState, StatefulRenderView, StatelessView, View, ViewExt,
};

type Log = Rc<RefCell<Vec<&'static str>>>;

/// What the test reaches into the mounted state through.
#[derive(Clone, Default)]
struct Wires {
    log: Log,
    /// The state's rebuild handle, taken in `init_state`.
    rebuild: Rc<RefCell<Option<RebuildHandle>>>,
    /// A factor the state multiplies the view's opacity by.
    factor: Rc<Cell<f64>>,
    /// What the child read from the value the state publishes.
    seen: Rc<Cell<Option<u32>>>,
}

impl Wires {
    fn new() -> Self {
        let wires = Self::default();
        wires.factor.set(1.0);
        wires
    }

    fn take_log(&self) -> Vec<&'static str> {
        std::mem::take(&mut *self.log.borrow_mut())
    }

    fn rebuild(&self) {
        self.rebuild
            .borrow()
            .as_ref()
            .expect("init_state stored the rebuild handle")
            .schedule(RebuildReason::StateChange);
    }
}

/// Which hook of the state is authored to fail.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum Fail {
    #[default]
    Nothing,
    InitState,
    Create,
    Update,
    /// The update, before the render object is handed to it.
    Lend,
    Dispose,
}

#[derive(Clone, Debug, PartialEq)]
struct Tint(u32);

impl ProvidedValue for Tint {
    fn update_should_notify(&self, old: &Self) -> bool {
        self != old
    }
}

/// A fade whose state scales the view's opacity.
#[derive(Clone)]
struct Fade {
    opacity: f64,
    tint: u32,
    fail: Fail,
    wires: Wires,
}

impl Fade {
    fn new(opacity: f64, wires: &Wires) -> Self {
        Self {
            opacity,
            tint: 7,
            fail: Fail::Nothing,
            wires: wires.clone(),
        }
    }

    fn failing(mut self, fail: Fail) -> Self {
        self.fail = fail;
        self
    }
}

struct FadeState {
    wires: Wires,
    fail: Fail,
}

impl StatefulRenderView for Fade {
    type Protocol = BoxProtocol;
    type RenderObject = Mounted<RenderOpacity>;
    type State = FadeState;

    fn create_state(&self, _ctx: &dyn flui_view::LifecycleContext) -> Self::State {
        FadeState {
            wires: self.wires.clone(),
            fail: self.fail,
        }
    }

    fn create_render_object(
        &self,
        state: &FadeState,
        _ctx: &RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        self.wires.log.borrow_mut().push("create");
        assert!(self.fail != Fail::Create, "create failure");
        Mounted::new(RenderOpacity::new(self.opacity * state.wires.factor.get()))
    }

    fn did_unmount_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) {
        self.wires.log.borrow_mut().push("release");
    }
}

impl RenderViewState<Fade> for FadeState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.wires.log.borrow_mut().push("init");
        assert!(self.fail != Fail::InitState, "init_state failure");
        *self.wires.rebuild.borrow_mut() = Some(ctx.rebuild_handle());
    }

    fn did_update_view(&mut self, _old: &Fade, new: &Fade) {
        self.wires.log.borrow_mut().push("did_update");
        self.fail = new.fail;
    }

    fn update_render_object(
        &self,
        view: &Fade,
        _ctx: &RenderObjectContext<'_>,
        render_object: &mut Mounted<RenderOpacity>,
    ) -> RenderUpdateImpact {
        self.wires.log.borrow_mut().push("update");
        assert!(self.fail != Fail::Update, "update failure");
        render_object.update(&mut RenderOpacity::new(
            view.opacity * self.wires.factor.get(),
        ))
    }

    fn lend_update(
        &self,
        view: &Fade,
        apply: &mut dyn FnMut(&mut RenderUpdate<'_, Mounted<RenderOpacity>>),
    ) {
        assert!(self.fail != Fail::Lend, "lend failure");
        apply(&mut |ctx, render_object| self.update_render_object(view, ctx, render_object));
    }

    fn provide(&self, view: &Fade, _ctx: &dyn BuildContext, values: &mut ProvidedSlot<'_>) {
        self.wires.log.borrow_mut().push("provide");
        values.value(Tint(view.tint));
    }

    fn child(&self, _view: &Fade, _ctx: &dyn BuildContext) -> impl Into<flui_view::Child> {
        self.wires.log.borrow_mut().push("child");
        Reader(self.wires.clone())
    }

    fn dispose(&mut self) {
        self.wires.log.borrow_mut().push("dispose");
        assert!(self.fail != Fail::Dispose, "dispose failure");
    }
}

flui_view::impl_stateful_render_view!(Fade);

/// Reads the tint published above it.
#[derive(Clone)]
struct Reader(Wires);

impl StatelessView for Reader {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        self.0.seen.set(ctx.depend_on::<Tint, _>(|tint| tint.0));
        Leaf
    }
}

impl View for Reader {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

#[derive(Clone)]
struct Leaf;

impl RenderView for Leaf {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
        RenderSizedBox::shrink()
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }
}

flui_view::impl_render_view!(Leaf);

/// The child elements of the one element of `kind`, in order.
fn children_of(t: &mut Tester, kind: &str) -> Vec<InspectNode> {
    let elements = t.inspect_widget_tree(InspectLevel::Summary).nodes;
    let parent = elements.iter().find(|element| element.kind == kind);
    let parent = parent.expect("the view is mounted");
    parent.children().map(|child| (*child).clone()).collect()
}

/// The opacity of every `RenderOpacity` in the render tree.
fn opacities(t: &mut Tester) -> Vec<f64> {
    t.platform().pipeline_owner().with(|owner| {
        owner
            .render_tree()
            .iter()
            .filter_map(|(_, node)| node.downcast_render_object::<Mounted<RenderOpacity>>())
            .map(|node| node.configuration().opacity())
            .collect::<Vec<f64>>()
    })
}

#[test]
fn a_stateful_render_view_is_one_element_with_its_state_and_render_object() {
    let wires = Wires::new();
    wires.factor.set(0.5);
    let mut t = Tester::mount(Fade::new(0.5, &wires));

    assert_eq!(
        wires.take_log(),
        ["init", "create", "provide", "child"],
        "the first build initializes the state, then creates the render object from it"
    );
    assert_eq!(opacities(&mut t), [0.25], "the state's part is in it");
    assert_eq!(
        wires.seen.get(),
        Some(7),
        "the child mounts under `provide`"
    );

    let children = children_of(&mut t, "Fade");
    assert_eq!(children.len(), 1);
    assert_eq!(
        children[0].kind, "Reader",
        "no element sits between the view and the child it builds"
    );
    t.finish();
}

/// A render object without a child, sized by its state: the view leaves
/// `child` out.
#[derive(Clone)]
struct Dot {
    side: Rc<Cell<f64>>,
}

struct DotState {
    side: Rc<Cell<f64>>,
}

impl StatefulRenderView for Dot {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;
    type State = DotState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> DotState {
        DotState {
            side: Rc::clone(&self.side),
        }
    }

    fn create_render_object(
        &self,
        state: &DotState,
        _ctx: &RenderObjectContext<'_>,
    ) -> RenderSizedBox {
        RenderSizedBox::square(state.side.get())
    }
}

impl RenderViewState<Dot> for DotState {
    fn update_render_object(
        &self,
        _view: &Dot,
        _ctx: &RenderObjectContext<'_>,
        render_object: &mut RenderSizedBox,
    ) -> RenderUpdateImpact {
        render_object.set_size(Some(self.side.get()), Some(self.side.get()))
    }
}

flui_view::impl_stateful_render_view!(Dot);

/// A view that builds no child is one element and one render object, in its
/// first build and in every later one.
#[test]
fn a_stateful_render_view_without_a_child_is_a_leaf() {
    let side = Rc::new(Cell::new(10.0));
    let dot = Dot {
        side: Rc::clone(&side),
    };
    let mut t = Tester::mount(dot.clone());
    let widths = |t: &mut Tester| {
        t.platform().pipeline_owner().with(|owner| {
            owner
                .render_tree()
                .iter()
                .filter_map(|(_, node)| node.downcast_render_object::<RenderSizedBox>())
                .map(RenderSizedBox::width)
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(children_of(&mut t, "Dot"), []);
    assert_eq!(widths(&mut t), [Some(10.0)]);

    side.set(20.0);
    t.replace_root(dot);
    assert_eq!(children_of(&mut t, "Dot"), []);
    assert_eq!(widths(&mut t), [Some(20.0)]);
    t.finish();
}

/// A leaf as wide as it says.
#[derive(Clone)]
struct Mark(f64);

impl RenderView for Mark {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> RenderSizedBox {
        RenderSizedBox::new(Some(self.0), Some(10.0))
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        render_object: &mut RenderSizedBox,
    ) -> RenderUpdateImpact {
        render_object.set_size(Some(self.0), Some(10.0))
    }
}

flui_view::impl_render_view!(Mark);

/// A wrap of marks of the widths it is given, whose state builds a child for each.
#[derive(Clone)]
struct Marks {
    widths: Vec<f64>,
    fail: bool,
}

struct MarksState;

impl StatefulRenderView for Marks {
    type Protocol = BoxProtocol;
    type RenderObject = Mounted<RenderWrap>;
    type State = MarksState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> MarksState {
        MarksState
    }

    fn create_render_object(
        &self,
        _state: &MarksState,
        _ctx: &RenderObjectContext<'_>,
    ) -> Mounted<RenderWrap> {
        Mounted::new(RenderWrap::new())
    }
}

impl RenderViewState<Marks> for MarksState {
    fn update_render_object(
        &self,
        _view: &Marks,
        _ctx: &RenderObjectContext<'_>,
        _wrap: &mut Mounted<RenderWrap>,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }

    fn children(&self, view: &Marks, _ctx: &dyn BuildContext) -> ChildViews {
        assert!(!view.fail, "children failure");
        let mark = |&width: &f64| Mark(width).boxed();
        view.widths.iter().map(mark).collect::<Vec<_>>().into()
    }
}

flui_view::impl_stateful_render_view!(Marks);

/// The children a state answers from `children` are mounted under the view's render object in
/// their order, a later build matches them by place, and a panic of the hook leaves one error
/// view where they stood.
#[test]
fn a_stateful_render_view_mounts_the_children_its_state_builds_in_order() {
    let marks = |widths: &[f64], fail| Marks {
        widths: widths.to_vec(),
        fail,
    };
    let mut t = Tester::mount(marks(&[10.0, 20.0, 30.0], false));
    let widths = |t: &mut Tester| {
        t.platform().pipeline_owner().with(|owner| {
            let tree = owner.render_tree();
            let (_, wrap) = tree
                .iter()
                .find(|(_, node)| {
                    node.downcast_render_object::<Mounted<RenderWrap>>()
                        .is_some()
                })
                .expect("the view's render object is mounted");
            wrap.children()
                .iter()
                .map(|&child| {
                    tree.get(child)
                        .and_then(|node| node.downcast_render_object::<RenderSizedBox>())
                        .and_then(RenderSizedBox::width)
                })
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(widths(&mut t), [Some(10.0), Some(20.0), Some(30.0)]);
    let ids = |children: Vec<InspectNode>| {
        children
            .into_iter()
            .map(|child| child.id)
            .collect::<Vec<_>>()
    };
    let first = ids(children_of(&mut t, "Marks"));

    t.replace_root(marks(&[15.0, 25.0], false));
    assert_eq!(widths(&mut t), [Some(15.0), Some(25.0)]);
    assert_eq!(
        ids(children_of(&mut t, "Marks")),
        first[..2],
        "a child keeps its element across a build"
    );

    t.replace_root(marks(&[15.0, 25.0], true));
    assert_eq!(children_of(&mut t, "Marks").len(), 1);
    t.finish();
}

#[test]
fn a_scheduled_state_change_updates_the_render_object() {
    let wires = Wires::new();
    let mut t = Tester::mount(Fade::new(0.5, &wires));
    wires.take_log();

    t.pump();
    assert!(wires.take_log().is_empty(), "a clean element runs no hook");

    wires.factor.set(0.5);
    wires.rebuild();
    t.pump();
    assert_eq!(wires.take_log(), ["update", "provide", "child"]);
    assert_eq!(opacities(&mut t), [0.25]);
    t.finish();
}

#[test]
fn a_new_view_reaches_the_state_before_the_render_object() {
    let wires = Wires::new();
    let mut t = Tester::mount(Fade::new(0.5, &wires));
    wires.take_log();

    let mut next = Fade::new(0.8, &wires);
    next.tint = 9;
    t.replace_root(next);
    assert_eq!(
        wires.take_log(),
        ["did_update", "update", "provide", "child"]
    );
    assert_eq!(opacities(&mut t), [0.8], "the same render object, updated");
    assert_eq!(
        wires.seen.get(),
        Some(9),
        "the reader follows the new value"
    );
    t.finish();
}

#[test]
fn unmount_disposes_the_state_and_removes_the_render_object() {
    let wires = Wires::new();
    let mut t = Tester::mount(Fade::new(0.5, &wires));
    wires.take_log();

    t.replace_root(Leaf);
    assert_eq!(
        wires.take_log(),
        ["dispose", "release"],
        "the view releases the render object after the state is disposed"
    );
    assert_eq!(opacities(&mut t), [] as [f64; 0]);
    t.finish();
}

#[test]
fn a_dispose_panic_still_removes_the_render_object() {
    let wires = Wires::new();
    let mut t = Tester::mount(Fade::new(0.5, &wires).failing(Fail::Dispose));
    wires.take_log();

    t.replace_root(Leaf);
    assert_eq!(
        wires.take_log(),
        ["dispose", "release"],
        "the view releases the render object after the state is disposed"
    );
    assert_eq!(opacities(&mut t), [] as [f64; 0]);
    t.finish();
}

#[test]
fn a_state_that_failed_to_initialize_is_not_disposed() {
    let wires = Wires::new();
    let mut t = Tester::mount(Leaf);
    t.replace_root(Fade::new(0.5, &wires).failing(Fail::InitState));

    assert_eq!(
        wires.take_log(),
        ["init"],
        "nothing runs after init_state failed: no render object is created"
    );
    assert!(
        opacities(&mut t).is_empty(),
        "the element is replaced before it creates a render object"
    );
    t.finish();
}

/// The state was initialized before the render object was to be created, so it is disposed, and
/// there is no render object to release.
#[test]
fn a_create_panic_disposes_the_state_and_releases_nothing() {
    let wires = Wires::new();
    let mut t = Tester::mount(Leaf);
    t.replace_root(Fade::new(0.5, &wires).failing(Fail::Create));
    assert_eq!(wires.take_log(), ["init", "create", "dispose"]);
    assert_eq!(opacities(&mut t), [] as [f64; 0]);

    t.replace_root(Fade::new(0.3, &wires));
    assert_eq!(wires.take_log(), ["init", "create", "provide", "child"]);
    assert_eq!(opacities(&mut t), [0.3]);
    t.finish();
}

#[test]
fn an_update_panic_replaces_the_element_and_the_next_frame_runs() {
    let wires = Wires::new();
    let mut t = Tester::mount(Fade::new(0.5, &wires));
    wires.take_log();

    t.replace_root(Fade::new(0.8, &wires).failing(Fail::Update));
    assert_eq!(
        wires.take_log(),
        ["did_update", "update", "dispose", "release"],
        "the failed update stops the build; the initialized state is disposed"
    );
    assert_eq!(opacities(&mut t), [] as [f64; 0]);

    t.replace_root(Fade::new(0.3, &wires));
    assert_eq!(wires.take_log(), ["init", "create", "provide", "child"]);
    assert_eq!(opacities(&mut t), [0.3]);
    t.finish();
}

/// An update that fails before the render object is handed to it is the failure of the element too.
#[test]
fn a_panic_before_the_update_replaces_the_element_and_the_next_frame_runs() {
    let wires = Wires::new();
    let mut t = Tester::mount(Fade::new(0.5, &wires));
    t.replace_root(Fade::new(0.8, &wires).failing(Fail::Lend));
    assert_eq!(opacities(&mut t), [] as [f64; 0]);
    t.replace_root(Fade::new(0.3, &wires));
    assert_eq!(opacities(&mut t), [0.3]);
    t.finish();
}

/// A tree with no pipeline, so the build owner's own record of a contained
/// failure can be read: the host of a window consumes it as a frame
/// failure.
#[test]
fn a_state_hook_failure_is_recorded_against_its_hook() {
    for (fail, hook) in [
        (Fail::InitState, LifecycleHook::InitState),
        (Fail::Dispose, LifecycleHook::Dispose),
    ] {
        let wires = Wires::new();
        let view = Under(Fade::new(0.5, &wires).failing(fail));
        let mut tree = ElementTree::new();
        let mut owner = BuildOwner::new();
        let root = tree.mount_root(&view.boxed(), &mut owner.element_owner_mut());
        owner.schedule_build_for(root, 0, RebuildReason::InitialMount);
        owner.build_scope(&mut tree);
        if fail == Fail::Dispose {
            let fade = tree
                .iter_nodes()
                .find(|(_, node)| node.parent() == Some(root))
                .map(|(id, _)| id)
                .expect("the fade is mounted under its parent");
            let _removed = tree.remove(fade, &mut owner.element_owner_mut());
        }
        let recovered = owner.take_recovered_panics();
        assert_eq!(recovered.len(), 1, "{fail:?}: {recovered:?}");
        assert_eq!(recovered[0].hook, hook);
    }
}

/// A parent for the fade, so a failed first build has an element to be
/// replaced under.
#[derive(Clone)]
struct Under(Fade);

impl StatelessView for Under {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.0.clone()
    }
}

impl View for Under {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}
