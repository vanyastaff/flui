//! Sliver grid delegate for grid layout in slivers.
//!
//! [`SliverGridDelegate`] allows users to define grid layout algorithms
//! for slivers, controlling the number of columns, spacing, and child sizes.

use std::{any::Any, fmt::Debug};

use crate::constraints::SliverConstraints;

/// The layout of a grid in a sliver.
///
/// This struct describes how children are arranged in a grid, including
/// the number of columns, spacing, and child sizes.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct SliverGridLayout {
    /// The number of children in the cross axis.
    pub cross_axis_count: usize,

    /// The distance between the start of one child and the start of the next
    /// in the main axis (includes child extent and spacing).
    pub main_axis_stride: f64,

    /// The distance between the start of one child and the start of the next
    /// in the cross axis (includes child extent and spacing).
    pub cross_axis_stride: f64,

    /// The extent of children in the main axis.
    pub child_main_axis_extent: f64,

    /// The extent of children in the cross axis.
    pub child_cross_axis_extent: f64,

    /// Whether the cross axis should be laid out in reverse order.
    pub reverse_cross_axis: bool,
}

impl SliverGridLayout {
    /// `cross_axis_count` children across, each `child_main_axis_extent` by
    /// `child_cross_axis_extent`, with no space between them.
    #[must_use]
    pub const fn new(
        cross_axis_count: usize,
        child_main_axis_extent: f64,
        child_cross_axis_extent: f64,
    ) -> Self {
        Self {
            cross_axis_count,
            main_axis_stride: child_main_axis_extent,
            cross_axis_stride: child_cross_axis_extent,
            child_main_axis_extent,
            child_cross_axis_extent,
            reverse_cross_axis: false,
        }
    }

    /// The same children, `spacing` apart in the main axis.
    #[must_use]
    pub const fn with_main_axis_spacing(mut self, spacing: f64) -> Self {
        self.main_axis_stride = self.child_main_axis_extent + spacing;
        self
    }

    /// The same children, `spacing` apart in the cross axis.
    #[must_use]
    pub const fn with_cross_axis_spacing(mut self, spacing: f64) -> Self {
        self.cross_axis_stride = self.child_cross_axis_extent + spacing;
        self
    }

    /// Whether the children run from the far side of the cross axis.
    #[must_use]
    pub const fn with_reverse_cross_axis(mut self, reverse_cross_axis: bool) -> Self {
        self.reverse_cross_axis = reverse_cross_axis;
        self
    }

    /// The columns the index arithmetic divides by: a delegate that answers none gets one, as
    /// [`SliverGridDelegateWithFixedCrossAxisCount`] does.
    fn columns(&self) -> usize {
        self.cross_axis_count.max(1)
    }

    /// Returns the scroll offset of the child at the given index.
    #[must_use]
    pub fn scroll_offset_of_child(&self, index: usize) -> f64 {
        let row = index / self.columns();
        row as f64 * self.main_axis_stride
    }

    /// Returns the cross-axis offset (leading edge) of the child at `index`.
    ///
    /// The cross-axis offset is determined entirely by the layout's own fields
    /// (`cross_axis_count`, `cross_axis_stride`, `child_cross_axis_extent`); an
    /// external `cross_axis_extent` argument would drop the
    /// `(stride − child_extent)` spacing term, leaving reversed grids off by the
    /// cross-axis spacing.
    #[must_use]
    pub fn cross_axis_offset_of_child(&self, index: usize) -> f64 {
        let column = index % self.columns();
        let cross_axis_start = column as f64 * self.cross_axis_stride;

        if self.reverse_cross_axis {
            // crossAxisCount*stride − start − childExtent − (stride − childExtent),
            // which simplifies to (crossAxisCount − 1 − column) * stride.
            let total = self.columns() as f64 * self.cross_axis_stride;
            total
                - cross_axis_start
                - self.child_cross_axis_extent
                - (self.cross_axis_stride - self.child_cross_axis_extent)
        } else {
            cross_axis_start
        }
    }

    /// Returns the minimum index of children visible at the given scroll
    /// offset.
    #[must_use]
    pub fn min_child_index_for_scroll_offset(&self, scroll_offset: f64) -> usize {
        if self.main_axis_stride <= 0.0 {
            return 0;
        }
        let row = (scroll_offset / self.main_axis_stride).floor() as usize;
        row.saturating_mul(self.columns())
    }

    /// Returns the maximum child index reachable by the given scroll offset.
    ///
    /// Callers pass the *trailing* edge of the visible-plus-cache region
    /// (`targetEndScrollOffset`); the result is the last child of the rows whose
    /// top lies strictly above that offset.
    ///
    /// The index is `max(0, crossAxisCount * ceil(scrollOffset / mainAxisStride) - 1)`;
    /// a `(row + 1) * crossAxisCount - 1` form would over-count by one full row.
    #[must_use]
    pub fn max_child_index_for_scroll_offset(&self, scroll_offset: f64) -> usize {
        if self.main_axis_stride <= 0.0 {
            return 0;
        }
        let main_axis_count = (scroll_offset / self.main_axis_stride).ceil() as usize;
        // `saturating_sub` is the `usize` form of `max(0, … - 1)`:
        // at `scroll_offset == 0` the count is 0 and the result clamps to 0.
        self.columns()
            .saturating_mul(main_axis_count)
            .saturating_sub(1)
    }

    /// Returns the maximum scroll extent for a grid with `child_count` items.
    ///
    /// The result is the scroll offset of the trailing edge of the last row:
    /// `main_axis_stride * row_count - main_axis_spacing`, where
    /// `main_axis_spacing = main_axis_stride - child_main_axis_extent`.
    #[must_use]
    pub fn compute_max_scroll_offset(&self, child_count: usize) -> f64 {
        if child_count == 0 {
            return 0.0;
        }
        let row_count = ((child_count - 1) / self.columns()) + 1;
        let main_axis_spacing = self.main_axis_stride - self.child_main_axis_extent;
        self.main_axis_stride * row_count as f64 - main_axis_spacing
    }
}

/// A delegate that defines grid layout in slivers.
///
/// Implement this trait to control how items are arranged in a grid
/// within a scrollable sliver.
///
/// # Example
///
/// ```
/// use std::any::Any;
/// use flui_rendering::delegates::{SliverGridDelegate, SliverGridLayout};
/// use flui_rendering::constraints::SliverConstraints;
///
/// #[derive(Debug)]
/// struct FixedCountGridDelegate {
///     cross_axis_count: usize,
///     main_axis_spacing: f64,
///     cross_axis_spacing: f64,
///     child_aspect_ratio: f64,
/// }
///
/// impl SliverGridDelegate for FixedCountGridDelegate {
///     fn layout(&self, constraints: SliverConstraints) -> SliverGridLayout {
///         let used_cross_axis = self.cross_axis_spacing * (self.cross_axis_count - 1) as f64;
///         let child_cross_axis_extent =
///             (constraints.cross_axis_extent - used_cross_axis) / self.cross_axis_count as f64;
///         let child_main_axis_extent = child_cross_axis_extent / self.child_aspect_ratio;
///
///         SliverGridLayout::new(
///             self.cross_axis_count,
///             child_main_axis_extent,
///             child_cross_axis_extent,
///         )
///         .with_main_axis_spacing(self.main_axis_spacing)
///         .with_cross_axis_spacing(self.cross_axis_spacing)
///     }
///
///     fn should_relayout(&self, old_delegate: &dyn SliverGridDelegate) -> bool {
///         if let Some(old) = (old_delegate as &dyn Any).downcast_ref::<Self>() {
///             self.cross_axis_count != old.cross_axis_count
///         } else {
///             true
///         }
///     }
/// }
/// ```
pub trait SliverGridDelegate: Any + Debug {
    /// Get the grid layout for the given constraints.
    ///
    /// # Arguments
    ///
    /// * `constraints` - The sliver constraints from the viewport
    ///
    /// # Returns
    ///
    /// The grid layout configuration.
    fn layout(&self, constraints: SliverConstraints) -> SliverGridLayout;

    /// Whether to relayout when the delegate changes.
    ///
    /// # Arguments
    ///
    /// * `old_delegate` - The previous delegate
    ///
    /// # Returns
    ///
    /// `true` if layout should be recalculated, `false` otherwise.
    fn should_relayout(&self, old_delegate: &dyn SliverGridDelegate) -> bool;
}

/// A grid delegate with a fixed number of columns.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct SliverGridDelegateWithFixedCrossAxisCount {
    /// The number of children in the cross axis.
    pub cross_axis_count: usize,

    /// The spacing between children in the main axis.
    pub main_axis_spacing: f64,

    /// The spacing between children in the cross axis.
    pub cross_axis_spacing: f64,

    /// The ratio of the cross-axis to the main-axis extent of each child.
    ///
    /// Ignored when [`main_axis_extent`](Self::main_axis_extent) is set.
    pub child_aspect_ratio: f64,

    /// Explicit main-axis extent per child. When `Some`, it overrides
    /// `child_aspect_ratio`; when `None`, the main-axis extent is derived from
    /// the aspect ratio.
    pub main_axis_extent: Option<f64>,
}

impl SliverGridDelegateWithFixedCrossAxisCount {
    /// Creates a new delegate with the given cross axis count.
    #[must_use]
    pub fn new(cross_axis_count: usize) -> Self {
        Self {
            cross_axis_count,
            main_axis_spacing: 0.0,
            cross_axis_spacing: 0.0,
            child_aspect_ratio: 1.0,
            main_axis_extent: None,
        }
    }

    /// Sets the main axis spacing.
    #[must_use]
    pub fn with_main_axis_spacing(mut self, spacing: f64) -> Self {
        self.main_axis_spacing = spacing;
        self
    }

    /// Sets the cross axis spacing.
    #[must_use]
    pub fn with_cross_axis_spacing(mut self, spacing: f64) -> Self {
        self.cross_axis_spacing = spacing;
        self
    }

    /// Sets the child aspect ratio.
    #[must_use]
    pub fn with_child_aspect_ratio(mut self, ratio: f64) -> Self {
        self.child_aspect_ratio = ratio;
        self
    }

    /// Sets an explicit main-axis extent per child, overriding the aspect ratio.
    #[must_use]
    pub fn with_main_axis_extent(mut self, extent: f64) -> Self {
        self.main_axis_extent = Some(extent);
        self
    }
}

/// Returns `value` when finite and non-negative, else `0.0`.
#[inline]
fn finite_non_negative(value: f64) -> f64 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

/// Whether two `f64` delegate fields differ, treating any `NaN <-> finite`
/// transition as a change so `should_relayout` matches sanitized `layout()`.
#[inline]
fn float_changed(a: f64, b: f64) -> bool {
    if a.is_nan() && b.is_nan() {
        return false;
    }
    !(a - b).abs().le(&f64::EPSILON)
}

impl SliverGridDelegate for SliverGridDelegateWithFixedCrossAxisCount {
    fn layout(&self, constraints: SliverConstraints) -> SliverGridLayout {
        let cross_axis_count = self.cross_axis_count.max(1);
        let cross_axis_spacing = finite_non_negative(self.cross_axis_spacing);
        let main_axis_spacing = finite_non_negative(self.main_axis_spacing);
        let cross_axis_extent = finite_non_negative(constraints.cross_axis_extent);
        // The usable cross extent is clamped at 0 so heavy cross-axis spacing
        // can't drive the per-child extent negative.
        let used_cross_axis = cross_axis_spacing * (cross_axis_count - 1) as f64;
        let usable_cross_axis_extent = (cross_axis_extent - used_cross_axis).max(0.0);
        let child_cross_axis_extent = usable_cross_axis_extent / cross_axis_count as f64;
        // `main_axis_extent`, else `child_cross_axis_extent / child_aspect_ratio`.
        let child_main_axis_extent = match self.main_axis_extent {
            Some(extent) if extent.is_finite() && extent >= 0.0 => extent,
            None if self.child_aspect_ratio.is_finite() && self.child_aspect_ratio > 0.0 => {
                let derived = child_cross_axis_extent / self.child_aspect_ratio;
                if derived.is_finite() { derived } else { 0.0 }
            }
            Some(_) | None => 0.0,
        };

        SliverGridLayout {
            cross_axis_count,
            main_axis_stride: finite_non_negative(child_main_axis_extent + main_axis_spacing),
            cross_axis_stride: finite_non_negative(child_cross_axis_extent + cross_axis_spacing),
            child_main_axis_extent,
            child_cross_axis_extent,
            // Derived from the cross-axis direction, not a hardcoded false.
            reverse_cross_axis: constraints.cross_axis_direction.is_reversed(),
        }
    }

    fn should_relayout(&self, old_delegate: &dyn SliverGridDelegate) -> bool {
        if let Some(old) = (old_delegate as &dyn Any).downcast_ref::<Self>() {
            self.cross_axis_count != old.cross_axis_count
                || float_changed(self.main_axis_spacing, old.main_axis_spacing)
                || float_changed(self.cross_axis_spacing, old.cross_axis_spacing)
                || float_changed(self.child_aspect_ratio, old.child_aspect_ratio)
                // Exact bit compare so any change to the explicit override (incl.
                // Some<->None) forces relayout without tripping float-cmp lints.
                || self.main_axis_extent.map(f64::to_bits) != old.main_axis_extent.map(f64::to_bits)
        } else {
            true
        }
    }
}

/// A grid delegate with a maximum cross axis extent for each child.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct SliverGridDelegateWithMaxCrossAxisExtent {
    /// The maximum extent of children in the cross axis.
    pub max_cross_axis_extent: f64,

    /// The spacing between children in the main axis.
    pub main_axis_spacing: f64,

    /// The spacing between children in the cross axis.
    pub cross_axis_spacing: f64,

    /// The ratio of the cross-axis to the main-axis extent of each child.
    ///
    /// Ignored when [`main_axis_extent`](Self::main_axis_extent) is set.
    pub child_aspect_ratio: f64,

    /// Explicit main-axis extent per child. When `Some`, it overrides
    /// `child_aspect_ratio`.
    pub main_axis_extent: Option<f64>,
}

impl SliverGridDelegateWithMaxCrossAxisExtent {
    /// Creates a new delegate with the given maximum cross axis extent.
    #[must_use]
    pub fn new(max_cross_axis_extent: f64) -> Self {
        Self {
            max_cross_axis_extent,
            main_axis_spacing: 0.0,
            cross_axis_spacing: 0.0,
            child_aspect_ratio: 1.0,
            main_axis_extent: None,
        }
    }

    /// Sets the main axis spacing.
    #[must_use]
    pub fn with_main_axis_spacing(mut self, spacing: f64) -> Self {
        self.main_axis_spacing = spacing;
        self
    }

    /// Sets the cross axis spacing.
    #[must_use]
    pub fn with_cross_axis_spacing(mut self, spacing: f64) -> Self {
        self.cross_axis_spacing = spacing;
        self
    }

    /// Sets the child aspect ratio.
    #[must_use]
    pub fn with_child_aspect_ratio(mut self, ratio: f64) -> Self {
        self.child_aspect_ratio = ratio;
        self
    }

    /// Sets an explicit main-axis extent per child, overriding the aspect ratio.
    #[must_use]
    pub fn with_main_axis_extent(mut self, extent: f64) -> Self {
        self.main_axis_extent = Some(extent);
        self
    }
}

impl SliverGridDelegate for SliverGridDelegateWithMaxCrossAxisExtent {
    fn layout(&self, constraints: SliverConstraints) -> SliverGridLayout {
        let cross_axis_spacing = finite_non_negative(self.cross_axis_spacing);
        let main_axis_spacing = finite_non_negative(self.main_axis_spacing);
        let cross_axis_extent = finite_non_negative(constraints.cross_axis_extent);
        // count = ceil(crossAxisExtent / (maxCrossAxisExtent + crossAxisSpacing)),
        // floored at 1. The numerator is the bare cross extent — adding the
        // spacing there would over-count columns by one when the extent is an
        // exact multiple of the denominator.
        let denom = self.max_cross_axis_extent + cross_axis_spacing;
        let cross_axis_count = if self.max_cross_axis_extent.is_finite()
            && self.max_cross_axis_extent > 0.0
            && denom.is_finite()
            && denom > 0.0
        {
            let ratio = (cross_axis_extent / denom).ceil();
            if ratio.is_finite() && ratio >= 1.0 && ratio < (usize::MAX as f64) {
                ratio as usize
            } else {
                1
            }
        } else {
            1
        };

        // Use the fixed-count logic with the calculated count, clamping the
        // usable cross extent at 0.
        let used_cross_axis = cross_axis_spacing * (cross_axis_count - 1) as f64;
        let usable_cross_axis_extent = (cross_axis_extent - used_cross_axis).max(0.0);
        let child_cross_axis_extent = usable_cross_axis_extent / cross_axis_count as f64;
        // `main_axis_extent`, else `child_cross_axis_extent / child_aspect_ratio`.
        let child_main_axis_extent = match self.main_axis_extent {
            Some(extent) if extent.is_finite() && extent >= 0.0 => extent,
            None if self.child_aspect_ratio.is_finite() && self.child_aspect_ratio > 0.0 => {
                let derived = child_cross_axis_extent / self.child_aspect_ratio;
                if derived.is_finite() { derived } else { 0.0 }
            }
            Some(_) | None => 0.0,
        };

        SliverGridLayout {
            cross_axis_count,
            main_axis_stride: finite_non_negative(child_main_axis_extent + main_axis_spacing),
            cross_axis_stride: finite_non_negative(child_cross_axis_extent + cross_axis_spacing),
            child_main_axis_extent,
            child_cross_axis_extent,
            // Derived from the cross-axis direction, not a hardcoded false.
            reverse_cross_axis: constraints.cross_axis_direction.is_reversed(),
        }
    }

    fn should_relayout(&self, old_delegate: &dyn SliverGridDelegate) -> bool {
        if let Some(old) = (old_delegate as &dyn Any).downcast_ref::<Self>() {
            float_changed(self.max_cross_axis_extent, old.max_cross_axis_extent)
                || float_changed(self.main_axis_spacing, old.main_axis_spacing)
                || float_changed(self.cross_axis_spacing, old.cross_axis_spacing)
                || float_changed(self.child_aspect_ratio, old.child_aspect_ratio)
                || self.main_axis_extent.map(f64::to_bits) != old.main_axis_extent.map(f64::to_bits)
        } else {
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_layout_sanitized(layout: SliverGridLayout) {
        assert!(layout.cross_axis_count >= 1);
        assert!(
            layout.child_cross_axis_extent.is_finite() && layout.child_cross_axis_extent >= 0.0
        );
        assert!(layout.child_main_axis_extent.is_finite() && layout.child_main_axis_extent >= 0.0);
        assert!(layout.cross_axis_stride.is_finite() && layout.cross_axis_stride >= 0.0);
        assert!(layout.main_axis_stride.is_finite() && layout.main_axis_stride >= 0.0);
    }

    #[test]
    fn grid_delegates_sanitize_zero_negative_and_nan_inputs() {
        let constraints = SliverConstraints {
            cross_axis_extent: 300.0,
            ..SliverConstraints::default()
        };

        // Zero cross_axis_count must clamp to 1 instead of underflowing `0 - 1`.
        let zero_count = SliverGridDelegateWithFixedCrossAxisCount::new(0).layout(constraints);
        assert_eq!(zero_count.cross_axis_count, 1);
        assert_layout_sanitized(zero_count);

        // Zero, negative, or non-finite aspect ratio, spacing, and main_axis_extent.
        for bad in [0.0, -2.0, f64::NAN, f64::INFINITY] {
            assert_layout_sanitized(
                SliverGridDelegateWithFixedCrossAxisCount::new(2)
                    .with_child_aspect_ratio(bad)
                    .with_main_axis_spacing(bad)
                    .with_cross_axis_spacing(bad)
                    .layout(constraints),
            );
            assert_layout_sanitized(
                SliverGridDelegateWithFixedCrossAxisCount::new(2)
                    .with_main_axis_extent(bad)
                    .layout(SliverConstraints {
                        cross_axis_extent: bad,
                        ..SliverConstraints::default()
                    }),
            );
            assert_layout_sanitized(
                SliverGridDelegateWithMaxCrossAxisExtent {
                    max_cross_axis_extent: bad,
                    main_axis_spacing: bad,
                    cross_axis_spacing: bad,
                    child_aspect_ratio: bad,
                    main_axis_extent: Some(bad),
                }
                .layout(constraints),
            );
        }

        // `should_relayout` must detect `NaN -> finite` transitions.
        let nan_fixed =
            SliverGridDelegateWithFixedCrossAxisCount::new(2).with_main_axis_spacing(f64::NAN);
        let ok_fixed =
            SliverGridDelegateWithFixedCrossAxisCount::new(2).with_main_axis_spacing(8.0);
        assert!(ok_fixed.should_relayout(&nan_fixed));
        assert!(nan_fixed.should_relayout(&ok_fixed));

        let nan_max = SliverGridDelegateWithMaxCrossAxisExtent::new(f64::NAN);
        let ok_max = SliverGridDelegateWithMaxCrossAxisExtent::new(100.0);
        assert!(ok_max.should_relayout(&nan_max));
        assert!(nan_max.should_relayout(&ok_max));
    }
}
