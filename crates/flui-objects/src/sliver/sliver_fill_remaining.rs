//! `SliverFillRemaining` render objects — single Box child slivers that fill
//! remaining viewport space.
//!
//! The scroll-body variant sizes directly from paint extent. The non-scroll
//! variants query the Box child's max intrinsic main-axis extent through the
//! Sliver -> Box intrinsic bridge and derive geometry from that extent (with
//! and without overscroll).

use flui_foundation::Single;
use flui_foundation::geometry::Offset;
use flui_foundation::inspect::{Fields, Inspect};
use flui_rendering::constraints::AxisDirection::{
    BottomToTop, LeftToRight, RightToLeft, TopToBottom,
};

use flui_rendering::{
    constraints::{SliverConstraints, SliverGeometry},
    context::{PaintContext, SliverHitTestContext, SliverLayoutContext},
    parent_data::SliverPhysicalParentData,
    traits::RenderSliver,
};

/// A Sliver-protocol adapter that sizes one non-scrollable Box child to fill
/// the remaining viewport space, but expands to the child's intrinsic extent
/// when the child is larger.
///
/// 2B field dedup: `constraints` and `geometry` live solely on
/// `RenderState<SliverProtocol>` for every fill-remaining variant in this
/// module. `perform_layout` returns its geometry directly; the
/// `child_main_axis_position` hook receives the incoming `SliverConstraints`
/// as an argument; the paint/hit gates are owned by the pipeline driver.
#[derive(Debug, Clone)]
pub struct RenderSliverFillRemaining;

impl RenderSliverFillRemaining {
    /// Creates a non-scroll fill-remaining sliver with no laid-out geometry yet.
    #[inline]
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl Default for RenderSliverFillRemaining {
    fn default() -> Self {
        Self::new()
    }
}

// Geometry-only fill: no configurable fields. Committed geometry is layered
// onto the node by the tree walk.
impl Inspect for RenderSliverFillRemaining {
    fn kind(&self) -> &'static str {
        "RenderSliverFillRemaining"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderSliver for RenderSliverFillRemaining {
    type Arity = Single;
    type ParentData = SliverPhysicalParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Single, Self::ParentData>,
    ) -> flui_rendering::RenderResult<SliverGeometry> {
        let constraints = *ctx.constraints();
        let mut extent =
            (constraints.viewport_main_axis_extent - constraints.preceding_scroll_extent).max(0.0);

        if ctx.child_count() > 0 {
            let child_extent = child_max_intrinsic_main_extent(ctx, &constraints)?;
            extent = extent.max(child_extent);
            ctx.layout_box_child(0, constraints.as_box_constraints(extent, extent, None))?;
        }

        let painted_child_size = self.calculate_paint_offset(&constraints, 0.0, extent);
        let cache_extent = self.calculate_cache_offset(&constraints, 0.0, extent);
        let geometry = SliverGeometry::new(extent, painted_child_size, 0.0)
            .with_max_paint_extent(extent)
            .with_cache_extent(cache_extent)
            .with_visual_overflow(
                extent > constraints.remaining_paint_extent || constraints.scroll_offset > 0.0,
            );
        if ctx.child_count() > 0 {
            ctx.position_child(0, child_paint_offset(&constraints, &geometry));
        }
        Ok(geometry)
    }

    fn child_main_axis_position(
        &self,
        constraints: &SliverConstraints,
        _child: &dyn flui_rendering::traits::RenderObject<flui_rendering::protocol::SliverProtocol>,
    ) -> f64 {
        -constraints.scroll_offset
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Single>) {
        ctx.paint_child();
    }

    fn hit_test(&self, ctx: &mut SliverHitTestContext<'_, Single, Self::ParentData>) -> bool {
        ctx.hit_test_child_at_layout_offset(0)
    }
}

/// Non-scroll fill-remaining sliver that also includes overscroll in its
/// maximum paint extent.
#[derive(Debug, Clone)]
pub struct RenderSliverFillRemainingAndOverscroll;

impl RenderSliverFillRemainingAndOverscroll {
    /// Creates an overscroll-aware fill-remaining sliver.
    #[inline]
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl Default for RenderSliverFillRemainingAndOverscroll {
    fn default() -> Self {
        Self::new()
    }
}

// Geometry-only fill: no configurable fields (see above).
impl Inspect for RenderSliverFillRemainingAndOverscroll {
    fn kind(&self) -> &'static str {
        "RenderSliverFillRemainingAndOverscroll"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderSliver for RenderSliverFillRemainingAndOverscroll {
    type Arity = Single;
    type ParentData = SliverPhysicalParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Single, Self::ParentData>,
    ) -> flui_rendering::RenderResult<SliverGeometry> {
        let constraints = *ctx.constraints();
        let mut extent =
            (constraints.viewport_main_axis_extent - constraints.preceding_scroll_extent).max(0.0);
        let mut max_extent =
            (constraints.remaining_paint_extent - constraints.overlap.min(0.0)).max(0.0);
        if ctx.child_count() > 0 {
            let child_extent = child_max_intrinsic_main_extent(ctx, &constraints)?;
            extent = extent.max(child_extent);
            max_extent = max_extent.max(extent);
            // Lay the child out; its measured main-axis size is not used for
            // positioning — the offset is derived from geometry.scroll_extent
            // (see below), matching the sibling fill slivers.
            ctx.layout_box_child(0, constraints.as_box_constraints(extent, max_extent, None))?;
        }

        let painted_child_size = max_extent.min(constraints.remaining_paint_extent);
        let cache_extent = self.calculate_cache_offset(&constraints, 0.0, extent);
        let geometry = SliverGeometry::new(extent, painted_child_size, 0.0)
            .with_max_paint_extent(max_extent)
            .with_cache_extent(cache_extent)
            .with_visual_overflow(
                extent > constraints.remaining_paint_extent || constraints.scroll_offset > 0.0,
            );
        if ctx.child_count() > 0 {
            // Position via geometry.scroll_extent, NOT the measured child extent.
            // The reverse axis uses paint extent + scroll offset - scroll
            // extent; using the (overscrolled) measured size mispositioned the
            // child. This is the same helper the sibling fill slivers use.
            ctx.position_child(0, child_paint_offset(&constraints, &geometry));
        }
        Ok(geometry)
    }

    fn child_main_axis_position(
        &self,
        constraints: &SliverConstraints,
        _child: &dyn flui_rendering::traits::RenderObject<flui_rendering::protocol::SliverProtocol>,
    ) -> f64 {
        -constraints.scroll_offset
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Single>) {
        ctx.paint_child();
    }

    fn hit_test(&self, ctx: &mut SliverHitTestContext<'_, Single, Self::ParentData>) -> bool {
        ctx.hit_test_child_at_layout_offset(0)
    }
}

/// A Sliver-protocol adapter that sizes one Box child to the remaining paint
/// extent of the viewport.
#[derive(Debug, Clone)]
pub struct RenderSliverFillRemainingWithScrollable;

impl RenderSliverFillRemainingWithScrollable {
    /// Creates a fill-remaining sliver with no laid-out geometry yet.
    #[inline]
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl Default for RenderSliverFillRemainingWithScrollable {
    fn default() -> Self {
        Self::new()
    }
}

// Geometry-only fill: no configurable fields (see above).
impl Inspect for RenderSliverFillRemainingWithScrollable {
    fn kind(&self) -> &'static str {
        "RenderSliverFillRemainingWithScrollable"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderSliver for RenderSliverFillRemainingWithScrollable {
    type Arity = Single;
    type ParentData = SliverPhysicalParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Single, Self::ParentData>,
    ) -> flui_rendering::RenderResult<SliverGeometry> {
        let constraints = *ctx.constraints();
        let extent = constraints.remaining_paint_extent - constraints.overlap.min(0.0);
        let cache_extent =
            self.calculate_cache_offset(&constraints, 0.0, constraints.viewport_main_axis_extent);

        let child_main_extent = if ctx.child_count() > 0 {
            let max_extent = if extent == 0.0 && cache_extent > 0.0 {
                cache_extent
            } else {
                extent
            };
            let size =
                ctx.layout_box_child(0, constraints.as_box_constraints(extent, max_extent, None))?;
            Some(match constraints.axis_direction.axis() {
                flui_foundation::geometry::Axis::Horizontal => size.width,
                flui_foundation::geometry::Axis::Vertical => size.height,
            })
        } else {
            None
        };

        let painted_child_size = self.calculate_paint_offset(&constraints, 0.0, extent);
        let geometry = SliverGeometry::new(
            constraints.viewport_main_axis_extent,
            painted_child_size,
            0.0,
        )
        .with_max_paint_extent(extent)
        .with_cache_extent(cache_extent)
        .with_visual_overflow(
            extent > constraints.remaining_paint_extent || constraints.scroll_offset > 0.0,
        );
        // The child is the remaining extent long, not the viewport-long scroll
        // extent, so a reversed axis anchors it by its own extent: the mirror of
        // the forward axis's `-scroll_offset`. Flutter 3.50.1's
        // `setChildParentData` anchors by the scroll extent and leaves the child
        // off its strip on a reversed axis.
        if let Some(child_main_extent) = child_main_extent {
            ctx.position_child(
                0,
                child_paint_offset_for_extent(&constraints, &geometry, child_main_extent),
            );
        }
        Ok(geometry)
    }

    fn child_main_axis_position(
        &self,
        constraints: &SliverConstraints,
        _child: &dyn flui_rendering::traits::RenderObject<flui_rendering::protocol::SliverProtocol>,
    ) -> f64 {
        -constraints.scroll_offset
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Single>) {
        ctx.paint_child();
    }

    fn hit_test(&self, ctx: &mut SliverHitTestContext<'_, Single, Self::ParentData>) -> bool {
        ctx.hit_test_child_at_layout_offset(0)
    }
}

fn child_max_intrinsic_main_extent(
    ctx: &mut SliverLayoutContext<'_, Single, SliverPhysicalParentData>,
    constraints: &SliverConstraints,
) -> flui_rendering::RenderResult<f64> {
    match constraints.axis_direction.axis() {
        flui_foundation::geometry::Axis::Horizontal => {
            ctx.box_child_max_intrinsic_width(0, constraints.cross_axis_extent)
        }
        flui_foundation::geometry::Axis::Vertical => {
            ctx.box_child_max_intrinsic_height(0, constraints.cross_axis_extent)
        }
    }
}

#[inline]
fn child_paint_offset(constraints: &SliverConstraints, geometry: &SliverGeometry) -> Offset {
    child_paint_offset_for_extent(constraints, geometry, geometry.scroll_extent)
}

#[inline]
fn child_paint_offset_for_extent(
    constraints: &SliverConstraints,
    geometry: &SliverGeometry,
    child_main_extent: f64,
) -> Offset {
    match constraints
        .growth_direction
        .apply_to_axis_direction(constraints.axis_direction)
    {
        TopToBottom => Offset::new(0.0, -constraints.scroll_offset),
        LeftToRight => Offset::new(-constraints.scroll_offset, 0.0),
        BottomToTop => Offset::new(
            0.0,
            geometry.paint_extent + constraints.scroll_offset - child_main_extent,
        ),
        RightToLeft => Offset::new(
            geometry.paint_extent + constraints.scroll_offset - child_main_extent,
            0.0,
        ),
    }
}
