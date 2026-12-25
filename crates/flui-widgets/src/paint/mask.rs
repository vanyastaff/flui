//! [`Mask`]: shows its child through the alpha of another widget.

use flui_foundation::CreationSite;
use flui_objects::RenderMask;
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, IntoView, RenderView, impl_render_view};

/// Shows its child through another widget: each pixel of the child is multiplied by the alpha the
/// mask has there. Text filled with a picture, an avatar cut by an icon, an edge that fades out.
///
/// Only the mask's alpha counts, not its colours. The mask is laid out at exactly the child's size,
/// and both are clipped to that box; a mask that draws nothing hides the child. The mask is neither
/// hit nor published to assistive technology, and the child is hit where it lies, shown or not.
///
/// Where the mask is a gradient or an image, a
/// [`RenderShaderMask`](flui_objects::RenderShaderMask) masks with its shader and draws one group,
/// where this draws two.
///
/// ```
/// use flui_painting::styling::Color;
/// use flui_widgets::{ColoredBox, Mask, Text};
///
/// let filled = Mask::new(Text::new("Sale")).child(ColoredBox::new(Color::RED));
/// ```
#[derive(Clone, Debug)]
pub struct Mask {
    shape: Child,
    child: Child,
    site: CreationSite,
}

impl Mask {
    /// Shows the child through the alpha of `mask`.
    #[track_caller]
    pub fn new(mask: impl IntoView) -> Self {
        Self {
            shape: Child::some(mask.into_view()),
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Set the child to show.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl RenderView for Mask {
    type Protocol = BoxProtocol;
    type RenderObject = RenderMask;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderMask::new()
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        flui_rendering::RenderUpdateImpact::NONE
    }

    /// A mask with no child to show mounts nothing.
    fn has_children(&self) -> bool {
        self.child.is_some()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&flui_view::BoxedView)) {
        if let (Some(child), Some(shape)) = (self.child.as_ref(), self.shape.as_ref()) {
            visitor(child);
            visitor(shape);
        }
    }
}

impl_render_view!(Mask, site = site);
