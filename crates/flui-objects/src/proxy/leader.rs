//! [`RenderLeaderLayer`]: publishes an anchor position and size that
//! [`RenderFollowerLayer`](super::follower::RenderFollowerLayer) instances
//! can position themselves relative to.

use flui_foundation::inspect::{Fields, Inspect};
use flui_layer::{LayerLink, LeaderLayer};
use flui_rendering::layout::{Hooks, Render, RenderConfig, Through};

/// A render object that publishes its own position and size under a
/// [`LayerLink`] so linked [`RenderFollowerLayer`](super::follower::RenderFollowerLayer)
/// instances can anchor to it.
///
/// It draws nothing of its own, and publishes its place whether or not it has a
/// child. The child paints as it would without it.
#[derive(Debug, RenderConfig)]
pub struct RenderLeaderLayer {
    #[affects(paint)]
    link: LayerLink,
}

impl RenderLeaderLayer {
    /// A leader publishing under `link`.
    #[must_use]
    pub const fn new(link: LayerLink) -> Self {
        Self { link }
    }
}

impl Inspect for RenderLeaderLayer {
    fn kind(&self) -> &'static str {
        "RenderLeaderLayer"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("link", &self.link);
    }
}

impl Render for RenderLeaderLayer {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.paint(|shown, ctx| {
        ctx.publish_leader(LeaderLayer::new(shown.node.link, shown.size));
        ctx.paint_children_in_order();
    });
}
