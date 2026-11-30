//! Acceptance + edge-case tests for the ancestor-finder trio and
//! the render-object finder on `BuildContext`:
//!
//! - `find_ancestor_view` / `find_ancestor` — nearest View match.
//! - `find_ancestor_state` / `find_state` — nearest State match.
//! - `find_root_ancestor_state` / `find_root_state` — root-most
//!   State match.
//! - `find_render_object` — nearest `RenderId` from a
//!   `RenderElement` ancestor.
//!
//! Test fixtures use the same `mount_root` / `insert` shape as
//! `inherited_dependency.rs`, and the finder runs inside the build of a
//! `Recorder` at the reading position. The dependent-tracking concerns of the
//! inherited-lookup APIs are out of scope here: these finders are read-only walks.

use flui_objects::RenderSizedBox;
use flui_rendering::protocol::BoxProtocol;
use flui_view::__runtime::{BuildOwner, ElementTree};
use flui_view::testing::{Recorder, Recording};
use flui_view::{
    BuildContext, BuildContextExt, IntoView, RebuildReason, RenderView, StatelessView, View,
    ViewExt,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

// ============================================================================
// Test fixtures
// ============================================================================

/// A render leaf the reading recorder builds, so its build chain bottoms out.
#[derive(Clone)]
struct LeafView;

impl RenderView for LeafView {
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
    ) -> flui_rendering::RenderUpdateImpact {
        flui_rendering::RenderUpdateImpact::NONE
    }
}

impl View for LeafView {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// A leaf StatelessView used to anchor the dependent in the tree shape.
#[derive(Clone)]
struct DummyChild;

impl StatelessView for DummyChild {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.clone().boxed()
    }
}

impl View for DummyChild {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

/// A second StatelessView type, useful for "intermediate ancestor that
/// should NOT match" scenarios.
#[derive(Clone)]
struct Spacer;

impl StatelessView for Spacer {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.clone().boxed()
    }
}

impl View for Spacer {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

/// A StatelessView with a configurable payload, used for R6
/// (find_ancestor_view returns the matched view's data).
#[derive(Clone)]
struct LabeledView {
    value: u32,
}

impl LabeledView {
    fn value(&self) -> u32 {
        self.value
    }
}

impl StatelessView for LabeledView {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        DummyChild.boxed()
    }
}

impl View for LabeledView {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

// ============================================================================
// Helpers
// ============================================================================

fn create_tree_and_owner() -> (Rc<RefCell<ElementTree>>, Rc<RefCell<BuildOwner>>) {
    let tree = Rc::new(RefCell::new(ElementTree::new()));
    let owner = Rc::new(RefCell::new(BuildOwner::new()));
    (tree, owner)
}

// ============================================================================
// R6: find_ancestor_view returns the nearest matching ancestor
// ============================================================================

pub(crate) fn find_ancestor_view_returns_nearest_match() {
    // Tree shape: LabeledView(42) -> Spacer -> Recorder.
    // From the recorder's build, find_ancestor::<LabeledView> should yield 42.
    let (tree, owner) = create_tree_and_owner();

    let labeled = LabeledView { value: 42 };
    let labeled_id = tree.borrow_mut().mount_root(
        &labeled.boxed(),
        &mut owner.borrow_mut().element_owner_mut(),
    );

    let spacer_id = tree.borrow_mut().insert(
        &Spacer.boxed(),
        labeled_id,
        0,
        &mut owner.borrow_mut().element_owner_mut(),
    );

    let found = Rc::new(Cell::new(None));
    let reader = Recorder::new(LeafView, &Recording::new()).on_build({
        let found = Rc::clone(&found);
        move |ctx| {
            found.set(Some(
                ctx.find_ancestor::<LabeledView, u32>(LabeledView::value),
            ));
        }
    });
    let reader_id = tree.borrow_mut().insert(
        &reader.boxed(),
        spacer_id,
        0,
        &mut owner.borrow_mut().element_owner_mut(),
    );
    owner
        .borrow_mut()
        .schedule_build_for(reader_id, 2, RebuildReason::InitialMount);
    owner.borrow_mut().build_scope(&mut tree.borrow_mut());

    assert_eq!(
        found.get(),
        Some(Some(42)),
        "find_ancestor should return the nearest LabeledView's value"
    );
}

// ============================================================================
// R7: find_ancestor_state returns the nearest matching ancestor's state
// ============================================================================

// ============================================================================
// R8: find_root_ancestor_state returns the ROOT-MOST match (not nearest)
// ============================================================================

// ============================================================================
// Callback contract: closure runs at most once per invocation
// ============================================================================

// ============================================================================
// R9: find_render_object returns the nearest RenderElement ancestor's RenderId
// ============================================================================
