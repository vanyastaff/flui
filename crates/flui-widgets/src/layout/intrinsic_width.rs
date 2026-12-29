//! [`IntrinsicWidth`] — sizes child to its maximum intrinsic width.

use flui_foundation::CreationSite;
use flui_objects::RenderIntrinsicWidth;
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

/// Sizes its child to the child's maximum intrinsic width.
///
/// Useful when a widget should be exactly as wide as its natural content
/// rather than merely constrained by it.  The optional `step_width` and
/// `step_height` parameters round values up to a size grid, reducing relayout
/// churn in dynamic lists where adjacent items should snap to a common width.
///
/// Backed by [`RenderIntrinsicWidth`].
#[derive(Clone, Debug)]
pub struct IntrinsicWidth {
    /// Optional column-width quantum; intrinsic width is rounded up to the
    /// nearest multiple.
    step_width: Option<f64>,
    /// Optional row-height quantum; the height the child has a use for is rounded
    /// up to the nearest multiple.
    step_height: Option<f64>,
    child: Child,
    site: CreationSite,
}

impl IntrinsicWidth {
    /// Creates the widget with no step snapping.
    #[track_caller]
    pub fn new() -> Self {
        Self {
            step_width: None,
            step_height: None,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Sets the column-width quantum (rounds intrinsic width up to a multiple).
    #[must_use]
    pub fn step_width(mut self, step_width: f64) -> Self {
        self.step_width = Some(step_width);
        self
    }

    /// Gives the child the height it has a use for, rounded up to a multiple of `step_height`.
    #[must_use]
    pub fn step_height(mut self, step_height: f64) -> Self {
        self.step_height = Some(step_height);
        self
    }

    /// Sets the child view.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl Default for IntrinsicWidth {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl ConfiguredView for IntrinsicWidth {
    type Protocol = BoxProtocol;
    type Render = RenderIntrinsicWidth;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderIntrinsicWidth>,
    ) -> RenderIntrinsicWidth {
        RenderIntrinsicWidth::new(self.step_width, self.step_height)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(IntrinsicWidth, site = site);
