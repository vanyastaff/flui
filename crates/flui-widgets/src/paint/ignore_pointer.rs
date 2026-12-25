//! [`IgnorePointer`] — makes its subtree invisible to hit-testing.

use flui_foundation::CreationSite;
use flui_objects::RenderIgnorePointer;
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

/// During hit-testing, makes its child (and subtree) invisible to pointer
/// events while still laying it out and painting it.
///
/// `ignoring` defaults to `true`.
#[derive(Clone, Debug)]
pub struct IgnorePointer {
    ignoring: bool,
    child: Child,
    site: CreationSite,
}

impl Default for IgnorePointer {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl IgnorePointer {
    /// Create an `IgnorePointer` that ignores pointer events (`ignoring = true`).
    #[track_caller]
    pub fn new() -> Self {
        Self {
            ignoring: true,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Set whether pointer events are ignored.
    #[must_use]
    pub fn ignoring(mut self, ignoring: bool) -> Self {
        self.ignoring = ignoring;
        self
    }

    /// Set the child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl ConfiguredView for IgnorePointer {
    type Protocol = BoxProtocol;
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

impl_render_view!(IgnorePointer, site = site);
