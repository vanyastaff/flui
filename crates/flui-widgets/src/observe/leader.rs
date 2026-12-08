//! The leader an observer places around its child: a `RenderLeaderLayer`
//! publishing under the observer's own [`LayerLink`], so the scene records the
//! child's size and placement where a watch on that link reads them.

use flui_layer::LayerLink;
use flui_objects::RenderLeaderLayer;
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, RenderView, impl_render_view};

/// Publishes its child's laid-out size and placement under `link`, and is
/// otherwise transparent: it lays out, paints and hit-tests as its child.
#[derive(Debug, Clone)]
pub(super) struct ObservedLeader {
    link: LayerLink,
    child: Child,
}

impl ObservedLeader {
    pub(super) fn new(link: LayerLink, child: Child) -> Self {
        Self { link, child }
    }
}

impl RenderView for ObservedLeader {
    type Protocol = BoxProtocol;
    type RenderObject = RenderLeaderLayer;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderLeaderLayer::new(self.link)
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        render_object.set_link(self.link)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(ObservedLeader);
