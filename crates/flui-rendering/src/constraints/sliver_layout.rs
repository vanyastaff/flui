//! Pure sliver layout math shared by render objects and the pipeline.

use flui_foundation::geometry::{Axis, Offset, Point};

use super::{AxisDirection, GrowthDirection, SliverConstraints, SliverGeometry, right_way_up};

/// Computes the paint offset for a box child laid out at `layout_offset` along
/// the sliver main axis with `child_main_extent`.
#[inline]
#[must_use]
pub fn child_paint_offset(
    constraints: &SliverConstraints,
    geometry: &SliverGeometry,
    layout_offset: f64,
    child_main_extent: f64,
) -> Offset {
    let child_main_axis_position = layout_offset - constraints.scroll_offset;
    let main_axis_delta = if right_way_up(constraints.axis_direction, constraints.growth_direction)
    {
        child_main_axis_position
    } else {
        geometry.paint_extent - child_main_extent - child_main_axis_position
    };

    match constraints.axis_direction.axis() {
        Axis::Horizontal => Offset::new(main_axis_delta, 0.0),
        Axis::Vertical => Offset::new(0.0, main_axis_delta),
    }
}

/// Computes the 2-D paint offset for a grid Box child.
///
/// Extends [`child_paint_offset`] with a `cross_axis_offset` argument, placing
/// the child at `(cross, main)` for a vertical sliver or `(main, cross)` for a
/// horizontal one.  The `cross_axis_offset` is already in the layout's chosen
/// direction (forward or mirrored) because `SliverGridLayout::cross_axis_offset_of_child`
/// applies the `reverse_cross_axis` flip before this function is called.
#[inline]
#[must_use]
pub fn grid_child_paint_offset(
    constraints: &SliverConstraints,
    geometry: &SliverGeometry,
    layout_offset: f64,
    child_main_axis_extent: f64,
    cross_axis_offset: f64,
) -> Offset {
    let layout_offset_f = layout_offset;
    let child_main_axis_extent_f = child_main_axis_extent;
    let cross_f = cross_axis_offset;

    let child_main_axis_position = layout_offset_f - constraints.scroll_offset;
    let main_axis_delta = if right_way_up(constraints.axis_direction, constraints.growth_direction)
    {
        child_main_axis_position
    } else {
        geometry.paint_extent - child_main_axis_extent_f - child_main_axis_position
    };

    match constraints.axis_direction.axis() {
        Axis::Horizontal => Offset::new(main_axis_delta, cross_f),
        Axis::Vertical => Offset::new(cross_f, main_axis_delta),
    }
}

/// What it takes to read a hit position in a sliver's paint coordinates: the axis and growth
/// directions a layout saw, and the paint extent of the geometry it committed.
///
/// A sliver's hit test is handed a position along and across its scroll axis, and not the
/// constraints or the geometry, so what cuts its hits to a shape it painted keeps this.
///
/// ```
/// use flui_foundation::geometry::{AxisDirection, Point};
/// use flui_rendering::constraints::{GrowthDirection, SliverFrame};
///
/// // Scrolls up, so its leading edge is the lower one, 40 down.
/// let frame = SliverFrame::new(AxisDirection::BottomToTop, GrowthDirection::Forward, 40.0);
/// assert_eq!(frame.paint_position(10.0, 3.0), Point::new(3.0, 30.0));
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SliverFrame {
    axis_direction: AxisDirection,
    growth_direction: GrowthDirection,
    /// Logical pixels along the axis: the committed geometry's `paint_extent`.
    paint_extent: f64,
}

impl SliverFrame {
    /// The frame of a sliver laid out along these directions that committed a geometry of
    /// `paint_extent`.
    #[must_use]
    pub const fn new(
        axis_direction: AxisDirection,
        growth_direction: GrowthDirection,
        paint_extent: f64,
    ) -> Self {
        Self {
            axis_direction,
            growth_direction,
            paint_extent,
        }
    }

    /// The point in the sliver's paint coordinates that a hit `main` along the scroll axis and
    /// `cross` across it lands on. It inverts the rule [`child_paint_offset`] places a child by:
    /// where the axis and the growth direction do not point the same way up ([`right_way_up`]), the
    /// main axis runs back from the far edge of the paint extent. The cross position is a paint
    /// coordinate already.
    #[must_use]
    pub fn paint_position(self, main: f64, cross: f64) -> Point {
        let along = if right_way_up(self.axis_direction, self.growth_direction) {
            main
        } else {
            self.paint_extent - main
        };
        match self.axis_direction.axis() {
            Axis::Horizontal => Point::new(along, cross),
            Axis::Vertical => Point::new(cross, along),
        }
    }
}
