//! The rectangle a sliver can paint in at most, in its own paint coordinates.
//!
//! A sliver's paint extent is the slice the viewport shows; what a clip or a decoration of the
//! whole sliver covers is longer: the sliver's content laid along the main axis from where its
//! leading edge is now, scrolled off or not. [`MaxPaintRect`] is that rectangle, computed from the
//! constraints a layout saw and the geometry it committed, by the rule of Flutter 3.50.1's
//! `RenderSliver.getMaxPaintRect` (`rendering/sliver.dart`):
//!
//! - its main-axis length is the geometry's `max_paint_extent`, and where that is infinite (a
//!   sliver of endless content), `scroll_offset + cache_extent + cache_origin`, the part of the
//!   content the cache reaches: the geometry's cache extent and the constraints' offsets are
//!   finite, so the rectangle is too. Zero geometry, which Flutter answers with `Rect.zero`, has
//!   no length, so its rectangle is empty as well;
//! - its leading edge lies at minus the scroll offset, clamped to
//!   `0 ..= scroll_extent - max_scroll_obstruction_extent`, so a sliver that pins part of itself
//!   keeps that part inside the rectangle;
//! - its cross-axis length is the geometry's `cross_axis_extent` where the geometry claims one,
//!   and the constraints' otherwise;
//! - where the axis and the growth direction together point up or left, the rectangle is flipped
//!   about the paint extent, as a child is placed from the far edge there.
//!
//! The rectangle is a value of one layout: a reader keeps it with the pass that computed it, as
//! `RenderSliverClip` keeps the shape it builds over it and `RenderDecoratedSliver` the rectangle
//! its decoration covers.
//!
//! # The constraints a served geometry was computed under
//!
//! A pass-through sliver's child paints what the layout that computed its geometry placed, so a
//! rectangle over that geometry is placed by that layout's constraints. The walk hands a parent a
//! geometry from an earlier pass in one case: a layout-poisoned child is not laid out again under
//! the constraints it failed under, and the walk serves its parent the geometry the child last
//! committed, computed under other constraints (another scroll offset, say). The layout context
//! tells the parent only that its pass was degraded (`descendant_layout_degraded`), which the
//! child's failure in the pass, a descendant's failure and a served geometry all set, so
//! [`ComputedUnder`] keeps the constraints and the geometry of the pass that computed the
//! geometry last:
//!
//! - a pass that is not degraded computed its geometry: its constraints place it, and it is kept;
//! - a degraded pass that hands back the kept geometry is placed by the kept constraints, which
//!   is what the walk serves a poisoned child;
//! - a degraded pass that hands back zero geometry (the stand-in of a child that fails in the
//!   pass, which the pipeline does not paint) is placed by its own constraints and keeps the
//!   record, so a later pass that serves the child's committed geometry still finds it;
//! - any other degraded pass computed its geometry over a stand-in further down: its constraints
//!   place it, and it is kept.

use flui_foundation::geometry::{Axis, Rect};
use flui_rendering::constraints::{AxisDirection, SliverConstraints, SliverGeometry};

/// The rectangle a sliver can paint in at most, in its paint coordinates: see the module
/// documentation for the rule.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct MaxPaintRect(Rect);

impl MaxPaintRect {
    /// The rectangle of a sliver laid out under `constraints` that committed `geometry`.
    pub(crate) fn of(constraints: &SliverConstraints, geometry: &SliverGeometry) -> Self {
        let main = if geometry.max_paint_extent.is_infinite() {
            constraints.scroll_offset + geometry.cache_extent + constraints.cache_origin
        } else {
            geometry.max_paint_extent
        };
        // Flutter clamps with `clampDouble`, which asserts its bounds are ordered; an obstruction
        // longer than the scroll extent leaves the edge at zero here instead.
        let leading = constraints
            .scroll_offset
            .min(geometry.scroll_extent - geometry.max_scroll_obstruction_extent)
            .max(0.0);
        let cross = geometry
            .cross_axis_extent
            .unwrap_or(constraints.cross_axis_extent);
        // `0.0 - leading`, not `-leading`: a sliver at rest starts at 0, not at -0.
        let start = 0.0 - leading;
        let rect = match constraints.axis() {
            Axis::Horizontal => Rect::from_ltwh(start, 0.0, main, cross),
            Axis::Vertical => Rect::from_ltwh(0.0, start, cross, main),
        };
        let paint_extent = geometry.paint_extent;
        Self(
            match constraints
                .growth_direction
                .apply_to_axis_direction(constraints.axis_direction)
            {
                AxisDirection::LeftToRight | AxisDirection::TopToBottom => rect,
                AxisDirection::RightToLeft => Rect::from_ltrb(
                    paint_extent - rect.right(),
                    rect.top(),
                    paint_extent - rect.left(),
                    rect.bottom(),
                ),
                AxisDirection::BottomToTop => Rect::from_ltrb(
                    rect.left(),
                    paint_extent - rect.bottom(),
                    rect.right(),
                    paint_extent - rect.top(),
                ),
            },
        )
    }

    /// The rectangle.
    pub(crate) const fn rect(self) -> Rect {
        self.0
    }
}

/// The constraints and the geometry of the layout that last computed a sliver child's geometry,
/// kept by a pass-through sliver that places a rectangle over the geometry the walk hands it: see
/// the module documentation.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ComputedUnder(Option<(SliverConstraints, SliverGeometry)>);

impl ComputedUnder {
    /// The constraints `geometry` was computed under, handed back by a pass under `constraints`
    /// that `degraded` says a stand-in reached. Keeps the pair when the pass computed it.
    pub(crate) fn constraints(
        &mut self,
        constraints: SliverConstraints,
        geometry: SliverGeometry,
        degraded: bool,
    ) -> SliverConstraints {
        if degraded {
            if let Some((kept, kept_geometry)) = self.0
                && kept_geometry == geometry
            {
                return kept;
            }
            if geometry == SliverGeometry::ZERO {
                return constraints;
            }
        }
        self.0 = Some((constraints, geometry));
        constraints
    }
}
