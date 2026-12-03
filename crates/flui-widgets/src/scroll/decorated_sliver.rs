//! [`DecoratedSliver`]: paints a [`BoxDecoration`] behind or in front of a sliver, over
//! everything the sliver can paint.

use flui_objects::{DecorationPosition, RenderDecoratedSliver};
use flui_painting::styling::BoxDecoration;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::protocol::SliverProtocol;
use flui_view::{BoxedView, IntoView, RenderView, ViewExt};

/// Paints a [`BoxDecoration`] (colour, gradient, border, shadow, image) behind a **sliver**
/// child, over everything the sliver can paint, scrolled off or not.
///
/// The decoration scrolls with the content and covers items a lazy list has not built, so its
/// rounded corners and border sit at the sliver's real start and end rather than at the edge of
/// the viewport. Around a pinned header it follows the header. Use
/// [`DecoratedSliver::foreground`] to paint it over the sliver. A shadow that reaches past the
/// scroll view is cut by the scroll view's clip while the content overflows it; set the scroll
/// view's `clip_behavior` to `Clip::None` to show it.
#[derive(Clone, Debug)]
pub struct DecoratedSliver {
    decoration: BoxDecoration,
    position: DecorationPosition,
    sliver: BoxedView,
}

impl DecoratedSliver {
    /// Paints `decoration` behind `sliver`.
    pub fn new(decoration: BoxDecoration, sliver: impl IntoView) -> Self {
        Self {
            decoration,
            position: DecorationPosition::Background,
            sliver: sliver.into_view().boxed(),
        }
    }

    /// Paints the decoration in the foreground, over the sliver.
    #[must_use]
    pub fn foreground(mut self) -> Self {
        self.position = DecorationPosition::Foreground;
        self
    }
}

impl RenderView for DecoratedSliver {
    type Protocol = SliverProtocol;
    type RenderObject = RenderDecoratedSliver;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderDecoratedSliver::new(self.decoration.clone()).with_position(self.position)
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        render: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        render.set_decoration(self.decoration.clone()) | render.set_position(self.position)
    }

    fn has_children(&self) -> bool {
        true
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        visitor(&self.sliver);
    }
}

flui_view::impl_render_view!(DecoratedSliver);
