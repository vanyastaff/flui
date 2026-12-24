//! [`SliverPadding`] — insets a sliver child within a scroll viewport.

use flui_foundation::CreationSite;
use flui_foundation::geometry::EdgeInsets;
use flui_objects::RenderSliverPadding;
use flui_rendering::protocol::SliverProtocol;
use flui_view::{Child, IntoView, RenderView, impl_render_view};

/// Applies padding around a **sliver** child inside a
/// [`Viewport`](crate::Viewport).
///
/// Its child is itself a sliver (e.g. a
/// [`SliverFixedExtentList`](crate::SliverFixedExtentList)).
#[derive(Clone, Debug)]
pub struct SliverPadding {
    padding: EdgeInsets,
    child: Child,
    site: CreationSite,
}

impl SliverPadding {
    /// Pad a sliver child by explicit [`EdgeInsets`].
    #[track_caller]
    pub fn new(padding: EdgeInsets) -> Self {
        Self {
            padding,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Uniform padding on all four sides.
    #[track_caller]
    pub fn all(value: f64) -> Self {
        Self::new(EdgeInsets::all(value))
    }

    /// Set the padded sliver child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl RenderView for SliverPadding {
    type Protocol = SliverProtocol;
    type RenderObject = RenderSliverPadding;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderSliverPadding::new(self.padding)
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        let mut impact = flui_rendering::RenderUpdateImpact::NONE;
        impact |= render_object.set_padding(self.padding);
        impact
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(SliverPadding, site = site);
