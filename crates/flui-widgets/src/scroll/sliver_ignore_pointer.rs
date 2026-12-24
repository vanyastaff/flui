//! [`SliverIgnorePointer`] — a sliver that makes its subtree invisible to
//! pointer events.

use flui_foundation::CreationSite;
use flui_objects::RenderSliverIgnorePointer;
use flui_rendering::protocol::SliverProtocol;
use flui_view::{Child, IntoView, RenderView, impl_render_view};

/// A sliver that, when `ignoring` is `true`, causes pointer events to pass
/// straight through to whatever is painted beneath it in the viewport.
///
/// Layout and paint are unconditional passthroughs; only hit-testing is
/// affected. When `ignoring` is `false` the child receives events normally.
///
/// Backed by `RenderSliverIgnorePointer`. Lives inside a
/// [`Viewport`](crate::Viewport).
///
/// **Note:** the box-protocol equivalent is
/// [`IgnorePointer`](crate::IgnorePointer) from the interaction module.
#[derive(Clone, Debug)]
pub struct SliverIgnorePointer {
    ignoring: bool,
    child: Child,
    site: CreationSite,
}

impl SliverIgnorePointer {
    /// Create a sliver that conditionally ignores pointer events.
    ///
    /// When `ignoring = true` all pointer events pass through this sliver.
    /// When `ignoring = false` the child receives events normally.
    #[track_caller]
    pub fn new(ignoring: bool) -> Self {
        Self {
            ignoring,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Set the sliver child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl RenderView for SliverIgnorePointer {
    type Protocol = SliverProtocol;
    type RenderObject = RenderSliverIgnorePointer;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderSliverIgnorePointer::new(self.ignoring)
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        let mut impact = flui_rendering::RenderUpdateImpact::NONE;
        impact |= render_object.set_ignoring(self.ignoring);
        impact
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(SliverIgnorePointer, site = site);
