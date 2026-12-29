//! An element with a `GlobalKey` that moves while more of the tree changes: the subtree it stood in
//! leaves, a layout builds what claims it, or the queue still holds what stands under it.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;

use flui_foundation::geometry::Size;
use flui_foundation::{ElementId, ViewKey};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_view::__runtime::WidgetsBinding;
use flui_view::element::{ElementKind, LayoutBuilder};
use flui_view::{
    BoxedView, BuildContext, BuildContextExt, GlobalKey, InheritedView, IntoView, LifecycleContext,
    RebuildHandle, RebuildReason, StatefulView, StatelessView, View, ViewExt, ViewState,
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

/// A component with a `GlobalKey` that counts its states and shows `shown`.
#[derive(Clone)]
struct Place {
    key: GlobalKey<Made>,
    states: Rc<Cell<u32>>,
    shown: Shown,
}

impl Place {
    fn over(view: impl IntoView) -> Self {
        Self {
            key: GlobalKey::new(),
            states: Rc::default(),
            shown: shown(view),
        }
    }
}

/// The state of a [`Place`] and of a [`Page`].
struct Made;

impl StatefulView for Place {
    type State = Made;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Made {
        self.states.set(self.states.get() + 1);
        Made
    }
}

impl ViewState<Place> for Made {
    fn build(&self, view: &Place, _ctx: &dyn BuildContext) -> impl IntoView {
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
    type State = Made;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Made {
        assert!(self.handle.set(ctx.rebuild_handle()).is_ok(), "one state");
        Made
    }
}

impl ViewState<Page> for Made {
    fn build(&self, view: &Page, _ctx: &dyn BuildContext) -> impl IntoView {
        view.shown.borrow().clone()
    }
}

impl View for Page {
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }
}

/// The builder's child claims the place during layout, after the build of the frame let it go.
#[test]
fn a_layout_builder_claims_a_place_that_the_build_let_go() {
    let place = Place::over(Row::default());
    let page = Page {
        shown: shown(place.clone()),
        handle: Rc::default(),
    };
    let pipeline = PipelineCell::new(PipelineOwner::new(
        flui_rendering::TextContextHandle::standalone(),
    ));
    let binding = WidgetsBinding::new();
    binding.set_pipeline_owner(pipeline.clone());
    binding.attach_root_widget(&page).expect("a fresh binding");
    let frame = || {
        binding.rebuild_within_frame();
        let root = binding.with_element_tree(|tree| {
            let render_ids = tree.iter_nodes().filter_map(|(_, node)| {
                let id = node.element().render_id()?;
                Some((node.depth(), id))
            });
            render_ids.min_by_key(|(depth, _)| *depth).map(|(_, id)| id)
        });
        pipeline.with_mut(|pipeline| {
            pipeline.set_root_id(root);
            pipeline.set_root_constraints(Some(BoxConstraints::loose(Size::new(100.0, 100.0))));
        });
        binding
            .settle_layout_with_builders(&pipeline)
            .expect("the page is laid out");
    };
    frame();
    assert_eq!(place.states.get(), 1);

    let (claims, built) = (place.clone(), Rc::new(Cell::new(false)));
    let builds = Rc::clone(&built);
    let builder = LayoutBuilder::new(move |_ctx, _constraints| {
        builds.set(true);
        claims.clone()
    });
    *page.shown.borrow_mut() = builder.boxed();
    page.handle
        .get()
        .expect("the page is built")
        .schedule(RebuildReason::StateChange);
    frame();
    assert!(built.get(), "the layout reached the builder");
    assert_eq!(place.states.get(), 1, "the state moved with its element");
}
