//! Cross-axis sliver limits through the normal sliver protocol.

use flui_foundation::CreationSite;
use flui_objects::{RenderSliverConstrainedCrossAxis, SliverCrossAxisExtentError};
use flui_rendering::protocol::SliverProtocol;
use flui_view::{BoxedView, IntoView, ViewExt};

/// Limits cross-axis size while retaining the child's scrolling protocol.
#[derive(Clone, Debug)]
pub struct SliverConstrainedCrossAxis {
    configuration: RenderSliverConstrainedCrossAxis,
    child: BoxedView,
    site: CreationSite,
}

impl SliverConstrainedCrossAxis {
    /// Creates a limit without shifting the child's local origin.
    ///
    /// # Errors
    /// Refuses negative or nonfinite limits.
    #[track_caller]
    pub fn try_new(
        max_extent: f64,
        child: impl IntoView,
    ) -> Result<Self, SliverCrossAxisExtentError> {
        Ok(Self {
            configuration: RenderSliverConstrainedCrossAxis::try_new(max_extent)?,
            child: child.into_view().boxed(),
            site: CreationSite::here(),
        })
    }
}

impl flui_view::RenderView for SliverConstrainedCrossAxis {
    type Protocol = SliverProtocol;
    type RenderObject = RenderSliverConstrainedCrossAxis;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        self.configuration.clone()
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        render: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        render
            .set_max_extent(self.configuration.max_extent())
            .expect("BUG: widget configuration contains a validated cross-axis limit")
    }

    fn has_children(&self) -> bool {
        true
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        visitor(&self.child);
    }
}

flui_view::impl_render_view!(SliverConstrainedCrossAxis, site = site);
