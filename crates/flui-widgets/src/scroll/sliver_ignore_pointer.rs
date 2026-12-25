//! [`SliverIgnorePointer`] — a sliver that makes its subtree invisible to
//! pointer events.

use flui_foundation::CreationSite;
use flui_objects::RenderIgnorePointer;
use flui_rendering::protocol::SliverProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

/// A sliver that, when `ignoring` is `true`, causes pointer events to pass
/// straight through to whatever is painted beneath it in the viewport.
///
/// Layout and paint are unconditional passthroughs; only hit-testing is
/// affected. When `ignoring` is `false` the child receives events normally.
///
/// Backed by `RenderIgnorePointer`. Lives inside a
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

impl ConfiguredView for SliverIgnorePointer {
    type Protocol = SliverProtocol;
    type Render = RenderIgnorePointer;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderIgnorePointer>,
    ) -> RenderIgnorePointer {
        RenderIgnorePointer::new(self.ignoring)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(SliverIgnorePointer, site = site);
