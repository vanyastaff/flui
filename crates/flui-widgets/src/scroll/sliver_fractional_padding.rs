//! [`SliverFractionalPadding`] pads a sliver at both main-axis ends by a
//! fraction of the viewport's main-axis extent.

use flui_foundation::CreationSite;
use flui_objects::{RenderSliverFractionalPadding, SliverPaddingFractionError};
use flui_rendering::protocol::SliverProtocol;
use flui_view::{Child, IntoView, RenderView, impl_render_view};

/// Pads a **sliver** child at both main-axis ends by a fraction of the
/// viewport's main-axis extent, inside a [`Viewport`](crate::Viewport).
///
/// The inset is computed in layout, so a resized viewport pads by its new
/// extent with no rebuild. [`PageView`](crate::PageView) pads its pages with
/// it to centre its first and last page.
#[derive(Clone, Debug)]
pub struct SliverFractionalPadding {
    fraction: f64,
    child: Child,
    site: CreationSite,
}

impl SliverFractionalPadding {
    /// Pad by `fraction` of the viewport's main-axis extent at each end.
    ///
    /// # Errors
    ///
    /// A fraction that is negative or not finite.
    #[track_caller]
    pub fn try_new(fraction: f64) -> Result<Self, SliverPaddingFractionError> {
        let fraction = RenderSliverFractionalPadding::try_new(fraction)?.fraction();
        Ok(Self {
            fraction,
            child: Child::empty(),
            site: CreationSite::here(),
        })
    }

    /// Set the padded sliver child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl RenderView for SliverFractionalPadding {
    type Protocol = SliverProtocol;
    type RenderObject = RenderSliverFractionalPadding;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderSliverFractionalPadding::try_new(self.fraction)
            .expect("BUG: try_new validated the fraction")
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        render_object
            .set_fraction(self.fraction)
            .expect("BUG: try_new validated the fraction")
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(SliverFractionalPadding, site = site);
