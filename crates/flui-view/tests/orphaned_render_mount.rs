//! A render element built under an element-tree parent that carries an
//! active `PipelineOwner` but has no render object anywhere above it must be
//! refused, not silently adopted parentless.
//!
//! The shape this refuses: a component (render-less) root mounted directly
//! through `mount_root_with_pipeline_owner` hands its `PipelineOwner` to its
//! children but owns no render object, and neither does anything above it, so
//! a render child built under it would enter the render tree with no parent
//! link. Production roots are wrapped in `RootRenderView`, which owns a render
//! object: the shape is reachable only through the low-level attach primitive,
//! which is exactly where the refusal belongs.
//!
//! The legal bare root (render element mounted as the element-tree
//! root, no element-tree parent) is pinned by flui-testing's
//! `the_mount_frame_installs_the_render_root_at_the_window_size_and_paints`
//! (`tests/mount_bootstrap.rs`) and is untouched.

use flui_objects::RenderSizedBox;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_view::__runtime::{BuildOwner, ElementTree};
use flui_view::{BuildContext, IntoView, RebuildReason, RenderView, StatelessView, View, ViewExt};

// ============================================================================
// Fixtures
// ============================================================================

/// Minimal render leaf: creates a real render object at its first build.
#[derive(Clone)]
struct OrphanProbeLeaf;

impl RenderView for OrphanProbeLeaf {
    type Protocol = flui_rendering::protocol::BoxProtocol;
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
}

impl View for OrphanProbeLeaf {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// A component (render-less) root: hands its `PipelineOwner` to its child and
/// owns no render object, so the render child it builds has no render parent.
#[derive(Clone)]
struct OrphanProbeRoot;

impl StatelessView for OrphanProbeRoot {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        OrphanProbeLeaf.boxed()
    }
}

impl View for OrphanProbeRoot {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

fn misuse_tree() -> (
    PipelineCell,
    ElementTree,
    BuildOwner,
    flui_foundation::ElementId,
) {
    let pipeline = PipelineCell::new(PipelineOwner::new(
        flui_rendering::TextContextHandle::standalone(),
    ));
    let mut tree = ElementTree::new();
    let mut build_owner = BuildOwner::new();
    let root_id = tree.mount_root_with_pipeline_owner(
        &OrphanProbeRoot.boxed(),
        Some(pipeline.clone()),
        &mut build_owner.element_owner_mut(),
    );
    (pipeline, tree, build_owner, root_id)
}

// ============================================================================
// The misuse, driven through the public seams
// ============================================================================

// Debug-only: the refusal is the `debug_assert!` arm, which release compiles
// out: there the render object enters the tree and the tracing::error event is
// the only signal, which no test here asserts.
#[test]
#[should_panic(expected = "orphan the render object")]
fn a_render_child_built_under_a_renderless_owner_carrying_parent_is_refused() {
    // The error view the drain puts in the leaf's place has no render parent
    // either, so the refusal reaches the caller of the build.
    let (_pipeline, mut tree, mut build_owner, root_id) = misuse_tree();
    build_owner.schedule_build_for(root_id, 0, RebuildReason::InitialMount);
    build_owner.build_scope(&mut tree);
}
