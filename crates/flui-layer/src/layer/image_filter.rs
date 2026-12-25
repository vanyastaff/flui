//! `ImageFilterLayer` — filters its subtree's pixels: blur, dilate, erode, colour matrix.

use std::borrow::Cow;
use std::sync::Arc;

use flui_foundation::geometry::Offset;
use flui_painting::paint::ImageFilter;

use crate::track::{BlurTrack, TrackTime};

/// Layer that applies an image filter to its children.
///
/// Image filters process the rendered content of children as an image,
/// applying effects like:
/// - Gaussian blur
/// - Dilate (expand bright areas)
/// - Erode (shrink bright areas)
/// - Composed filters
///
/// # Performance
///
/// Image filters require offscreen rendering and are computationally expensive.
/// Blur in particular can be slow for large sigma values.
///
/// # Difference from BackdropFilterLayer
///
/// - `ImageFilterLayer`: Applies filter to children's content
/// - `BackdropFilterLayer`: Applies filter to content *behind* the layer
///
/// # Architecture
///
/// ```text
/// ImageFilterLayer
///   │
///   │ Render children to offscreen buffer
///   │ Apply image filter (GPU compute/fragment shader)
///   ▼
/// Children rendered with filter effect
/// ```
///
/// # Example
///
/// ```rust
/// use flui_layer::ImageFilterLayer;
/// use flui_painting::paint::{FilterLength, ImageFilter};
///
/// const SOFT: FilterLength = FilterLength::new(5.0);
/// let layer = ImageFilterLayer::new(ImageFilter::blur(SOFT));
/// assert_eq!(layer.filter(), &ImageFilter::blur(SOFT));
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct ImageFilterLayer {
    /// Shared with whoever states it, so a layer built again each frame copies no filter.
    filter: Filter,

    /// Optional offset (for optimization)
    offset: Offset<f64>,
}

#[derive(Debug, Clone, PartialEq)]
enum Filter {
    Still(Arc<ImageFilter>),
    /// A blur that moves (ADR-0439 §2).
    Blur(BlurTrack),
}

impl ImageFilterLayer {
    /// Filters the subtree's pixels with `filter`.
    #[inline]
    #[must_use]
    pub fn new(filter: impl Into<Arc<ImageFilter>>) -> Self {
        Self {
            filter: Filter::Still(filter.into()),
            offset: Offset::ZERO,
        }
    }

    /// Like [`Self::new`], also translating the subtree by `offset`.
    #[inline]
    #[must_use]
    pub fn with_offset(filter: impl Into<Arc<ImageFilter>>, offset: Offset<f64>) -> Self {
        Self {
            filter: Filter::Still(filter.into()),
            offset,
        }
    }

    /// Blurs the subtree's pixels as strongly as `track` states over time (ADR-0439 §2).
    #[must_use]
    pub const fn tracked(track: BlurTrack) -> Self {
        Self {
            filter: Filter::Blur(track),
            offset: Offset::ZERO,
        }
    }

    /// The track the blur follows, `None` for a layer that states its filter alone.
    #[inline]
    #[must_use]
    pub const fn track(&self) -> Option<&BlurTrack> {
        match &self.filter {
            Filter::Still(_) => None,
            Filter::Blur(track) => Some(track),
        }
    }

    /// The filter applied to the subtree at `at`: the one read the raster side takes at each
    /// tick.
    #[must_use]
    pub fn filter_at(&self, at: TrackTime) -> Cow<'_, ImageFilter> {
        match &self.filter {
            Filter::Still(filter) => Cow::Borrowed(filter),
            Filter::Blur(track) => Cow::Owned(track.filter_at(at)),
        }
    }

    /// The filter applied to the subtree, for a tracked layer the
    /// [strongest](BlurTrack::widest) of its motion: what the layer reads and draws at any time
    /// lies within the reach of this one. [`filter_at`](Self::filter_at) answers it at a time.
    #[inline]
    #[must_use]
    pub fn filter(&self) -> &ImageFilter {
        match &self.filter {
            Filter::Still(filter) => filter,
            Filter::Blur(track) => track.widest(),
        }
    }

    /// The translation applied to the subtree (see [`Self::with_offset`]).
    #[inline]
    #[must_use]
    pub fn offset(&self) -> Offset<f64> {
        self.offset
    }

    /// Whether the layer translates its subtree.
    #[inline]
    #[must_use]
    pub fn has_offset(&self) -> bool {
        !self.offset.is_zero()
    }
}
