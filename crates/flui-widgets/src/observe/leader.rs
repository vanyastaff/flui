//! The leader an observer places around its child: a `RenderLeaderLayer`
//! publishing under the observer's own [`LayerLink`], so the scene records the
//! child's size and placement where a watch on that link reads them.

use flui_layer::LayerLink;
use flui_objects::RenderLeaderLayer;
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, RenderObjectContext, impl_render_view};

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

impl ConfiguredView for ObservedLeader {
    type Protocol = BoxProtocol;
    type Render = RenderLeaderLayer;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderLeaderLayer>,
    ) -> RenderLeaderLayer {
        RenderLeaderLayer::new(self.link)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(ObservedLeader);
