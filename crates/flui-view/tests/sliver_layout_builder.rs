//! `SliverLayoutBuilder` in the build-during-layout registry: registered at
//! mount, withdrawn at unmount.

use flui_objects::RenderViewport;
use flui_rendering::constraints::AxisDirection;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::view::ScrollPosition;
use flui_view::__runtime::{BuildOwner, ElementTree};
use flui_view::element::{ElementKind, SliverLayoutBuilder};
use flui_view::{BoxedView, ErrorView, RebuildReason, RenderView, View, ViewExt};

/// A viewport of the slivers it holds.
#[derive(Clone)]
struct Slivers(Vec<BoxedView>);

impl RenderView for Slivers {
    type Protocol = BoxProtocol;
    type RenderObject = RenderViewport<ScrollPosition>;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderViewport::new(AxisDirection::TopToBottom)
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        flui_rendering::RenderUpdateImpact::NONE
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

impl View for Slivers {
    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::render_variable(self)
    }
}

/// A sliver layout builder registers its cell when it is mounted and withdraws
/// it when its parent drops it, before any layout pass could prune the entry.
#[test]
fn a_sliver_layout_builder_leaves_the_registry_when_it_is_unmounted() {
    let pipeline = PipelineCell::new(PipelineOwner::new(
        flui_rendering::TextContextHandle::standalone(),
    ));
    let mut owner = BuildOwner::new();
    let mut tree = ElementTree::new();
    let builder = SliverLayoutBuilder::new(|_ctx, _dimensions| ErrorView::new("not laid out"));
    let root = tree.mount_root_with_pipeline_owner(
        &Slivers(vec![builder.boxed()]).boxed(),
        Some(pipeline),
        &mut owner.element_owner_mut(),
    );
    owner.schedule_build_for(root, 0, RebuildReason::InitialMount);
    owner.build_scope(&mut tree);
    assert_eq!(
        owner.layout_builder_count(),
        1,
        "registered in the first build"
    );

    tree.update(root, &Slivers(Vec::new()), &mut owner.element_owner_mut());
    owner.schedule_build_for(root, 0, RebuildReason::ParentUpdate);
    owner.build_scope(&mut tree);
    owner.finalize_tree(&mut tree);
    assert_eq!(owner.layout_builder_count(), 0, "withdrawn at unmount");
}
