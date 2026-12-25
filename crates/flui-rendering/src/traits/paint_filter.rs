//! A filter over everything a node paints, as one of its paint effects (ADR-0447 §1).

use std::borrow::Cow;
use std::sync::Arc;

use flui_foundation::geometry::Offset;
use flui_layer::{BlurTrack, ColorFilterLayer, Effect, ImageFilterLayer};
use flui_painting::paint::{ColorFilter, ImageFilter};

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
    Image(Arc<ImageFilter>),
    Blur(BlurTrack),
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

    /// Filters the pixels as an image.
    #[must_use]
    pub fn image(filter: impl Into<Arc<ImageFilter>>) -> Self {
        Self {
            filter: Filter::Image(filter.into()),
            pivot: Offset::ZERO,
        }
    }

    /// Blurs the picture as strongly as `track` states over time (ADR-0439 §2): the scene carries
    /// the motion on the node's filter layer, which the raster side samples at each tick.
    #[must_use]
    pub const fn tracked_blur(track: BlurTrack) -> Self {
        Self {
            filter: Filter::Blur(track),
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
    pub(crate) fn layer(self, origin: Offset) -> Effect {
        match self.filter {
            Filter::Color(filter) => ColorFilterLayer::new(filter).into(),
            // A blur is about no point.
            Filter::Blur(track) => ImageFilterLayer::tracked(track).into(),
            Filter::Image(filter) => {
                let moved = image_filter_moved(&filter, origin + self.pivot);
                ImageFilterLayer::new(moved.map_or(filter, Arc::new)).into()
            }
        }
    }
}

/// What a layer that draws a node at `origin` applies in place of `filter`, stated in the node's
/// space: a transform stage keeps the point it is about where the node put it. `None` where that is
/// `filter` itself, as it is where the move leaves the transform not finite, so nothing that is not
/// finite reaches the scene.
pub(crate) fn image_filter_moved(filter: &ImageFilter, origin: Offset) -> Option<ImageFilter> {
    match filter.try_translated(origin) {
        Ok(Cow::Owned(moved)) => Some(moved),
        Ok(Cow::Borrowed(_)) => None,
        Err(error) => {
            tracing::warn!(?origin, %error, "a filter's transform could not follow its node");
            None
        }
    }
}
