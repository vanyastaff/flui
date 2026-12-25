//! [`SliverOffstage`] — a sliver that hides its subtree without removing it
//! from layout.

use flui_foundation::CreationSite;
use flui_objects::RenderSliverOffstage;
use flui_rendering::protocol::SliverProtocol;
use flui_view::{Child, IntoView, RenderView, ViewExt, impl_render_view};

use crate::interaction::hidden_scope::HiddenScope;

/// A sliver that, when `offstage` is `true`, collapses its reported geometry to
/// zero, skips painting, and is unreachable by hit-testing — while still laying
/// out its child.
///
/// When `offstage` is `false` it behaves as a transparent single-child proxy.
///
/// Backed by `RenderSliverOffstage`. Lives inside a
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

impl RenderView for SliverOffstage {
    type Protocol = SliverProtocol;
    type RenderObject = RenderSliverOffstage;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderSliverOffstage::new(self.offstage)
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        let mut impact = flui_rendering::RenderUpdateImpact::NONE;
        impact |= render_object.set_offstage(self.offstage);
        impact
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(SliverOffstage, site = site);
