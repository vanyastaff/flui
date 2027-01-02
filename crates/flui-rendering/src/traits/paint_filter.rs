//! A filter over everything a node paints, as one of its paint effects (ADR-0447 §1).

use std::borrow::Cow;
use std::sync::Arc;

use flui_foundation::geometry::Offset;
use flui_layer::{ColorFilterLayer, EffectLayer, ImageFilterLayer, LayerFilter};
use flui_painting::paint::ColorFilter;

/// A filter over everything a node paints, its children included, stated in the node's own space.
///
/// The filter is shared all the way to the scene, which the render thread reads: a render object
/// keeps the `Arc` it was given, hands a clone of it to each
/// [`paint_effects`](super::RenderObject::paint_effects), and the layer built from that holds
/// another. A frame that moves only the other effects of the node, or none, copies no filter.
///
/// ```
/// use std::sync::Arc;
///
/// use flui_painting::paint::{FilterLength, ImageFilter};
/// use flui_rendering::traits::{PaintEffects, PaintFilter};
///
/// let blur = Arc::new(ImageFilter::blur(FilterLength::new(4.0)));
/// let effects = PaintEffects::NONE.with_filter(PaintFilter::image(Arc::clone(&blur)));
/// assert_eq!(effects.filter, Some(PaintFilter::image(blur)));
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct PaintFilter {
    filter: Filter,
    pivot: Offset,
}

#[derive(Debug, Clone, PartialEq)]
enum Filter {
    Color(Arc<ColorFilter>),
    Image(LayerFilter),
}

impl PaintFilter {
    /// Recolours each pixel.
    #[must_use]
    pub fn color(filter: impl Into<Arc<ColorFilter>>) -> Self {
        Self {
            filter: Filter::Color(filter.into()),
            pivot: Offset::ZERO,
        }
    }

    /// Filters the pixels as an image. A [`BlurTrack`](flui_layer::BlurTrack) blurs them as
    /// strongly as it states over time (ADR-0439 §2): the scene carries the motion on the node's
    /// filter layer, which the raster side samples at each tick.
    #[must_use]
    pub fn image(filter: impl Into<LayerFilter>) -> Self {
        Self {
            filter: Filter::Image(filter.into()),
            pivot: Offset::ZERO,
        }
    }

    /// The same filter with its transform stages stated about `pivot`, a point of the node's box,
    /// in place of the node's origin. No other stage depends on it.
    #[must_use]
    pub fn about(mut self, pivot: Offset) -> Self {
        self.pivot = pivot;
        self
    }

    /// The layer that applies it in a content the node is painted into at `origin`.
    pub(crate) fn layer(self, origin: Offset) -> EffectLayer {
        match self.filter {
            Filter::Color(filter) => ColorFilterLayer::new(filter).into(),
            Filter::Image(filter) => {
                ImageFilterLayer::new(filter_moved(filter, origin + self.pivot)).into()
            }
        }
    }
}

/// What a layer that draws a node at `origin` applies in place of `filter`, stated in the node's
/// space: a transform stage keeps the point it is about where the node put it. It is `filter`
/// itself where no stage depends on a place, and where the move leaves the transform not finite,
/// so nothing that is not finite reaches the scene.
pub(crate) fn filter_moved(filter: LayerFilter, origin: Offset) -> LayerFilter {
    if filter.track().is_some() {
        // A blur is about no point.
        return filter;
    }
    match filter.widest().try_translated(origin) {
        Ok(Cow::Owned(moved)) => moved.into(),
        Ok(Cow::Borrowed(_)) => filter,
        Err(error) => {
            tracing::warn!(?origin, %error, "a filter's transform could not follow its node");
            filter
        }
    }
}
