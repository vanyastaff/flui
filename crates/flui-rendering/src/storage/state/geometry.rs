//! Geometry storage and protocol-specific convenience methods.
//!
//! This file contains:
//! - Generic accessors over the protocol's layout record (`geometry`,
//!   `set_geometry`, `clear_geometry`) on `RenderState<P>`
//! - Box protocol convenience methods (`compute_relayout_boundary`, `size`,
//!   `set_size`, `has_size`) on `RenderState<BoxProtocol>`
//! - Sliver protocol convenience methods (`scroll_extent`, `paint_extent`,
//!   `layout_extent`, `max_paint_extent`) on
//!   `RenderState<SliverProtocol>`
//!
//! Each layout pass overwrites the geometry; the setters take `&mut self`.

use super::{LayoutRecord as _, RenderState};
use crate::protocol::{BoxProtocol, Protocol, SliverProtocol};

// ============================================================================
// GEOMETRY (PROTOCOL-SPECIFIC, WRITE-ONCE READ-MANY)
// ============================================================================

impl<P: Protocol> RenderState<P> {
    /// Gets the computed geometry (if available).
    ///
    /// Returns `None` if layout has not been performed yet.
    ///
    /// # Performance
    ///
    /// After first `set_geometry()`:
    /// - O(1) time
    /// - Single pointer load
    /// - No allocation or cloning
    ///
    /// # Example
    ///
    /// ```
    /// use flui_foundation::geometry::Size;
    /// use flui_rendering::storage::BoxRenderState;
    ///
    /// let mut state = BoxRenderState::new();
    /// assert_eq!(state.geometry(), None); // layout has not run yet
    /// state.set_geometry(Size::new(10.0, 10.0));
    /// assert_eq!(state.geometry(), Some(Size::new(10.0, 10.0)));
    /// ```
    #[inline]
    pub fn geometry(&self) -> Option<P::Geometry>
    where
        P::Geometry: Copy,
    {
        self.layout.geometry().copied()
    }

    /// Sets (or replaces) the computed geometry after layout.
    ///
    /// Idempotent — overwrites any prior value (straight assignment).
    ///
    /// # Example
    ///
    /// ```
    /// use flui_foundation::geometry::Size;
    /// use flui_rendering::storage::BoxRenderState;
    ///
    /// let mut state = BoxRenderState::new();
    /// state.set_geometry(Size::new(10.0, 10.0)); // first layout pass
    /// state.set_geometry(Size::new(20.0, 10.0)); // re-layout replaces it
    /// assert_eq!(state.geometry(), Some(Size::new(20.0, 10.0)));
    /// ```
    #[inline]
    pub fn set_geometry(&mut self, geometry: P::Geometry) {
        self.layout.set_geometry(geometry);
    }

    /// Clears the geometry, signalling no prior layout has run.
    ///
    /// Equivalent to `set_geometry` with no value; re-layout does not require
    /// an explicit clear. Useful in tests and eviction paths.
    ///
    /// # Example
    ///
    /// ```
    /// use flui_foundation::geometry::Size;
    /// use flui_rendering::storage::BoxRenderState;
    ///
    /// let mut state = BoxRenderState::new();
    /// state.set_geometry(Size::new(10.0, 10.0));
    /// state.clear_geometry();
    /// assert_eq!(state.geometry(), None);
    /// ```
    #[inline]
    pub fn clear_geometry(&mut self) {
        self.layout.clear_geometry();
    }
}

// ============================================================================
// CONVENIENCE METHODS FOR BOX PROTOCOL
// ============================================================================

impl RenderState<BoxProtocol> {
    /// Records whether this node is a relayout boundary: its constraints are tight, so its size
    /// follows from them whatever its content does, or it is the root. A layout mark below a
    /// boundary stops there.
    pub fn compute_relayout_boundary(&self, has_parent: bool) {
        let constraints_are_tight = self
            .constraints()
            .is_some_and(crate::constraints::Constraints::is_tight);
        self.set_relayout_boundary(constraints_are_tight || !has_parent);
    }

    /// Returns `Size::ZERO` if geometry is not set.
    ///
    /// Convenience method for box protocol that provides a safe fallback.
    ///
    /// # Example
    ///
    /// ```
    /// use flui_foundation::geometry::Size;
    /// use flui_rendering::storage::BoxRenderState;
    ///
    /// // Returns `Size::ZERO` until layout has committed a size.
    /// assert_eq!(BoxRenderState::new().size(), Size::ZERO);
    /// ```
    #[inline]
    pub fn size(&self) -> flui_foundation::geometry::Size {
        self.geometry()
            .unwrap_or(flui_foundation::geometry::Size::ZERO)
    }

    /// Convenience method for setting size (box protocol).
    ///
    /// Takes `&mut self`, like `set_geometry`.
    ///
    /// # Example
    ///
    /// ```
    /// use flui_foundation::geometry::Size;
    /// use flui_rendering::storage::BoxRenderState;
    ///
    /// let mut state = BoxRenderState::new();
    /// state.set_size(Size::new(100.0, 50.0));
    /// assert_eq!(state.size(), Size::new(100.0, 50.0));
    /// ```
    #[inline]
    pub fn set_size(&mut self, size: flui_foundation::geometry::Size) {
        self.set_geometry(size);
    }

    /// Checks if size matches the given value.
    ///
    /// Useful for change detection and optimization.
    ///
    /// # Example
    ///
    /// ```
    /// use flui_foundation::geometry::Size;
    /// use flui_rendering::storage::BoxRenderState;
    ///
    /// let mut state = BoxRenderState::new();
    /// assert!(!state.has_size(Size::new(10.0, 10.0)));
    /// state.set_size(Size::new(10.0, 10.0));
    /// assert!(state.has_size(Size::new(10.0, 10.0)));
    /// ```
    #[inline]
    pub fn has_size(&self, size: flui_foundation::geometry::Size) -> bool {
        self.geometry().is_some_and(|s| s == size)
    }
}

// ============================================================================
// CONVENIENCE METHODS FOR SLIVER PROTOCOL
// ============================================================================

impl RenderState<SliverProtocol> {
    /// Returns scroll extent, or 0.0 if geometry is not set.
    ///
    /// # Example
    ///
    /// ```
    /// use flui_rendering::storage::SliverRenderState;
    ///
    /// assert_eq!(SliverRenderState::new().scroll_extent(), 0.0);
    /// ```
    #[inline]
    pub fn scroll_extent(&self) -> f64 {
        self.geometry().map_or(0.0, |g| g.scroll_extent)
    }

    /// Returns paint extent, or 0.0 if geometry is not set.
    ///
    /// # Example
    ///
    /// ```
    /// use flui_rendering::storage::SliverRenderState;
    ///
    /// // Without geometry the extent is zero.
    /// assert_eq!(SliverRenderState::new().paint_extent(), 0.0);
    /// ```
    #[inline]
    pub fn paint_extent(&self) -> f64 {
        self.geometry().map_or(0.0, |g| g.paint_extent)
    }

    /// Returns layout extent, or 0.0 if geometry is not set.
    #[inline]
    pub fn layout_extent(&self) -> f64 {
        self.geometry().map_or(0.0, |g| g.layout_extent)
    }

    /// Returns max paint extent, or 0.0 if geometry is not set.
    #[inline]
    pub fn max_paint_extent(&self) -> f64 {
        self.geometry().map_or(0.0, |g| g.max_paint_extent)
    }

    /// The sliver's absolute paint size in box pixels.
    ///
    /// Maps the main-axis `paint_extent` to width/height per the
    /// laid-out `axis_direction`, with the cross axis taken from
    /// `cross_axis_extent`.
    /// Returns `Size::ZERO` before the first layout (no committed
    /// geometry or constraints).
    ///
    /// The paint / hit drivers thread this into the protocol blanket so
    /// a sliver reads `ctx.size()` instead of caching its own geometry
    /// (2B field dedup — `RenderState` is geometry's sole owner). O(1).
    #[inline]
    pub fn absolute_paint_size(&self) -> flui_foundation::geometry::Size {
        use crate::constraints::AxisDirection;

        let (Some(geometry), Some(constraints)) = (self.geometry(), self.constraints()) else {
            return flui_foundation::geometry::Size::ZERO;
        };
        let cross = constraints.cross_axis_extent;
        let main = geometry.paint_extent;
        match constraints.axis_direction {
            AxisDirection::TopToBottom | AxisDirection::BottomToTop => {
                flui_foundation::geometry::Size::new(cross, main)
            }
            AxisDirection::LeftToRight | AxisDirection::RightToLeft => {
                flui_foundation::geometry::Size::new(main, cross)
            }
        }
    }
}
