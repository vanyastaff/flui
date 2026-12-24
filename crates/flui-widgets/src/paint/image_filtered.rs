//! [`ImageFiltered`]: filters the picture its child paints as one image.

use flui_foundation::CreationSite;
use flui_objects::RenderImageFiltered;
use flui_painting::{Alignment, AlignmentGeometry, paint::ImageFilter};
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, IntoView, RenderView, impl_render_view};

use crate::Directionality;

/// Filters the picture its child paints as one image: a blur, a morphology, a colour table, a
/// program, or a chain of them.
///
/// The filter's lengths are in this widget's units: a blur looks the same at every pixel ratio and
/// scales with its content. It spills past the child's box, up to the nearest clip. A new filter is
/// drawn without a paint of the child, except where a blur, a dilation or an erosion crosses a step
/// of its reach or the filter is of another kind, and a filter that changes no pixel
/// ([`ImageFilter::is_identity`]) costs no offscreen pass.
///
/// Layout and hit testing are the child's: a filter that moves pixels does not move the touch
/// target, for which [`Transform`](crate::Transform) is the widget. To filter what is *behind* the
/// child, use [`BackdropFilter`](crate::BackdropFilter).
///
/// ```
/// use flui_painting::paint::{FilterLength, ImageFilter};
/// use flui_widgets::{ImageFiltered, Text};
///
/// let spoiler_hidden = true;
/// let spoiler = ImageFiltered::new(ImageFilter::blur(FilterLength::new(6.0)))
///     .enabled(spoiler_hidden)
///     .child(Text::new("The butler did it"));
/// ```
#[derive(Clone, Debug)]
pub struct ImageFiltered {
    filter: ImageFilter,
    alignment: AlignmentGeometry,
    enabled: bool,
    child: Child,
    site: CreationSite,
}

impl ImageFiltered {
    /// Filters the child through `filter`.
    #[track_caller]
    pub fn new(filter: ImageFilter) -> Self {
        Self {
            filter,
            alignment: Alignment::TOP_LEFT.into(),
            enabled: true,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// The point of the child's box a transform stage of the filter is about; the top left by
    /// default. No other stage reads it.
    ///
    /// An [`Alignment`] is absolute, an
    /// [`AlignmentDirectional`](flui_painting::AlignmentDirectional) resolves against the ambient
    /// [`Directionality`].
    #[must_use]
    pub fn alignment(mut self, alignment: impl Into<AlignmentGeometry>) -> Self {
        self.alignment = alignment.into();
        self
    }

    /// Whether the filter applies. With `false` the child is painted as it is and no layer is
    /// pushed, and the child keeps its state either way.
    #[must_use]
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Set the child to filter.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl RenderView for ImageFiltered {
    type Protocol = BoxProtocol;
    type RenderObject = RenderImageFiltered;

    fn create_render_object(&self, ctx: &flui_view::RenderObjectContext<'_>) -> Self::RenderObject {
        RenderImageFiltered::new(self.filter.clone())
            .with_alignment(Directionality::resolve_alignment(ctx, self.alignment))
            .with_enabled(self.enabled)
    }

    fn update_render_object(
        &self,
        ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        render_object.set_filter(self.filter.clone())
            | render_object.set_alignment(Directionality::resolve_alignment(ctx, self.alignment))
            | render_object.set_enabled(self.enabled)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(ImageFiltered, site = site);
