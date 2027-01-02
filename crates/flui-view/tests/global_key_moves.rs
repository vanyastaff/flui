//! An element with a `GlobalKey` that moves while more of the tree changes: the subtree it stood in
//! leaves, a layout builds what claims it, or the queue still holds what stands under it.

use flui_rendering::layout::Mounted;
use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;

use flui_foundation::geometry::Size;
use flui_foundation::inspect::{Fields, Inspect};
use flui_foundation::{ElementId, Single, TextScaleProfile, TextSize, TextSizeRequest, ViewKey};
use flui_objects::RenderFlex;
use flui_painting::TextSizing;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::context::BoxLayoutContext;
use flui_rendering::error::RenderError;
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::traits::RenderBox;
use flui_view::__runtime::WidgetsBinding;
use flui_view::element::{ElementKind, LayoutBuilder};
use flui_view::testing::lazy_page::LazyPage;
use flui_view::testing::lazy_window::{LazyWindow, lazy_window};
use flui_view::{
    BoxedView, BuildContext, BuildContextExt, GlobalKey, InheritedView, IntoView, LifecycleContext,
    RebuildHandle, RebuildReason, RenderObjectContext, RenderView, StatefulView, StatelessView,
    View, ViewExt, ViewState,
};

use crate::first_build::{Row, Trees};

/// What a [`Place`] shows, for a test to change without telling its parent.
type Shown = Rc<RefCell<BoxedView>>;

fn shown(view: impl IntoView) -> Shown {
    Rc::new(RefCell::new(view.into_view().boxed()))
}

fn row(children: Vec<BoxedView>) -> BoxedView {
    Row { children }.boxed()
}

/// A component with a `GlobalKey` that counts its states and builds and shows `shown`.
#[derive(Clone)]
struct Place {
    key: GlobalKey<EmptyState>,
    states: Rc<Cell<u32>>,
    builds: Rc<Cell<u32>>,
    shown: Shown,
}

impl Place {
    fn over(view: impl IntoView) -> Self {
        Self {
            key: GlobalKey::new(),
            states: Rc::default(),
            builds: Rc::default(),
            shown: shown(view),
        }
    }
}

/// The state of a [`Place`] and of a [`Page`].
struct EmptyState;

impl StatefulView for Place {
    type State = EmptyState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> EmptyState {
        self.states.set(self.states.get() + 1);
        EmptyState
    }
}

impl ViewState<Place> for EmptyState {
    fn build(&self, view: &Place, _ctx: &dyn BuildContext) -> impl IntoView {
        view.builds.set(view.builds.get() + 1);
        view.shown.borrow().clone()
    }
}

impl View for Place {
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }

    fn key(&self) -> Option<&dyn ViewKey> {
        Some(&self.key)
    }
}

/// The one element of the tree with the key of `place`.
fn element_of(trees: &Trees, place: &Place) -> ElementId {
    let mut found = trees.tree.iter_nodes().filter(|(_, node)| {
        let key = node.element().current_key();
        key.is_some_and(|key| key.key_eq(&place.key))
    });
    let (id, _) = found.next().expect("the place stands");
    assert!(found.next().is_none(), "the place stands once");
    id
}

/// The place inside goes to a row that stays while the place around it leaves the tree: its
/// parent is let go first, with the render objects of both in one detached batch.
#[test]
fn a_place_leaves_a_subtree_that_leaves_the_tree() {
    let inner = Place::over(Row::default());
    let outer = Place::over(row(vec![
        row(Vec::new()),
        inner.clone().boxed(),
        row(Vec::new()),
    ]));
    let mut trees = Trees::new();
    trees.declare(vec![row(Vec::new()), outer.boxed()]);
    trees.build();
    let element = element_of(&trees, &inner);

    trees.declare(vec![row(vec![inner.clone().boxed()])]);
    trees.build();
    trees.owner.finalize_tree(&mut trees.tree);

    assert_eq!(element_of(&trees, &inner), element);
    assert_eq!(inner.states.get(), 1);
    let stays = trees.children(trees.root)[0];
    trees.assert_render_children_follow_slots(trees.root);
    trees.assert_render_children_follow_slots(stays);
    // The root, the row, and what the place shows: nothing of the outer place is left.
    let render_objects = trees.pipeline.with(|pipeline| pipeline.render_tree().len());
    assert_eq!(render_objects, 3);
}

/// What an inherited read asks for. No tree here provides it, so a component that reads it is
/// built again whenever it comes under another ancestry.
#[derive(Clone)]
struct Ancestry(BoxedView);

impl InheritedView for Ancestry {
    type Data = ();

    fn data(&self) -> &() {
        &()
    }

    fn child(&self) -> &BoxedView {
        &self.0
    }

    fn update_should_notify(&self, _old: &Self) -> bool {
        false
    }
}

impl View for Ancestry {
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::inherited(self)
    }
}

/// A row of its children, made anew by each build, that reads [`Ancestry`].
#[derive(Clone)]
struct Reads(Vec<BoxedView>);

impl StatelessView for Reads {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        assert!(ctx.depend_on::<Ancestry, _>(|_| ()).is_none());
        row(self.0.clone())
    }
}

impl View for Reads {
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::stateless(self)
    }
}

/// `outer` waits to be built when it moves up the tree, and `inner` leaves it in the same frame.
/// What stands between them is queued by the move, at the depth it has now. Built before `outer`,
/// it would show what `outer` is about to replace, and take `inner` back.
#[test]
fn a_moved_place_is_built_before_what_stands_under_it() {
    let inner = Place::over(Row::default());
    let outer = Place::over(Reads(vec![inner.clone().boxed()]).boxed());
    let mut trees = Trees::new();
    trees.declare(vec![row(vec![row(vec![row(vec![outer.clone().boxed()])])])]);
    trees.build();
    let (outer_element, inner_element) = (element_of(&trees, &outer), element_of(&trees, &inner));

    *outer.shown.borrow_mut() = Reads(Vec::new()).boxed();
    let depth = trees.tree.get(outer_element).expect("it stands").depth();
    trees
        .owner
        .schedule_build_for(outer_element, depth, RebuildReason::StateChange);
    trees.declare(vec![outer.clone().boxed(), inner.clone().boxed()]);
    trees.build();
    trees.owner.finalize_tree(&mut trees.tree);

    assert_eq!(element_of(&trees, &outer), outer_element);
    assert_eq!(element_of(&trees, &inner), inner_element);
    assert_eq!((outer.states.get(), inner.states.get()), (1, 1));
    assert_eq!(trees.children(trees.root), [outer_element, inner_element]);
}

/// The page of a window: shows `shown`, and hands out what rebuilds it.
#[derive(Clone)]
struct Page {
    shown: Shown,
    handle: Rc<OnceCell<RebuildHandle>>,
}

impl StatefulView for Page {
    type State = EmptyState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> EmptyState {
        assert!(self.handle.set(ctx.rebuild_handle()).is_ok(), "one state");
        EmptyState
    }
}

impl ViewState<Page> for EmptyState {
    fn build(&self, view: &Page, _ctx: &dyn BuildContext) -> impl IntoView {
        view.shown.borrow().clone()
    }
}

impl View for Page {
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }
}

/// A window whose page is what a test shows in it.
struct Window {
    binding: WidgetsBinding,
    pipeline: PipelineCell,
    page: Page,
}

impl Window {
    fn showing(view: impl IntoView) -> Self {
        let pipeline = PipelineCell::new(PipelineOwner::new(
            flui_rendering::TextContextHandle::standalone(),
        ));
        let binding = WidgetsBinding::new();
        binding.set_pipeline_owner(pipeline.clone());
        let page = Page {
            shown: shown(view),
            handle: Rc::default(),
        };
        binding.attach_root_widget(&page).expect("a fresh binding");
        let window = Self {
            binding,
            pipeline,
            page,
        };
        window.build();
        window.lay_out().expect("the page is laid out");
        window
    }

    fn show(&self, view: impl IntoView) {
        *self.page.shown.borrow_mut() = view.into_view().boxed();
        let handle = self.page.handle.get().expect("the page is built");
        handle.schedule(RebuildReason::StateChange);
        self.build();
    }

    fn build(&self) {
        self.binding.rebuild_within_frame();
        let root = self.binding.with_element_tree(|tree| {
            let render_ids = tree.iter_nodes().filter_map(|(_, node)| {
                let id = node.element().render_id()?;
                Some((node.depth(), id))
            });
            render_ids.min_by_key(|(depth, _)| *depth).map(|(_, id)| id)
        });
        self.pipeline.with_mut(|pipeline| {
            pipeline.set_root_id(root);
            pipeline.set_root_constraints(Some(BoxConstraints::loose(Size::new(100.0, 100.0))));
        });
    }

    fn lay_out(&self) -> Result<(), flui_foundation::TreeError<RenderError>> {
        self.binding.settle_layout_with_builders(&self.pipeline)
    }
}

/// A builder whose child is `place`.
fn claims(place: &Place) -> LayoutBuilder {
    let place = place.clone();
    LayoutBuilder::new(move |_ctx, _constraints| place.clone())
}

/// The builder's child claims the place during layout, after the build of the frame let it go.
#[test]
fn a_layout_builder_claims_a_place_that_the_build_let_go() {
    let place = Place::over(Row::default());
    let window = Window::showing(place.clone());

    window.show(claims(&place));
    window.lay_out().expect("the page is laid out");

    assert_eq!(place.builds.get(), 2, "the layout reached the builder");
    assert_eq!(place.states.get(), 1, "the state moved with its element");
}

/// A [`Row`] that lays out its children, for a builder among them to build.
#[derive(Clone)]
struct Laid(Vec<BoxedView>);

impl RenderView for Laid {
    type Protocol = BoxProtocol;
    type RenderObject = Mounted<RenderFlex>;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> Mounted<RenderFlex> {
        Mounted::new(RenderFlex::column())
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut Mounted<RenderFlex>,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }

    fn has_children(&self) -> bool {
        !self.0.is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        for child in &self.0 {
            visitor(child);
        }
    }
}

impl View for Laid {
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::render_variable(self)
    }
}

/// A window whose layout builder shows `outer`, which reads its ancestry and has `inner` under it.
/// `outer` is to lose `inner` and waits to be built, in the queue of the builder.
fn outer_waits_in_a_builder(outer: &Place, builder: LayoutBuilder) -> Window {
    let window = Window::showing(Laid(vec![builder.boxed()]));
    *outer.shown.borrow_mut() = Reads(Vec::new()).boxed();
    let (element, depth) = window.binding.with_element_tree(|tree| {
        let mut places = tree.iter_nodes().filter(|(_, node)| {
            let key = node.element().current_key();
            key.is_some_and(|key| key.key_eq(&outer.key))
        });
        let (id, node) = places.next().expect("the place stands");
        (id, node.depth())
    });
    window.binding.with_build_owner_mut(|owner| {
        owner.schedule_build_for(element, depth, RebuildReason::StateChange);
    });
    window
}

/// The builder wraps `outer` while `inner` leaves it for the page. The turn of `outer` to build
/// comes while it is out of the tree; claimed, it is built before what stands under it, which
/// would take `inner` back by the old view.
#[test]
fn a_place_whose_turn_came_out_of_the_tree_is_built_before_what_stands_under_it() {
    let inner = Place::over(Row::default());
    let outer = Place::over(Reads(vec![inner.clone().boxed()]).boxed());
    let builder = |wrapped: bool| {
        let outer = outer.clone();
        LayoutBuilder::new(move |_ctx, _constraints| {
            if wrapped {
                Reads(vec![outer.clone().boxed()]).boxed()
            } else {
                outer.clone().boxed()
            }
        })
    };
    let window = outer_waits_in_a_builder(&outer, builder(false));

    window.show(Laid(vec![builder(true).boxed(), inner.clone().boxed()]));
    window.lay_out().expect("the page is laid out");

    assert_eq!((outer.states.get(), inner.states.get()), (1, 1));
    assert_eq!(inner.builds.get(), 2, "it was built where it went, once");
}

/// `outer` and `inner` leave the builder for the page. The builder's queue holds `outer` still,
/// and the build of the page takes it from there before it comes to what stands under it.
#[test]
fn a_place_that_left_a_layout_builder_is_built_before_what_stands_under_it() {
    let inner = Place::over(Row::default());
    let outer = Place::over(Reads(vec![inner.clone().boxed()]).boxed());
    let window = outer_waits_in_a_builder(&outer, claims(&outer));

    let empty = LayoutBuilder::new(|_ctx, _constraints| Row::default());
    window.show(Laid(vec![
        empty.boxed(),
        outer.clone().boxed(),
        inner.clone().boxed(),
    ]));
    window.lay_out().expect("the page is laid out");

    assert_eq!((outer.states.get(), inner.states.get()), (1, 1));
    assert_eq!(inner.builds.get(), 2, "it was built where it went, once");
}

/// Asks for text to be prepared while `waits`, then lays out its child.
#[derive(Clone, Debug)]
struct Prepares {
    waits: Rc<Cell<bool>>,
    child: BoxedView,
}

/// The render object of a [`Prepares`].
#[derive(Debug)]
struct Preparing(Rc<Cell<bool>>);

impl Inspect for Preparing {
    fn kind(&self) -> &'static str {
        "Preparing"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl RenderBox for Preparing {
    type Arity = Single;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        if self.0.get() {
            // No size is answered yet, as in the first pass over a text of the system's scale.
            let unanswered = TextSizing::exact([]).expect("answers to no question agree");
            let asked = TextSizeRequest {
                size: TextSize::try_new(12.0).expect("a finite size"),
                profile: TextScaleProfile::Body,
            };
            ctx.text()?.resolve_size(asked, Some(&unanswered))?;
        }
        ctx.layout_single_child()
    }
}

impl RenderView for Prepares {
    type Protocol = BoxProtocol;
    type RenderObject = Preparing;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> Preparing {
        Preparing(Rc::clone(&self.waits))
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut Preparing,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }

    fn has_children(&self) -> bool {
        true
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        visitor(&self.child);
    }
}

impl View for Prepares {
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::render_variable(self)
    }
}

/// A layout that waits for text is gone on with later: what the build let go waits for it too.
#[test]
fn a_place_waits_for_the_layout_that_waits_for_text() {
    let place = Place::over(Row::default());
    let window = Window::showing(place.clone());

    let waits = Rc::new(Cell::new(true));
    window.show(Prepares {
        waits: Rc::clone(&waits),
        child: claims(&place).boxed(),
    });
    let pending = window.lay_out().expect_err("the text is not prepared");
    assert!(matches!(*pending, RenderError::TextPreparationPending(_)));
    waits.set(false);
    window.lay_out().expect("the page is laid out");

    assert_eq!(place.builds.get(), 2, "the layout reached the builder");
    assert_eq!(place.states.get(), 1, "the state moved with its element");
}

/// A lazy list of `count` rows, each made by `row`.
fn list(count: usize, row: impl Fn() -> BoxedView + 'static) -> BoxedView {
    lazy_window(
        LazyWindow::new(0..count),
        count,
        Rc::new(move |_| Some(row())),
    )
    .boxed()
}

/// The place stood in a list that left the page, and the row of another one claims it as that list
/// is served, after the layout.
#[test]
fn a_lazy_list_claims_a_place_that_the_build_let_go() {
    let place = Place::over(Row::default());
    let holds = |place: &Place| {
        let place = place.clone();
        list(1, move || place.clone().boxed())
    };
    let rows = || list(1, || Row::default().boxed());
    let mut page = LazyPage::new(vec![rows(), holds(&place)]);
    page.frame();
    assert_eq!(place.states.get(), 1);

    let claims = list(2, {
        let place = place.clone();
        let made = Cell::new(0);
        move || {
            made.set(made.get() + 1);
            if made.get() == 1 {
                Row::default().boxed()
            } else {
                place.clone().boxed()
            }
        }
    });
    page.show(vec![claims]);
    page.frame();
    assert_eq!(page.rows(0), [0, 1]);
    assert_eq!(place.states.get(), 1, "the state moved with its element");
}

/// A list that left the tree under a key was asked for rows by the layout before. It has none built
/// for it while it waits to be claimed or unmounted, since its render object is detached.
#[test]
fn a_lazy_list_that_left_the_tree_is_not_served() {
    let built = Rc::new(Cell::new(0));
    let builds = Rc::clone(&built);
    let place = Place::over(list(3, move || {
        builds.set(builds.get() + 1);
        Row::default().boxed()
    }));
    let mut page = LazyPage::new(vec![list(1, || Row::default().boxed()), place.boxed()]);
    page.layout();

    page.show(vec![list(1, || Row::default().boxed())]);
    page.frame();

    assert_eq!(built.get(), 0);
    assert_eq!(page.rows(0), [0]);
}

/// Two rows show one place, and the frame ends before its last step, which would report them. The
/// next frame that reaches its end reports them, once.
#[test]
fn a_duplicate_of_a_frame_that_failed_is_reported_by_the_next() {
    let place = Place::over(Row::default());
    let one = row(vec![place.boxed()]);
    let builder = LayoutBuilder::new(|_ctx, _constraints| Row::default());
    let window = Window::showing(row(vec![one.clone(), builder.clone().boxed()]));
    window.show(row(vec![one.clone(), builder.boxed(), one]));
    window.lay_out().expect("the page is laid out");
    let reports = || {
        window
            .binding
            .with_build_owner_mut(|owner| owner.take_global_key_diagnostics().len())
    };
    assert_eq!(reports(), 0, "the frame has not ended");

    window.binding.draw_frame();
    assert_eq!(reports(), 1);
    window.binding.draw_frame();
    assert_eq!(reports(), 0);
}
