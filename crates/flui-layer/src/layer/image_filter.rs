//! `ImageFilterLayer` — filters its subtree's pixels: blur, dilate, erode, colour matrix.

use std::sync::Arc;

use flui_foundation::geometry::Offset;
use flui_painting::paint::ImageFilter;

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
    filter: Arc<ImageFilter>,

    /// Optional offset (for optimization)
    offset: Offset<f64>,
}

impl ImageFilterLayer {
    /// Filters the subtree's pixels with `filter`.
    #[inline]
    #[must_use]
    pub fn new(filter: impl Into<Arc<ImageFilter>>) -> Self {
        Self {
            filter: filter.into(),
            offset: Offset::ZERO,
        }
    }

    /// Like [`Self::new`], also translating the subtree by `offset`.
    #[inline]
    #[must_use]
    pub fn with_offset(filter: impl Into<Arc<ImageFilter>>, offset: Offset<f64>) -> Self {
        Self {
            filter: filter.into(),
            offset,
        }
    }

    /// The filter applied to the subtree.
    #[inline]
    #[must_use]
    pub fn filter(&self) -> &ImageFilter {
        &self.filter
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
