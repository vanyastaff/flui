//! [`SliverToBoxAdapter`] — adapts a single box-protocol child into a sliver so
//! it can sit inside a [`Viewport`](crate::Viewport).

use flui_foundation::CreationSite;
use flui_objects::RenderSliverToBoxAdapter;
use flui_rendering::protocol::SliverProtocol;
use flui_view::{Child, IntoView, RenderView, impl_render_view};

/// Wraps a single box (non-sliver) child as a sliver, so an ordinary widget can
/// be placed inside a scrolling [`Viewport`](crate::Viewport).
///
/// The box child is laid out with an unbounded main
/// axis and its main-axis size becomes the sliver's scroll extent.
#[derive(Clone, Debug)]
pub struct SliverToBoxAdapter {
    child: Child,
    site: CreationSite,
}

impl Default for SliverToBoxAdapter {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl SliverToBoxAdapter {
    /// Create an adapter with no child yet.
    #[track_caller]
    pub fn new() -> Self {
        Self {
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Set the box child to adapt into a sliver.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl RenderView for SliverToBoxAdapter {
    type Protocol = SliverProtocol;
    type RenderObject = RenderSliverToBoxAdapter;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderSliverToBoxAdapter::new()
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        // The adapter carries no configuration — nothing to update.
        flui_rendering::RenderUpdateImpact::NONE
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(SliverToBoxAdapter, site = site);
