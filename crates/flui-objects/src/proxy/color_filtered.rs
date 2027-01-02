//! [`RenderColorFiltered`]: recolours every pixel its child paints.

use std::sync::Arc;

use flui_foundation::inspect::{DebugField, Fields, Inspect, Value};
use flui_painting::paint::ColorFilter;
use flui_rendering::{
    layout::{Hooks, Render, RenderConfig, Through},
    traits::{PaintEffects, PaintFilter},
};

/// A render object that recolours every pixel its child paints, through one [`ColorFilter`].
///
/// The filter runs once over the finished picture of the child, so overlapping children are
/// recoloured as one image. It is a paint effect of the node (ADR-0447 §1): a new filter reaches
/// the frame as a layer update, and the child is painted again only when one of the two filters
/// gives colour to transparent pixels ([`ColorFilter::modifies_transparent_black`]) and the other
/// does not. Layout and hit testing are the child's.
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
#[derive(Debug, RenderConfig)]
pub struct RenderColorFiltered {
    /// Shared with the layer the scene holds.
    #[affects(layer)]
    filter: Arc<ColorFilter>,
}

impl RenderColorFiltered {
    /// Recolours the child through `filter`.
    #[must_use]
    pub fn new(filter: ColorFilter) -> Self {
        Self {
            filter: Arc::new(filter),
        }
    }

    /// Recolours the child through `filter`, which is held once with an equal one of `shown`: an
    /// update that keeps the filter allocates nothing.
    #[must_use]
    pub fn updating(shown: Option<&Self>, filter: &ColorFilter) -> Self {
        match shown {
            Some(shown) if *shown.filter == *filter => Self {
                filter: Arc::clone(&shown.filter),
            },
            _ => Self::new(*filter),
        }
    }

    /// The filter.
    #[inline]
    #[must_use]
    pub fn filter(&self) -> &ColorFilter {
        &self.filter
    }
}

impl Inspect for RenderColorFiltered {
    fn kind(&self) -> &'static str {
        "RenderColorFiltered"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        #[expect(
            deprecated,
            reason = "ColorFilter is a choice of a mode, a matrix and two transfer curves with no typed value"
        )]
        out.value("filter", Value::Debug(DebugField::new(&self.filter)));
    }
}

impl Render for RenderColorFiltered {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.effects(|shown| {
        PaintEffects::NONE.with_filter(PaintFilter::color(Arc::clone(&shown.node.filter)))
    });
}
