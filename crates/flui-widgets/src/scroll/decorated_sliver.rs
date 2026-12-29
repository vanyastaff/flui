//! [`DecoratedSliver`]: paints a [`BoxDecoration`](flui_painting::styling::BoxDecoration) behind or in front of a sliver, over
//! everything the sliver can paint.

use flui_foundation::CreationSite;
use flui_objects::{DecorationPosition, RenderDecoratedSliver};
use flui_painting::styling::{BoxDecoration, DecorationGeometry};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::protocol::SliverProtocol;
use flui_view::{Child, IntoView, RenderObjectContext, RenderView};

use crate::Directionality;

/// Paints a [`BoxDecoration`](flui_painting::styling::BoxDecoration) (colour, gradient, border, shadow, image) behind a **sliver**
/// child, over everything the sliver can paint, scrolled off or not.
///
/// The decoration scrolls with the content and covers items a lazy list has not built, so its
/// rounded corners and border sit at the sliver's real start and end rather than at the edge of
/// the viewport. Around a pinned header it follows the header. Use
/// [`DecoratedSliver::foreground`] to paint it over the sliver. A shadow that reaches past the
/// scroll view is cut by the scroll view's clip while the content overflows it; set the scroll
/// view's `clip_behavior` to `Clip::None` to show it. Without a child the sliver takes no space
/// and paints nothing.
#[derive(Clone, Debug)]
pub struct DecoratedSliver {
    decoration: DecorationGeometry,
    position: DecorationPosition,
    child: Child,
    site: CreationSite,
}

impl DecoratedSliver {
    /// Paints `decoration` behind the sliver [`child`](Self::child).
    #[track_caller]
    pub fn new(decoration: impl Into<DecorationGeometry>) -> Self {
        Self {
            decoration: decoration.into(),
            position: DecorationPosition::Background,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Paints the decoration in the foreground, over the sliver.
    #[must_use]
    pub fn foreground(mut self) -> Self {
        self.position = DecorationPosition::Foreground;
        self
    }

    /// Set the decorated sliver child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl DecoratedSliver {
    /// The decoration in the direction around the sliver.
    fn resolved(&self, ctx: &RenderObjectContext<'_>) -> BoxDecoration {
        let decoration = self.decoration.clone();
        decoration.resolve_with(|| Directionality::of_render_object(ctx))
    }
}

impl RenderView for DecoratedSliver {
    type Protocol = SliverProtocol;
    type RenderObject = RenderDecoratedSliver;

    fn create_render_object(&self, ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
        RenderDecoratedSliver::new(self.resolved(ctx)).with_position(self.position)
    }

    fn update_render_object(
        &self,
        ctx: &RenderObjectContext<'_>,
        render: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        render.set_decoration(self.resolved(ctx)) | render.set_position(self.position)
    }

    flui_view::single_child_view_children!();
}

flui_view::impl_render_view!(DecoratedSliver, site = site);
