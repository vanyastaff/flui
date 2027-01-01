//! Layout constraints for sliver (scrollable) layout.
//!
//! Slivers are scrollable content boxes that handle viewport-aware layout
//! with features like infinite scrolling, lazy loading, and cache regions.

use std::{
    fmt,
    hash::{Hash, Hasher},
};

use crate::constraints::AxisDirection;
use flui_foundation::geometry::Axis;
use flui_foundation::geometry::canonical_bits_f64;

use super::{BoxConstraints, Constraints, GrowthDirection};
use crate::view::ScrollDirection;

/// Layout constraints for sliver (scrollable) content.
///
/// Provides viewport-aware constraints that slivers use to determine their
/// size and paint extent within a scrolling viewport.
///
/// # Cache Support
///
/// Implements `Hash` and `Eq` for use as cache keys. Use `round_for_cache()` before
/// caching to ensure consistent floating-point comparisons:
///
/// ```
/// use std::collections::HashMap;
/// use flui_rendering::constraints::{SliverConstraints, SliverGeometry};
///
/// let mut cache = HashMap::new();
/// let key = SliverConstraints::default().round_for_cache();
/// cache.insert(key, SliverGeometry::ZERO);
/// assert!(cache.contains_key(&key));
/// ```
///
/// # Cache Rounding
///
/// The `round_for_cache()` method rounds floating-point values to 2 decimal places
/// (0.01 precision). This precision level:
/// - Matches typical display pixel precision (sub-pixel rendering is rare)
/// - Avoids cache thrashing from floating-point rounding errors
/// - Maintains sufficient precision for accurate layout
#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct SliverConstraints {
    /// Direction along the main axis (e.g., Down for vertical scroll).
    pub axis_direction: AxisDirection,

    /// Direction in which content grows (forward/reverse).
    pub growth_direction: GrowthDirection,

    /// Current user scroll direction (for scroll-dependent effects).
    pub user_scroll_direction: ScrollDirection,

    /// Current scroll offset in the viewport.
    pub scroll_offset: f64,

    /// Scroll extent already occupied by preceding slivers.
    pub preceding_scroll_extent: f64,

    /// Overlap with the previous sliver (for effects like pinned headers).
    pub overlap: f64,

    /// Remaining extent available for painting in the viewport.
    pub remaining_paint_extent: f64,

    /// Extent available in the cross axis.
    pub cross_axis_extent: f64,

    /// Direction along the cross axis.
    pub cross_axis_direction: AxisDirection,

    /// Total extent of the viewport along the main axis.
    pub viewport_main_axis_extent: f64,

    /// Remaining extent available for caching (typically larger than paint
    /// extent).
    pub remaining_cache_extent: f64,

    /// Offset from scroll position where caching starts (typically negative).
    pub cache_origin: f64,

    /// How far the content scrolls until the start of the sliver is at the leading edge of the
    /// viewport: negative once it is scrolled past, infinite for a sliver past the cache.
    pub edge_distance: f64,

    /// How much of the leading edge the pinned slivers before this one hold once they are there.
    pub preceding_obstruction: f64,

    /// Whether nothing but pinned slivers precedes this one in its viewport, before a `center` either, so
    /// that content pulled past its start reaches it as a negative [`overlap`](Self::overlap).
    pub starts_viewport: bool,
}

// ============================================================================
// HASH + EQ FOR CACHING
// ============================================================================

impl Hash for SliverConstraints {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // Hash enums directly
        self.axis_direction.hash(state);
        self.growth_direction.hash(state);
        self.user_scroll_direction.hash(state);
        self.cross_axis_direction.hash(state);

        // Canonical bits, so constraints equal under `PartialEq` (`0.0` and
        // `-0.0`) hash equal.
        canonical_bits_f64(self.scroll_offset).hash(state);
        canonical_bits_f64(self.preceding_scroll_extent).hash(state);
        canonical_bits_f64(self.overlap).hash(state);
        canonical_bits_f64(self.remaining_paint_extent).hash(state);
        canonical_bits_f64(self.cross_axis_extent).hash(state);
        canonical_bits_f64(self.viewport_main_axis_extent).hash(state);
        canonical_bits_f64(self.remaining_cache_extent).hash(state);
        canonical_bits_f64(self.cache_origin).hash(state);
        canonical_bits_f64(self.edge_distance).hash(state);
        canonical_bits_f64(self.preceding_obstruction).hash(state);
        self.starts_viewport.hash(state);
    }
}

// `PartialEq` by hand: a NaN field is the same as itself, as the canonical bits the
// `Hash` below stores make it, so a value holding NaN keeps `Eq`'s promise.
impl PartialEq for SliverConstraints {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        use crate::float_eq::same;
        self.axis_direction == other.axis_direction
            && self.growth_direction == other.growth_direction
            && self.user_scroll_direction == other.user_scroll_direction
            && self.cross_axis_direction == other.cross_axis_direction
            && same(self.scroll_offset, other.scroll_offset)
            && same(self.preceding_scroll_extent, other.preceding_scroll_extent)
            && same(self.overlap, other.overlap)
            && same(self.remaining_paint_extent, other.remaining_paint_extent)
            && same(self.cross_axis_extent, other.cross_axis_extent)
            && same(
                self.viewport_main_axis_extent,
                other.viewport_main_axis_extent,
            )
            && same(self.remaining_cache_extent, other.remaining_cache_extent)
            && same(self.cache_origin, other.cache_origin)
            && same(self.edge_distance, other.edge_distance)
            && same(self.preceding_obstruction, other.preceding_obstruction)
            && self.starts_viewport == other.starts_viewport
    }
}

impl Eq for SliverConstraints {}

// ============================================================================
// CONSTRUCTORS
// ============================================================================

impl SliverConstraints {
    /// Creates new sliver constraints for a sliver that nothing pinned precedes; where it lies follows
    /// from what is left to paint, and is told exactly by [`Self::with_edge`].
    #[expect(
        clippy::too_many_arguments,
        reason = "one argument per fact a viewport lays its slivers out by"
    )]
    #[inline]
    #[must_use]
    pub const fn new(
        axis_direction: AxisDirection,
        growth_direction: GrowthDirection,
        user_scroll_direction: ScrollDirection,
        scroll_offset: f64,
        preceding_scroll_extent: f64,
        overlap: f64,
        remaining_paint_extent: f64,
        cross_axis_extent: f64,
        cross_axis_direction: AxisDirection,
        viewport_main_axis_extent: f64,
        remaining_cache_extent: f64,
        cache_origin: f64,
    ) -> Self {
        Self {
            axis_direction,
            growth_direction,
            user_scroll_direction,
            scroll_offset,
            preceding_scroll_extent,
            overlap,
            remaining_paint_extent,
            cross_axis_extent,
            cross_axis_direction,
            viewport_main_axis_extent,
            remaining_cache_extent,
            cache_origin,
            edge_distance: if scroll_offset > 0.0 {
                -scroll_offset
            } else {
                viewport_main_axis_extent - remaining_paint_extent
            },
            preceding_obstruction: 0.0,
            starts_viewport: false,
        }
    }

    // ============================================================================
    // NORMALIZATION FOR CACHING
    // ============================================================================

    /// Rounds constraints for use as cache keys.
    ///
    /// Rounds finite floating-point values to 0.01 precision (2 decimal
    /// places). This precision matches typical display requirements and
    /// prevents cache misses due to floating-point rounding errors.
    ///
    /// Infinite values are preserved unchanged.
    #[inline]
    #[must_use]
    pub fn round_for_cache(&self) -> Self {
        Self {
            axis_direction: self.axis_direction,
            growth_direction: self.growth_direction,
            user_scroll_direction: self.user_scroll_direction,
            cross_axis_direction: self.cross_axis_direction,
            scroll_offset: round_to_hundredths_runtime(self.scroll_offset),
            preceding_scroll_extent: round_to_hundredths_runtime(self.preceding_scroll_extent),
            overlap: round_to_hundredths_runtime(self.overlap),
            remaining_paint_extent: round_to_hundredths_runtime(self.remaining_paint_extent),
            cross_axis_extent: round_to_hundredths_runtime(self.cross_axis_extent),
            viewport_main_axis_extent: round_to_hundredths_runtime(self.viewport_main_axis_extent),
            remaining_cache_extent: round_to_hundredths_runtime(self.remaining_cache_extent),
            cache_origin: round_to_hundredths_runtime(self.cache_origin),
            edge_distance: round_to_hundredths_runtime(self.edge_distance),
            preceding_obstruction: round_to_hundredths_runtime(self.preceding_obstruction),
            starts_viewport: self.starts_viewport,
        }
    }

    // ============================================================================
    // VIEWPORT QUERIES
    // ============================================================================

    /// Returns the scroll axis (horizontal or vertical).
    #[inline]
    #[must_use]
    pub const fn axis(&self) -> Axis {
        self.axis_direction.axis()
    }

    /// Returns [`BoxConstraints`] that reflect this sliver constraint space.
    ///
    /// The cross axis is tight to either `cross_axis_extent` or this constraint's own
    /// cross-axis extent, while the main axis uses `min_extent..max_extent`.
    #[inline]
    #[must_use]
    pub fn as_box_constraints(
        &self,
        min_extent: f64,
        max_extent: f64,
        cross_axis_extent: Option<f64>,
    ) -> BoxConstraints {
        let cross_axis_extent = cross_axis_extent.unwrap_or(self.cross_axis_extent);
        match self.axis() {
            Axis::Horizontal => {
                BoxConstraints::new(min_extent, max_extent, cross_axis_extent, cross_axis_extent)
            }
            Axis::Vertical => {
                BoxConstraints::new(cross_axis_extent, cross_axis_extent, min_extent, max_extent)
            }
        }
    }

    /// Box constraints with a tight cross axis and unbounded main-axis max.
    ///
    /// Used by single-child sliver adapters that size to the child's intrinsic
    /// main-axis extent.
    #[inline]
    #[must_use]
    pub fn unbounded_main_axis_box_constraints(&self) -> BoxConstraints {
        self.as_box_constraints(0.0, f64::INFINITY, None)
    }

    /// Returns whether content is at or before the viewport start.
    #[inline]
    #[must_use]
    pub const fn is_at_viewport_start(&self) -> bool {
        self.scroll_offset <= 0.0
    }

    /// Returns whether viewport is shrink-wrapping (infinite paint extent).
    #[inline]
    #[must_use]
    pub fn is_shrink_wrapping(&self) -> bool {
        self.remaining_paint_extent.is_infinite()
    }

    // ============================================================================
    // BUILDER PATTERN
    // ============================================================================

    /// Creates a copy with modified scroll offset.
    #[inline]
    #[must_use]
    pub const fn with_scroll_offset(mut self, scroll_offset: f64) -> Self {
        self.scroll_offset = scroll_offset;
        self
    }

    /// Creates a copy with modified remaining paint extent.
    #[inline]
    #[must_use]
    pub const fn with_remaining_paint_extent(mut self, extent: f64) -> Self {
        self.remaining_paint_extent = extent;
        self
    }

    /// Creates a copy with modified cross axis extent.
    #[inline]
    #[must_use]
    pub const fn with_cross_axis_extent(mut self, extent: f64) -> Self {
        self.cross_axis_extent = extent;
        self
    }

    /// Creates a copy with modified overlap.
    #[inline]
    #[must_use]
    pub const fn with_overlap(mut self, overlap: f64) -> Self {
        self.overlap = overlap;
        self
    }

    /// Creates a copy with modified viewport main axis extent.
    #[inline]
    #[must_use]
    pub const fn with_viewport_main_axis_extent(mut self, extent: f64) -> Self {
        self.viewport_main_axis_extent = extent;
        self
    }

    /// Creates a copy with modified remaining cache extent.
    #[inline]
    #[must_use]
    pub const fn with_remaining_cache_extent(mut self, extent: f64) -> Self {
        self.remaining_cache_extent = extent;
        self
    }

    /// Creates a copy with modified cache origin.
    #[inline]
    #[must_use]
    pub const fn with_cache_origin(mut self, origin: f64) -> Self {
        self.cache_origin = origin;
        self
    }

    /// Creates a copy whose start is `distance` of scrolling from the leading edge, of which the
    /// pinned slivers before it hold `obstruction`.
    #[inline]
    #[must_use]
    pub const fn with_edge(mut self, distance: f64, obstruction: f64) -> Self {
        self.edge_distance = distance;
        self.preceding_obstruction = obstruction;
        self
    }
}

// ============================================================================
// NORMALIZATION HELPERS
// ============================================================================

/// Rounds value to hundredths (0.01 precision).
///
/// Preserves infinity and NaN unchanged.
#[inline]
fn round_to_hundredths_runtime(value: f64) -> f64 {
    if value.is_finite() {
        (value * 100.0).round() / 100.0
    } else {
        value
    }
}

// ============================================================================
// TRAIT IMPLEMENTATIONS
// ============================================================================

impl Constraints for SliverConstraints {
    fn is_tight(&self) -> bool {
        // Sliver constraints are never tight - they describe available space
        // but don't force a specific size
        false
    }

    fn is_normalized(&self) -> bool {
        self.scroll_offset >= 0.0
            && self.preceding_scroll_extent >= 0.0
            && self.axis_direction.axis() != self.cross_axis_direction.axis()
            && self.remaining_paint_extent >= 0.0
            && self.cross_axis_extent >= 0.0
            && self.viewport_main_axis_extent >= 0.0
            && self.remaining_cache_extent >= 0.0
            && self.cache_origin <= 0.0
            && self.cache_origin >= -self.scroll_offset
            && self.remaining_cache_extent >= self.remaining_paint_extent
            && !self.scroll_offset.is_nan()
            && !self.remaining_paint_extent.is_nan()
    }

    #[cfg(debug_assertions)]
    fn debug_assert_is_valid(&self, is_applied_constraint: bool) -> bool {
        debug_assert!(
            self.is_normalized(),
            "SliverConstraints must be normalized: {self:?}"
        );

        if is_applied_constraint {
            debug_assert!(
                self.remaining_paint_extent.is_finite() || self.is_shrink_wrapping(),
                "remaining_paint_extent must be finite unless shrink-wrapping"
            );
        }

        true
    }
}

impl SliverConstraints {
    /// Computes how much of the `[from, to]` range lies inside the viewport
    /// paint window `[scroll_offset, scroll_offset + remaining_paint_extent]`.
    #[inline]
    #[must_use]
    pub fn calculate_paint_offset(&self, from: f64, to: f64) -> f64 {
        debug_assert!(
            from <= to,
            "calculate_paint_offset: from ({from}) must be <= to ({to})"
        );
        let a = self.scroll_offset;
        let b = self.scroll_offset + self.remaining_paint_extent;
        (to.min(b) - from.max(a)).max(0.0)
    }

    /// Computes how much of the `[from, to]` range lies inside the cache window
    /// `[scroll_offset + cache_origin, scroll_offset + cache_origin + remaining_cache_extent]`.
    #[inline]
    #[must_use]
    pub fn calculate_cache_offset(&self, from: f64, to: f64) -> f64 {
        debug_assert!(
            from <= to,
            "calculate_cache_offset: from ({from}) must be <= to ({to})"
        );
        let a = self.scroll_offset + self.cache_origin;
        let b = a + self.remaining_cache_extent;
        (to.min(b) - from.max(a))
            .max(0.0)
            .min(self.remaining_cache_extent)
    }
}

impl Default for SliverConstraints {
    fn default() -> Self {
        Self {
            axis_direction: AxisDirection::TopToBottom,
            growth_direction: GrowthDirection::Forward,
            user_scroll_direction: ScrollDirection::Idle,
            scroll_offset: 0.0,
            preceding_scroll_extent: 0.0,
            overlap: 0.0,
            remaining_paint_extent: 0.0,
            cross_axis_extent: 0.0,
            cross_axis_direction: AxisDirection::LeftToRight,
            viewport_main_axis_extent: 0.0,
            remaining_cache_extent: 0.0,
            cache_origin: 0.0,
            edge_distance: 0.0,
            preceding_obstruction: 0.0,
            starts_viewport: false,
        }
    }
}

impl fmt::Debug for SliverConstraints {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SliverConstraints")
            .field("axis", &self.axis())
            .field("scroll_offset", &self.scroll_offset)
            .field("remaining_paint", &self.remaining_paint_extent)
            .field("cross_extent", &self.cross_axis_extent)
            .finish_non_exhaustive()
    }
}

impl fmt::Display for SliverConstraints {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}
