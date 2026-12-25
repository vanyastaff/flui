//! [`DecoratedBox`] — paints a [`BoxDecoration`] around its child.

use flui_foundation::CreationSite;
use flui_objects::{DecorationPosition, RenderDecoratedBox};
use flui_painting::styling::BoxDecoration;
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

/// Paints a [`BoxDecoration`] (color, border, gradient, shadow, …) before or
/// after painting its child.
///
/// The decoration is painted in the background by default
/// (behind the child); use [`DecoratedBox::foreground`] to paint over the child.
#[derive(Clone, Debug)]
pub struct DecoratedBox {
    decoration: BoxDecoration,
    position: DecorationPosition,
    child: Child,
    site: CreationSite,
}

impl DecoratedBox {
    /// Paint `decoration` behind the child (the common case).
    #[track_caller]
    pub fn new(decoration: BoxDecoration) -> Self {
        Self {
            decoration,
            position: DecorationPosition::Background,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Paint the decoration in the foreground, over the child.
    #[must_use]
    pub fn foreground(mut self) -> Self {
        self.position = DecorationPosition::Foreground;
        self
    }

    /// Set the decorated child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl ConfiguredView for DecoratedBox {
    type Protocol = BoxProtocol;
    type Render = RenderDecoratedBox;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderDecoratedBox>,
    ) -> RenderDecoratedBox {
        RenderDecoratedBox::new(self.decoration.clone()).with_position(self.position)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(DecoratedBox, site = site);
