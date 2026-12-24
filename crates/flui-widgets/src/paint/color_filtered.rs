//! [`ColorFiltered`]: recolours every pixel its child paints.

use flui_foundation::CreationSite;
use flui_objects::RenderColorFiltered;
use flui_painting::paint::ColorFilter;
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, IntoView, RenderView, impl_render_view};

/// Recolours every pixel its child paints, through one [`ColorFilter`]: a tint, a colour matrix, a
/// transfer curve.
///
/// The filter runs over the finished picture of the child, overlapping parts as one image. A new
/// filter is drawn without a paint of the child, so it animates at the cost of a layer update,
/// unless one of the two gives colour to transparent pixels and the other does not. A filter that
/// changes no pixel ([`ColorFilter::is_identity`]) costs no offscreen pass. Layout and
/// hit testing are the child's.
///
/// A filter that gives colour to transparent pixels (a [`ColorFilter::Mode`] with `SrcOver`) fills
/// the nearest clip, not the child's box.
///
/// ```
/// use flui_painting::paint::ColorFilter;
/// use flui_widgets::{ColorFiltered, Text};
///
/// let sold_out = ColorFiltered::new(ColorFilter::grayscale()).child(Text::new("Sold out"));
/// ```
#[derive(Clone, Debug)]
pub struct ColorFiltered {
    filter: ColorFilter,
    child: Child,
    site: CreationSite,
}

impl ColorFiltered {
    /// Recolours the child through `filter`.
    #[track_caller]
    pub fn new(filter: ColorFilter) -> Self {
        Self {
            filter,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Set the child to recolour.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl RenderView for ColorFiltered {
    type Protocol = BoxProtocol;
    type RenderObject = RenderColorFiltered;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderColorFiltered::new(self.filter)
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        render_object.set_filter(self.filter)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(ColorFiltered, site = site);
