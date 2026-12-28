//! [`SliverOffstage`] — a sliver that hides its subtree without removing it
//! from layout.

use flui_foundation::CreationSite;
use flui_objects::RenderOffstage;
use flui_rendering::protocol::SliverProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, ViewExt, impl_render_view};

use crate::interaction::hidden_scope::HiddenScope;

/// A sliver that, when `offstage` is `true`, collapses its reported geometry to
/// zero, skips painting, and is unreachable by hit-testing — while still laying
/// out its child.
///
/// When `offstage` is `false` it behaves as a transparent single-child proxy.
///
/// Backed by `RenderOffstage`. Lives inside a
/// [`Viewport`](crate::Viewport).
///
/// **Note:** the box-protocol equivalent is [`Offstage`](crate::Offstage) from
/// the interaction module.
#[derive(Clone, Debug)]
pub struct SliverOffstage {
    offstage: bool,
    child: Child,
    site: CreationSite,
}

impl SliverOffstage {
    /// Create a sliver offstage widget with the given `offstage` flag.
    ///
    /// When `offstage = true` the child is hidden (zero geometry, no paint, no
    /// hit-testing). When `offstage = false` the child is fully visible.
    #[track_caller]
    pub fn new(offstage: bool) -> Self {
        Self {
            offstage,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Convenience: create a hidden sliver (`offstage = true`).
    #[track_caller]
    pub fn hidden() -> Self {
        Self::new(true)
    }

    /// Convenience: create a visible sliver (`offstage = false`).
    #[track_caller]
    pub fn visible() -> Self {
        Self::new(false)
    }

    /// Set the sliver child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(HiddenScope::new(self.offstage, child.into_view().boxed()));
        self
    }
}

impl ConfiguredView for SliverOffstage {
    type Protocol = SliverProtocol;
    type Render = RenderOffstage;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderOffstage>,
    ) -> RenderOffstage {
        RenderOffstage::new(self.offstage)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(SliverOffstage, site = site);
