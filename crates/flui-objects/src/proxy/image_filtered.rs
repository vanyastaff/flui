//! [`RenderImageFiltered`]: filters the picture its child paints as one image.

use std::sync::Arc;

use flui_foundation::Single;
use flui_foundation::geometry::Size;
use flui_painting::{Alignment, paint::ImageFilter};
use flui_rendering::{
    RenderUpdateImpact,
    parent_data::BoxParentData,
    traits::{PaintEffects, PaintFilter, RenderBox},
};

/// A render object that filters the picture its child paints as one image: a blur, a morphology, a
/// colour table, a program, or a chain of them.
///
/// The filter is a paint effect of the node (ADR-0447 §1): a new filter reaches the frame as a
/// layer update and the child is not painted again, except where the two do not reach alike: a
/// blur, a dilation or an erosion on another step of its reach
/// ([`ReachStep`](flui_painting::paint::ReachStep)), or a filter of another kind. Its lengths are
/// in this node's units, so a blur scales with its content.
/// Layout and hit testing are the child's: a filter that moves pixels does not move the touch
/// target.
///
/// A blur spills past the child's box up to the nearest clip. For the frosted pane that filters what
/// is *behind* the child, use [`RenderBackdropFilter`](super::RenderBackdropFilter).
///
/// ```
/// use flui_objects::RenderImageFiltered;
/// use flui_painting::paint::{FilterLength, ImageFilter};
///
/// let mut blurred = RenderImageFiltered::new(ImageFilter::blur(FilterLength::new(4.0)));
/// assert!(blurred.enabled());
/// assert!(blurred.set_enabled(false).needs_paint());
/// ```
#[derive(Debug, Clone)]
pub struct RenderImageFiltered {
    /// Shared with the layer the scene holds.
    filter: Arc<ImageFilter>,
    alignment: Alignment,
    enabled: bool,
    has_child: bool,
}

impl RenderImageFiltered {
    /// Filters the child through `filter`, its transform stages stated about the box's top left.
    #[must_use]
    pub fn new(filter: ImageFilter) -> Self {
        Self {
            filter: Arc::new(filter),
            alignment: Alignment::TOP_LEFT,
            enabled: true,
            has_child: false,
        }
    }

    /// Builder: states the filter's transform stages about this point of the box.
    #[must_use]
    pub fn with_alignment(mut self, alignment: Alignment) -> Self {
        self.alignment = alignment;
        self
    }

    /// Builder: whether the filter applies.
    #[must_use]
    pub fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// The filter.
    #[inline]
    #[must_use]
    pub fn filter(&self) -> &ImageFilter {
        &self.filter
    }

    /// The point of the box the filter's transform stages are about.
    #[inline]
    #[must_use]
    pub fn alignment(&self) -> Alignment {
        self.alignment
    }

    /// Whether the filter applies.
    #[inline]
    #[must_use]
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Replaces the filter. The child is not painted for it where both filters reach alike, as the two
    /// of a blur that stays on a step do.
    pub fn set_filter(&mut self, filter: ImageFilter) -> RenderUpdateImpact {
        if *self.filter == filter {
            return RenderUpdateImpact::NONE;
        }
        self.filter = Arc::new(filter);
        self.value_impact()
    }

    /// Replaces the point of the box the filter's transform stages are about.
    pub fn set_alignment(&mut self, alignment: Alignment) -> RenderUpdateImpact {
        if self.alignment == alignment {
            return RenderUpdateImpact::NONE;
        }
        self.alignment = alignment;
        self.value_impact()
    }

    /// Turns the filter on or off. A node whose filter is off pushes no layer.
    pub fn set_enabled(&mut self, enabled: bool) -> RenderUpdateImpact {
        if self.enabled == enabled {
            return RenderUpdateImpact::NONE;
        }
        self.enabled = enabled;
        RenderUpdateImpact::PAINT
    }

    /// What another value of a stated filter asks for: nothing while the filter is off.
    fn value_impact(&self) -> RenderUpdateImpact {
        if self.enabled {
            RenderUpdateImpact::COMPOSITED_LAYER_UPDATE
        } else {
            RenderUpdateImpact::NONE
        }
    }

    fn states_filter(&self) -> bool {
        self.enabled && self.has_child
    }
}

impl flui_foundation::inspect::Inspect for RenderImageFiltered {
    fn kind(&self) -> &'static str {
        "RenderImageFiltered"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        use flui_foundation::inspect::{Untyped, Value};
        #[expect(
            deprecated,
            reason = "ImageFilter is a composite of blur, matrix and compose variants with no typed value"
        )]
        out.value("filter", Value::Debug(Untyped::new(&self.filter)));
        out.field("alignment", &self.alignment)
            .default(&Alignment::TOP_LEFT);
        out.field("enabled", &self.enabled).default(&true);
    }
}

impl RenderBox for RenderImageFiltered {
    type Arity = Single;
    type ParentData = BoxParentData;

    flui_rendering::forward_single_child_box_layout!();

    flui_rendering::forward_single_child_box_queries!();

    flui_rendering::forward_single_child_box_hit_test!();

    /// The pivot is a point of the box, so it follows the size and never the place the node is
    /// painted at.
    fn paint_effects(&self, size: Size) -> PaintEffects {
        if !self.states_filter() {
            return PaintEffects::NONE;
        }
        let pivot = self.alignment.along_size(size);
        PaintEffects::NONE.with_filter(PaintFilter::image(Arc::clone(&self.filter)).about(pivot))
    }
}
