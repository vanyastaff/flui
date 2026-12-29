//! [`AspectRatio`] — sizes its child to a given width:height ratio.

use flui_foundation::CreationSite;
use flui_objects::{AspectRatioFactor, RenderAspectRatio};
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

/// Sizes its child to a given `width / height` aspect ratio, fitting within the
/// incoming constraints.
///
/// Backed by `RenderAspectRatio`. The ratio must be finite and `> 0` (debug-asserted in the render object).
#[derive(Clone, Debug)]
pub struct AspectRatio {
    ratio: f64,
    child: Child,
    site: CreationSite,
}

impl AspectRatio {
    /// Create an `AspectRatio` enforcing `aspect_ratio` (= width / height).
    #[track_caller]
    pub fn new(aspect_ratio: f64) -> Self {
        Self {
            ratio: aspect_ratio,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Set the child to size by the ratio.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl ConfiguredView for AspectRatio {
    type Protocol = BoxProtocol;
    type Render = RenderAspectRatio;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderAspectRatio>,
    ) -> RenderAspectRatio {
        RenderAspectRatio::new(AspectRatioFactor::new_unchecked(self.ratio))
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(AspectRatio, site = site);
