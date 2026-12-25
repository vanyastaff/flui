//! [`RenderColorFiltered`]: recolours every pixel its child paints.

use std::sync::Arc;

use flui_foundation::Single;
use flui_foundation::geometry::Size;
use flui_painting::paint::ColorFilter;
use flui_rendering::{
    RenderUpdateImpact,
    parent_data::BoxParentData,
    traits::{PaintEffects, PaintFilter, RenderBox},
};

/// A render object that recolours every pixel its child paints, through one [`ColorFilter`].
///
/// The filter runs once over the finished picture of the child, so overlapping children are
/// recoloured as one image. It is a paint effect of the node (ADR-0447 §1): a new filter reaches
/// the frame as a layer update, and the child is painted again only when one of the two filters
/// gives colour to transparent pixels and the other does not. Layout and hit testing are the
/// child's.
///
/// A filter that gives colour to transparent pixels (a [`ColorFilter::Mode`] with `SrcOver`) fills
/// the clip in force around this node, not the child's box.
///
/// ```
/// use flui_objects::RenderColorFiltered;
/// use flui_painting::paint::{BlendMode, ColorFilter};
/// use flui_painting::styling::Color;
///
/// let tint = ColorFilter::mode(Color::BLUE, BlendMode::SrcIn);
/// assert_eq!(RenderColorFiltered::new(tint).filter(), &tint);
/// ```
#[derive(Debug, Clone)]
pub struct RenderColorFiltered {
    /// Shared with the layer the scene holds.
    filter: Arc<ColorFilter>,
    has_child: bool,
}

impl RenderColorFiltered {
    /// Recolours the child through `filter`.
    #[must_use]
    pub fn new(filter: ColorFilter) -> Self {
        Self {
            filter: Arc::new(filter),
            has_child: false,
        }
    }

    /// The filter.
    #[inline]
    #[must_use]
    pub fn filter(&self) -> &ColorFilter {
        &self.filter
    }

    /// Replaces the filter. The child is painted for it only when one of the two gives colour to
    /// transparent pixels ([`ColorFilter::modifies_transparent_black`]) and the other does not.
    pub fn set_filter(&mut self, filter: ColorFilter) -> RenderUpdateImpact {
        if *self.filter == filter {
            return RenderUpdateImpact::NONE;
        }
        self.filter = Arc::new(filter);
        RenderUpdateImpact::COMPOSITED_LAYER_UPDATE
    }
}

impl flui_foundation::inspect::Inspect for RenderColorFiltered {
    fn kind(&self) -> &'static str {
        "RenderColorFiltered"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        use flui_foundation::inspect::{Untyped, Value};
        #[expect(
            deprecated,
            reason = "ColorFilter is a choice of a mode, a matrix and two transfer curves with no typed value"
        )]
        out.value("filter", Value::Debug(Untyped::new(&self.filter)));
    }
}

impl RenderBox for RenderColorFiltered {
    type Arity = Single;
    type ParentData = BoxParentData;

    flui_rendering::forward_single_child_box_layout!();

    flui_rendering::forward_single_child_box_queries!();

    flui_rendering::forward_single_child_box_hit_test!();

    /// A node with no child states no filter: one that colours transparent pixels would fill the
    /// clip with nothing under it.
    fn paint_effects(&self, _size: Size) -> PaintEffects {
        if self.has_child {
            PaintEffects::NONE.with_filter(PaintFilter::color(Arc::clone(&self.filter)))
        } else {
            PaintEffects::NONE
        }
    }
}
