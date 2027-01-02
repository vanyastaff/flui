//! [`RenderImageFiltered`]: filters the picture its child paints as one image.

use std::sync::Arc;

use flui_foundation::inspect::{DebugField, Fields, Inspect, Value};
use flui_painting::{Alignment, paint::ImageFilter};
use flui_rendering::{
    RenderUpdateImpact,
    layout::{Hooks, Render, RenderConfig, Through},
    traits::{PaintEffects, PaintFilter},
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
/// use flui_rendering::layout::Mounted;
///
/// let blurred = || RenderImageFiltered::new(ImageFilter::blur(FilterLength::new(4.0)));
/// let mut node = Mounted::new(blurred());
/// assert!(node.configuration().enabled());
/// assert!(node.update(&mut blurred().with_enabled(false)).needs_paint());
/// ```
#[derive(Debug, RenderConfig)]
pub struct RenderImageFiltered {
    #[affects(by = FilterState::change)]
    filter_state: FilterState,
}

/// The filter and whether it applies. The two decide together what a change of either marks: the
/// value of a filter that is off shows nowhere.
#[derive(Debug)]
struct FilterState {
    /// Shared with the layer the scene holds.
    filter: Arc<ImageFilter>,
    alignment: Alignment,
    enabled: bool,
}

impl FilterState {
    /// What going from `shown` to `next` marks: first the filter and its pivot go there, then
    /// the flag, with which the layer comes or goes.
    fn change(shown: &Self, next: &Self) -> RenderUpdateImpact {
        let mut impact = RenderUpdateImpact::NONE;
        let same_layer = shown.filter == next.filter && shown.alignment == next.alignment;
        if shown.enabled && !same_layer {
            impact |= RenderUpdateImpact::COMPOSITED_LAYER_UPDATE;
        }
        if shown.enabled != next.enabled {
            impact |= RenderUpdateImpact::PAINT;
        }
        impact
    }
}

impl RenderImageFiltered {
    /// Filters the child through `filter`, its transform stages stated about the box's top left.
    #[must_use]
    pub fn new(filter: ImageFilter) -> Self {
        Self::sharing(Arc::new(filter))
    }

    /// Filters the child through `filter`, which is held once with an equal one of `shown`: an
    /// update that keeps the filter clones and allocates nothing.
    #[must_use]
    pub fn updating(shown: Option<&Self>, filter: &ImageFilter) -> Self {
        match shown {
            Some(shown) if shown.filter() == filter => {
                Self::sharing(Arc::clone(&shown.filter_state.filter))
            }
            _ => Self::new(filter.clone()),
        }
    }

    const fn sharing(filter: Arc<ImageFilter>) -> Self {
        Self {
            filter_state: FilterState {
                filter,
                alignment: Alignment::TOP_LEFT,
                enabled: true,
            },
        }
    }

    /// States the filter's transform stages about this point of the box.
    #[must_use]
    pub const fn with_alignment(mut self, alignment: Alignment) -> Self {
        self.filter_state.alignment = alignment;
        self
    }

    /// Whether the filter applies. A node whose filter is off pushes no layer.
    #[must_use]
    pub const fn with_enabled(mut self, enabled: bool) -> Self {
        self.filter_state.enabled = enabled;
        self
    }

    /// The filter.
    #[inline]
    #[must_use]
    pub fn filter(&self) -> &ImageFilter {
        &self.filter_state.filter
    }

    /// The point of the box the filter's transform stages are about.
    #[inline]
    #[must_use]
    pub const fn alignment(&self) -> Alignment {
        self.filter_state.alignment
    }

    /// Whether the filter applies.
    #[inline]
    #[must_use]
    pub const fn enabled(&self) -> bool {
        self.filter_state.enabled
    }
}

impl Inspect for RenderImageFiltered {
    fn kind(&self) -> &'static str {
        "RenderImageFiltered"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        #[expect(
            deprecated,
            reason = "ImageFilter is a composite of blur, matrix and compose variants with no typed value"
        )]
        out.value(
            "filter",
            Value::Debug(DebugField::new(&self.filter_state.filter)),
        );
        out.field("alignment", &self.filter_state.alignment)
            .default(&Alignment::TOP_LEFT);
        out.field("enabled", &self.filter_state.enabled)
            .default(&true);
    }
}

impl Render for RenderImageFiltered {
    type Children = Through;

    /// The pivot is a point of the box, so it follows the size and never the place the node is
    /// painted at.
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.effects(|shown| {
        let filter_state = &shown.node.filter_state;
        if !filter_state.enabled {
            return PaintEffects::NONE;
        }
        let pivot = filter_state.alignment.along_size(shown.size);
        PaintEffects::NONE
            .with_filter(PaintFilter::image(Arc::clone(&filter_state.filter)).about(pivot))
    });
}
