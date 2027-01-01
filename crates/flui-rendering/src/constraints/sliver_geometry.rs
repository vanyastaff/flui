//! Layout results for sliver (scrollable) content.
//!
//! Describes the space occupied by a sliver after layout, including
//! paint extent, scroll extent, and cache regions.

use std::{
    fmt,
    hash::{Hash, Hasher},
};

use flui_foundation::geometry::canonical_bits_f64;

const PRECISION_ERROR_TOLERANCE: f64 = flui_foundation::geometry::PRECISION_ERROR_TOLERANCE;

/// Layout output describing space occupied by a sliver.
///
/// After a sliver performs layout, it returns geometry describing:
/// - How much scrollable space it occupies (`scroll_extent`)
/// - How much it actually paints (`paint_extent`)
/// - Where painting starts (`paint_origin`)
/// - Cache extent for off-screen content
///
/// # Construction
///
/// The fields are public to read, and the type is `#[non_exhaustive]`, so a
/// struct literal does not compile outside this crate. Build it with
/// [`new`](Self::new) or [`with_extents`](Self::with_extents), which derive
/// `layout_extent`, `hit_test_extent`, `max_paint_extent`, `cache_extent` and
/// `visible` from the paint extent, and the `with_*` builders for every value
/// that differs. A struct-update literal over [`ZERO`](Self::ZERO) would
/// instead set each field it omits to zero or `false`, a sliver that paints
/// but takes no layout space, is never hit-tested and reports itself hidden.
///
/// ```
/// use flui_rendering::constraints::SliverGeometry;
///
/// let geometry = SliverGeometry::new(400.0, 120.0, 0.0)
///     .with_max_paint_extent(400.0)
///     .with_visual_overflow(true);
/// assert_eq!(geometry.layout_extent, 120.0);
/// assert!(geometry.visible);
/// ```
///
/// # Cache Support
///
/// Implements `Hash` and `Eq` for caching layout results:
///
/// ```
/// use std::collections::HashMap;
/// use flui_rendering::constraints::SliverGeometry;
///
/// let mut cache = HashMap::new();
/// cache.insert(SliverGeometry::new(100.0, 50.0, 0.0), "measured");
/// assert_eq!(cache.get(&SliverGeometry::new(100.0, 50.0, 0.0)), Some(&"measured"));
/// ```
#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct SliverGeometry {
    /// Total scrollable extent consumed by this sliver.
    pub scroll_extent: f64,

    /// Extent that's actually painted in the viewport.
    pub paint_extent: f64,

    /// Offset from the sliver's natural position where painting starts.
    /// Typically 0.0, but can be negative for effects like pinned headers.
    pub paint_origin: f64,

    /// Extent that affects layout of subsequent slivers.
    /// Usually equals paint_extent but may differ for special cases.
    pub layout_extent: f64,

    /// Maximum extent this sliver could paint if unconstrained.
    pub max_paint_extent: f64,

    /// The most of the viewport this sliver covers with what it pins while it is scrolled through.
    pub max_scroll_obstruction_extent: f64,

    /// How much of the viewport this sliver keeps covered, in logical pixels, once its end has
    /// scrolled past the edge it pins at: the obstruction of a pinned header, and `0.0` for a group
    /// or a list, whose pinned children leave with it.
    pub pinned_extent: f64,

    /// Cross-axis extent if this sliver affects cross-axis sizing.
    pub cross_axis_extent: Option<f64>,

    /// Extent used for hit testing (usually equals paint_extent).
    pub hit_test_extent: f64,

    /// Whether this sliver is currently visible in the viewport.
    pub visible: bool,

    /// Whether painting extends beyond layout bounds.
    pub has_visual_overflow: bool,

    /// Whether what this sliver shows changes with the scroll offset in another way than by moving
    /// along, as the items of a wheel do: then only a layout knows the picture at another offset, and
    /// its viewport has none of it moved while a frame is late (ADR-0638 §3).
    pub posed_by_offset: bool,

    /// If set, requests a scroll offset correction.
    pub scroll_offset_correction: Option<f64>,

    /// Total extent to keep alive in the cache (on and off screen).
    pub cache_extent: f64,
}

// ============================================================================
// HASH + EQ FOR CACHING
// ============================================================================

impl Hash for SliverGeometry {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // Canonical bits, so geometry equal under `PartialEq` (`0.0` and
        // `-0.0`) hashes equal.
        canonical_bits_f64(self.scroll_extent).hash(state);
        canonical_bits_f64(self.paint_extent).hash(state);
        canonical_bits_f64(self.paint_origin).hash(state);
        canonical_bits_f64(self.layout_extent).hash(state);
        canonical_bits_f64(self.max_paint_extent).hash(state);
        canonical_bits_f64(self.max_scroll_obstruction_extent).hash(state);
        canonical_bits_f64(self.pinned_extent).hash(state);

        if let Some(extent) = self.cross_axis_extent {
            canonical_bits_f64(extent).hash(state);
        }

        canonical_bits_f64(self.hit_test_extent).hash(state);
        self.visible.hash(state);
        self.has_visual_overflow.hash(state);
        self.posed_by_offset.hash(state);

        if let Some(correction) = self.scroll_offset_correction {
            canonical_bits_f64(correction).hash(state);
        }

        canonical_bits_f64(self.cache_extent).hash(state);
    }
}

// `PartialEq` by hand: a NaN field is the same as itself, as the canonical bits the
// `Hash` below stores make it, so a value holding NaN keeps `Eq`'s promise.
impl PartialEq for SliverGeometry {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        use crate::float_eq::{same, same_opt};
        same(self.scroll_extent, other.scroll_extent)
            && same(self.paint_extent, other.paint_extent)
            && same(self.paint_origin, other.paint_origin)
            && same(self.layout_extent, other.layout_extent)
            && same(self.max_paint_extent, other.max_paint_extent)
            && same(
                self.max_scroll_obstruction_extent,
                other.max_scroll_obstruction_extent,
            )
            && same(self.pinned_extent, other.pinned_extent)
            && same_opt(self.cross_axis_extent, other.cross_axis_extent)
            && same(self.hit_test_extent, other.hit_test_extent)
            && self.visible == other.visible
            && self.has_visual_overflow == other.has_visual_overflow
            && self.posed_by_offset == other.posed_by_offset
            && same_opt(
                self.scroll_offset_correction,
                other.scroll_offset_correction,
            )
            && same(self.cache_extent, other.cache_extent)
    }
}

impl Eq for SliverGeometry {}

// ============================================================================
// CONSTRUCTORS
// ============================================================================

impl SliverGeometry {
    /// Zero geometry - no space occupied.
    pub const ZERO: Self = Self {
        scroll_extent: 0.0,
        paint_extent: 0.0,
        paint_origin: 0.0,
        layout_extent: 0.0,
        max_paint_extent: 0.0,
        max_scroll_obstruction_extent: 0.0,
        pinned_extent: 0.0,
        cross_axis_extent: None,
        hit_test_extent: 0.0,
        visible: false,
        has_visual_overflow: false,
        posed_by_offset: false,
        scroll_offset_correction: None,
        cache_extent: 0.0,
    };

    /// Creates geometry with basic extents.
    ///
    /// `layout_extent`, `hit_test_extent` and `cache_extent` all default to
    /// `paint_extent`, and `visible` to `paint_extent > 0.0`.
    ///
    /// Note the defaults are resolved ONCE, here — these are plain field
    /// values, not lazy rules. A lazy `cache_extent ?? layout_extent ??
    /// paint_extent` chain would mean a caller that narrows `layout_extent`
    /// also narrows `cache_extent`; with a builder the two are independent, so
    /// [`with_layout_extent`](Self::with_layout_extent) does NOT drag
    /// `cache_extent` down with it. Narrow both when that is what you mean —
    /// every persistent-header variant does.
    ///
    /// # Derived defaults
    ///
    /// This also sets `max_paint_extent = paint_extent`. Callers that know
    /// their unconstrained extent must say so with
    /// [`with_max_paint_extent`](Self::with_max_paint_extent).
    #[inline]
    #[must_use]
    pub const fn new(scroll_extent: f64, paint_extent: f64, paint_origin: f64) -> Self {
        Self {
            scroll_extent,
            paint_extent,
            paint_origin,
            layout_extent: paint_extent,
            max_paint_extent: paint_extent,
            max_scroll_obstruction_extent: 0.0,
            pinned_extent: 0.0,
            cross_axis_extent: None,
            hit_test_extent: paint_extent,
            visible: paint_extent > 0.0,
            has_visual_overflow: false,
            posed_by_offset: false,
            scroll_offset_correction: None,
            cache_extent: paint_extent,
        }
    }

    /// Creates geometry with explicit layout and cache extents.
    #[inline]
    #[must_use]
    pub const fn with_extents(
        scroll_extent: f64,
        paint_extent: f64,
        layout_extent: f64,
        cache_extent: f64,
    ) -> Self {
        Self {
            scroll_extent,
            paint_extent,
            paint_origin: 0.0,
            layout_extent,
            max_paint_extent: paint_extent,
            max_scroll_obstruction_extent: 0.0,
            pinned_extent: 0.0,
            cross_axis_extent: None,
            hit_test_extent: paint_extent,
            visible: paint_extent > 0.0,
            has_visual_overflow: false,
            posed_by_offset: false,
            scroll_offset_correction: None,
            cache_extent,
        }
    }

    /// Creates geometry requesting a scroll offset correction.
    ///
    /// Used when a sliver determines the scroll position needs adjustment.
    #[inline]
    #[must_use]
    pub const fn scroll_offset_correction(correction: f64) -> Self {
        Self {
            scroll_extent: 0.0,
            paint_extent: 0.0,
            paint_origin: 0.0,
            layout_extent: 0.0,
            max_paint_extent: 0.0,
            max_scroll_obstruction_extent: 0.0,
            pinned_extent: 0.0,
            cross_axis_extent: None,
            hit_test_extent: 0.0,
            visible: false,
            has_visual_overflow: false,
            posed_by_offset: false,
            scroll_offset_correction: Some(correction),
            cache_extent: 0.0,
        }
    }

    // ============================================================================
    // BUILDER PATTERN
    // ============================================================================

    /// Sets max paint extent.
    #[inline]
    #[must_use]
    pub const fn with_max_paint_extent(mut self, extent: f64) -> Self {
        self.max_paint_extent = extent;
        self
    }

    /// Sets paint origin.
    #[inline]
    #[must_use]
    pub const fn with_paint_origin(mut self, origin: f64) -> Self {
        self.paint_origin = origin;
        self
    }

    /// Sets hit test extent.
    #[inline]
    #[must_use]
    pub const fn with_hit_test_extent(mut self, extent: f64) -> Self {
        self.hit_test_extent = extent;
        self
    }

    /// Sets cross axis extent.
    #[inline]
    #[must_use]
    pub const fn with_cross_axis_extent(mut self, extent: f64) -> Self {
        self.cross_axis_extent = Some(extent);
        self
    }

    /// Sets whether painting extends beyond layout bounds
    /// ([`has_visual_overflow`](Self::has_visual_overflow)).
    ///
    /// [`new`](Self::new) and [`with_extents`](Self::with_extents) default it
    /// to `false`.
    #[inline]
    #[must_use]
    pub const fn with_visual_overflow(mut self, has_visual_overflow: bool) -> Self {
        self.has_visual_overflow = has_visual_overflow;
        self
    }

    /// Sets whether the sliver is shown by the scroll offset otherwise than by moving along with it
    /// ([`posed_by_offset`](Self::posed_by_offset)).
    #[inline]
    #[must_use]
    pub const fn with_pose_by_offset(mut self, posed_by_offset: bool) -> Self {
        self.posed_by_offset = posed_by_offset;
        self
    }

    /// Requests a scroll offset correction alongside the extents, for a
    /// sliver that reports its layout and corrects the scroll position in one
    /// pass.
    ///
    /// The [`scroll_offset_correction`](Self::scroll_offset_correction)
    /// constructor is the form for a correction that carries no extents.
    #[inline]
    #[must_use]
    pub const fn with_scroll_offset_correction(mut self, correction: f64) -> Self {
        self.scroll_offset_correction = Some(correction);
        self
    }

    /// Sets the max scroll obstruction extent of a sliver that pins itself, and the
    /// [`pinned_extent`](Self::pinned_extent) with it.
    ///
    /// A sliver whose pinned children leave with it narrows that with
    /// [`with_pinned_extent`](Self::with_pinned_extent).
    #[inline]
    #[must_use]
    pub const fn with_max_scroll_obstruction(mut self, extent: f64) -> Self {
        self.max_scroll_obstruction_extent = extent;
        self.pinned_extent = extent;
        self
    }

    /// Sets how much of the viewport stays covered past the sliver's end.
    ///
    /// Call it after [`with_max_scroll_obstruction`](Self::with_max_scroll_obstruction), which
    /// sets it to the same extent: `0.0` for a sliver whose pinned children leave with it, and the
    /// value of the child for one that passes a child's obstruction on.
    #[inline]
    #[must_use]
    pub const fn with_pinned_extent(mut self, extent: f64) -> Self {
        self.pinned_extent = extent;
        self
    }

    /// Sets layout extent — the space this sliver takes from the following
    /// sliver's layout offset, which may be less than what it paints.
    ///
    /// Only needed to *narrow* it: [`new`](Self::new) already defaults it to
    /// `paint_extent`.
    #[inline]
    #[must_use]
    pub const fn with_layout_extent(mut self, extent: f64) -> Self {
        self.layout_extent = extent;
        self
    }

    /// Sets cache extent.
    ///
    /// Only needed to widen or narrow it: [`new`](Self::new) already defaults
    /// it to `paint_extent`.
    #[inline]
    #[must_use]
    pub const fn with_cache_extent(mut self, extent: f64) -> Self {
        self.cache_extent = extent;
        self
    }

    /// Sets visibility explicitly.
    ///
    /// Only needed to override it: [`new`](Self::new) already derives it as
    /// `paint_extent > 0.0`.
    #[inline]
    #[must_use]
    pub const fn with_visible(mut self, visible: bool) -> Self {
        self.visible = visible;
        self
    }

    // ============================================================================
    // QUERIES
    // ============================================================================

    /// Returns whether geometry represents zero space.
    #[inline]
    #[must_use]
    pub const fn is_zero(&self) -> bool {
        self.scroll_extent == 0.0 && self.paint_extent == 0.0 && self.layout_extent == 0.0
    }

    /// Returns whether this geometry requests a scroll correction.
    #[inline]
    #[must_use]
    pub const fn needs_scroll_correction(&self) -> bool {
        self.scroll_offset_correction.is_some()
    }

    /// Returns whether this sliver consumes layout space.
    #[inline]
    #[must_use]
    pub const fn consumes_layout_space(&self) -> bool {
        self.layout_extent > 0.0
    }

    /// Returns whether this sliver is painted.
    #[inline]
    #[must_use]
    pub const fn is_painted(&self) -> bool {
        self.paint_extent > 0.0
    }

    /// Returns whether this sliver is in the cache region.
    #[inline]
    #[must_use]
    pub const fn is_in_cache(&self) -> bool {
        self.cache_extent > 0.0
    }

    // ============================================================================
    // VALIDATION
    // ============================================================================

    /// Returns the first violated invariant the pipeline needs to consume the
    /// geometry (non-finite or negative extents, a zero scroll correction).
    #[inline]
    #[must_use]
    pub fn validation_error(&self) -> Option<&'static str> {
        if self.scroll_extent.is_nan() {
            return Some("scroll_extent is NaN");
        }
        if !self.paint_extent.is_finite() {
            return Some("paint_extent is not finite");
        }
        if !self.paint_origin.is_finite() {
            return Some("paint_origin is not finite");
        }
        if !self.layout_extent.is_finite() {
            return Some("layout_extent is not finite");
        }
        if self.max_paint_extent.is_nan() {
            return Some("max_paint_extent is NaN");
        }
        if !self.max_scroll_obstruction_extent.is_finite() {
            return Some("max_scroll_obstruction_extent is not finite");
        }
        if !self.pinned_extent.is_finite() {
            return Some("pinned_extent is not finite");
        }
        if !self.hit_test_extent.is_finite() {
            return Some("hit_test_extent is not finite");
        }
        if !self.cache_extent.is_finite() {
            return Some("cache_extent is not finite");
        }

        if self.scroll_extent < 0.0 {
            return Some("scroll_extent is negative");
        }
        if self.paint_extent < 0.0 {
            return Some("paint_extent is negative");
        }
        if self.layout_extent < 0.0 {
            return Some("layout_extent is negative");
        }
        if self.max_paint_extent < 0.0 {
            return Some("max_paint_extent is negative");
        }
        if self.max_scroll_obstruction_extent < 0.0 {
            return Some("max_scroll_obstruction_extent is negative");
        }
        if self.pinned_extent < 0.0 {
            return Some("pinned_extent is negative");
        }
        if self.hit_test_extent < 0.0 {
            return Some("hit_test_extent is negative");
        }
        if self.cache_extent < 0.0 {
            return Some("cache_extent is negative");
        }

        if let Some(extent) = self.cross_axis_extent {
            if !extent.is_finite() {
                return Some("cross_axis_extent is not finite");
            }
            if extent < 0.0 {
                return Some("cross_axis_extent is negative");
            }
        }

        if let Some(correction) = self.scroll_offset_correction {
            if !correction.is_finite() {
                return Some("scroll_offset_correction is not finite");
            }
            if correction == 0.0 {
                return Some("scroll_offset_correction is zero");
            }
        }

        None
    }

    /// The geometry's CONTENT contract, checked separately from
    /// [`validation_error`](Self::validation_error): a violation here means
    /// a widget broke its sizing contract (e.g. a sliver takes more from the layout
    /// than it paints), not that the pipeline cannot
    /// consume the numbers.
    ///
    /// These two rules are not commit-time rejections — a release build
    /// commits and consumes the geometry as-is, placing the successor at
    /// `layout_extent` past the shorter paint. Rejecting them from the
    /// commit instead would leave the node's previous geometry committed
    /// forever — every retry re-violates, and the viewport freezes
    /// silently. The commit path warns on these instead.
    #[must_use]
    pub fn content_contract_violation(&self) -> Option<&'static str> {
        if self.layout_extent > self.paint_extent {
            return Some("layout_extent exceeds paint_extent");
        }
        if self.paint_extent - self.max_paint_extent > PRECISION_ERROR_TOLERANCE {
            return Some("paint_extent exceeds max_paint_extent");
        }
        None
    }

    /// Validates geometry invariants in debug builds.
    #[cfg(debug_assertions)]
    pub fn debug_assert_valid(&self) {
        if let Some(reason) = self.validation_error() {
            debug_assert!(false, "SliverGeometry is not valid: {reason}: {self:?}");
        }
    }

    /// No-op in release builds.
    #[cfg(not(debug_assertions))]
    #[inline]
    pub fn debug_assert_valid(&self) {}
}

// ============================================================================
// TRAIT IMPLEMENTATIONS
// ============================================================================

impl Default for SliverGeometry {
    fn default() -> Self {
        Self::ZERO
    }
}

impl fmt::Debug for SliverGeometry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = f.debug_struct("SliverGeometry");

        debug.field("scroll_extent", &self.scroll_extent);
        debug.field("paint_extent", &self.paint_extent);

        if self.paint_origin != 0.0 {
            debug.field("paint_origin", &self.paint_origin);
        }

        if self.layout_extent != self.paint_extent {
            debug.field("layout_extent", &self.layout_extent);
        }

        if self.max_paint_extent != self.paint_extent {
            debug.field("max_paint_extent", &self.max_paint_extent);
        }

        if self.max_scroll_obstruction_extent > 0.0 {
            debug.field(
                "max_scroll_obstruction",
                &self.max_scroll_obstruction_extent,
            );
        }

        if self.pinned_extent != self.max_scroll_obstruction_extent {
            debug.field("pinned_extent", &self.pinned_extent);
        }

        if let Some(extent) = self.cross_axis_extent {
            debug.field("cross_axis_extent", &extent);
        }

        if !self.visible {
            debug.field("visible", &false);
        }

        if self.has_visual_overflow {
            debug.field("has_overflow", &true);
        }

        if self.posed_by_offset {
            debug.field("posed_by_offset", &true);
        }

        if let Some(correction) = self.scroll_offset_correction {
            debug.field("scroll_correction", &correction);
        }

        // Fields at their default/derived values are elided above.
        debug.finish_non_exhaustive()
    }
}

impl fmt::Display for SliverGeometry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}
