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
//! has no typed answer for a served sliver geometry: it tells the parent only that its pass was
//! degraded (`descendant_layout_degraded`), which the child's failure in the pass, a deeper
//! descendant's failure and a served geometry all set, and a degraded child that is laid out
//! again can hand back a geometry equal to the one it committed before. [`ComputedUnder`] keeps
//! the constraints and the geometry of the last pass that computed one, and reads a pass as served
//! only after the order of events the walk produces for a poisoned child:
//!
//! - a degraded pass that hands back zero geometry (the stand-in of a child that fails in the
//!   pass, which the pipeline does not paint) is placed by its own constraints, keeps the record
//!   and arms it: the child failed, and a later pass under the constraints it failed under is
//!   served its committed geometry;
//! - a degraded pass of an armed record that hands back the kept geometry, under constraints that
//!   agree with the kept ones on the axis direction, the growth direction and the cross-axis
//!   extent, is placed by the kept constraints. A pass that changes any of those gives the
//!   poisoned child a fresh layout under the new constraints, so its geometry is the child's own;
//! - every other pass computed its geometry (over stand-ins further down, when it is degraded):
//!   its constraints place it, it is kept, and the record is disarmed. A child whose descendant
//!   stays poisoned hands back equal geometry at a new scroll offset or a new width without ever
//!   handing back zero, and is placed where it lays out.
//!
//! One order is still read as served without being served: an armed record whose child is
//! invalidated (which lifts its poison), laid out again at another scroll offset under the same
//! axis, growth and cross extent while a descendant of it fails, and hands back the kept geometry.
//! Telling it apart needs the walk to say which child geometry it served, which the sliver
//! layout context does not.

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
pub(crate) struct ComputedUnder(Option<Computed>);

/// One kept layout: its constraints, the geometry it computed, and whether a degraded pass has
/// since handed back zero geometry, after which the walk may serve that geometry again.
#[derive(Debug, Clone, Copy)]
struct Computed {
    constraints: SliverConstraints,
    geometry: SliverGeometry,
    armed: bool,
}

impl ComputedUnder {
    /// The constraints `geometry` was computed under, handed back by a pass under `constraints`
    /// that `degraded` says a stand-in reached. Keeps the pair when the pass computed it.
    pub(crate) fn constraints(
        &mut self,
        constraints: SliverConstraints,
        geometry: SliverGeometry,
        degraded: bool,
    ) -> SliverConstraints {
        if degraded && let Some(kept) = &mut self.0 {
            if geometry == SliverGeometry::ZERO {
                kept.armed = true;
                return constraints;
            }
            if kept.armed
                && kept.geometry == geometry
                && kept.constraints.axis_direction == constraints.axis_direction
                && kept.constraints.growth_direction == constraints.growth_direction
                && kept.constraints.cross_axis_extent == constraints.cross_axis_extent
            {
                return kept.constraints;
            }
        }
        self.0 = Some(Computed {
            constraints,
            geometry,
            armed: false,
        });
        constraints
    }
}

#[cfg(test)]
mod tests {
    use flui_rendering::constraints::{
        AxisDirection, GrowthDirection, SliverConstraints, SliverGeometry,
    };

    use super::ComputedUnder;

    /// Constraints at `scroll_offset` along `axis`, growing in `growth`, `cross` across.
    fn at(
        scroll_offset: f64,
        axis: AxisDirection,
        growth: GrowthDirection,
        cross: f64,
    ) -> SliverConstraints {
        SliverConstraints {
            axis_direction: axis,
            growth_direction: growth,
            scroll_offset,
            cross_axis_extent: cross,
            remaining_paint_extent: 100.0,
            viewport_main_axis_extent: 100.0,
            ..SliverConstraints::default()
        }
    }

    /// The order of events the walk produces for a poisoned child places the served geometry by
    /// the constraints that computed it; a pass that did not hand back zero first, or that
    /// changes the axis direction, the growth direction or the cross-axis extent, is placed by
    /// its own constraints. A pass that is not degraded is always its own.
    #[test]
    fn a_served_geometry_is_placed_by_the_constraints_that_computed_it() {
        use AxisDirection::{BottomToTop, TopToBottom};
        use GrowthDirection::{Forward, Reverse};
        let geometry = SliverGeometry::new(60.0, 40.0, 0.0);
        let computed = at(20.0, TopToBottom, Forward, 80.0);
        let later = |axis, growth, cross| at(50.0, axis, growth, cross);
        // (the constraints of the later pass, whether zero came first, the constraints placing it)
        let cases = [
            (later(TopToBottom, Forward, 80.0), true, computed),
            (
                later(TopToBottom, Forward, 80.0),
                false,
                later(TopToBottom, Forward, 80.0),
            ),
            (
                later(BottomToTop, Forward, 80.0),
                true,
                later(BottomToTop, Forward, 80.0),
            ),
            (
                later(TopToBottom, Reverse, 80.0),
                true,
                later(TopToBottom, Reverse, 80.0),
            ),
            (
                later(TopToBottom, Forward, 60.0),
                true,
                later(TopToBottom, Forward, 60.0),
            ),
        ];
        for (later, zero_first, expected) in cases {
            let mut kept = ComputedUnder::default();
            assert_eq!(kept.constraints(computed, geometry, false), computed);
            if zero_first {
                assert_eq!(
                    kept.constraints(later, SliverGeometry::ZERO, true),
                    later,
                    "zero geometry is placed where it is handed back"
                );
            }
            assert_eq!(
                kept.constraints(later, geometry, true),
                expected,
                "{later:?} after zero: {zero_first}"
            );
            assert_eq!(
                kept.constraints(later, geometry, false),
                later,
                "a pass that is not degraded is its own"
            );
        }
    }
}
