//! `ExcludeSemantics`: drops descendant semantics while keeping layout, paint and hit testing.

use flui_foundation::CreationSite;
use flui_objects::RenderExcludeSemantics;
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

/// Drops descendant semantics while keeping layout, paint, and hit testing.
#[derive(Clone, Debug)]
pub struct ExcludeSemantics {
    excluding: bool,
    child: Child,
    site: CreationSite,
}

impl Default for ExcludeSemantics {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl ExcludeSemantics {
    /// Creates an exclude-semantics widget.
    #[track_caller]
    pub fn new() -> Self {
        Self {
            excluding: true,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Set whether descendants are excluded from semantics.
    #[must_use]
    pub fn excluding(mut self, excluding: bool) -> Self {
        self.excluding = excluding;
        self
    }

    /// Set the child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl ConfiguredView for ExcludeSemantics {
    type Protocol = BoxProtocol;
    type Render = RenderExcludeSemantics;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderExcludeSemantics>,
    ) -> RenderExcludeSemantics {
        RenderExcludeSemantics::new(self.excluding)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(ExcludeSemantics, site = site);
