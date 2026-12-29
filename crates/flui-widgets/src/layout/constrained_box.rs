//! [`ConstrainedBox`] — imposes additional constraints on its child.

use flui_foundation::CreationSite;
use flui_objects::RenderConstrainedBox;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

/// Imposes additional [`BoxConstraints`] on its child.
///
/// Backed by `RenderConstrainedBox`. The additional constraints are *enforced against*
/// (intersected with) the constraints this box receives from its parent.
#[derive(Clone, Debug)]
pub struct ConstrainedBox {
    constraints: BoxConstraints,
    child: Child,
    site: CreationSite,
}

impl ConstrainedBox {
    /// Create a `ConstrainedBox` with the given additional constraints.
    #[track_caller]
    pub fn new(constraints: BoxConstraints) -> Self {
        Self {
            constraints,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Set the constrained child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl ConfiguredView for ConstrainedBox {
    type Protocol = BoxProtocol;
    type Render = RenderConstrainedBox;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderConstrainedBox>,
    ) -> RenderConstrainedBox {
        RenderConstrainedBox::new(self.constraints)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(ConstrainedBox, site = site);
