//! `RenderSliverMainAxisGroup` — places multiple sliver children in a linear
//! array along the main axis, composing their geometries into one sliver.
//!
//! # Layout
//!
//! Children are laid out one by one in growth-direction order; a child at or
//! above the top of the viewport receives a nonzero scroll offset telling it
//! where along the main axis to start; children after it are placed by the
//! space consumed so far. Pinned descendants (a pinned persistent header
//! positions itself at the viewport top regardless of scroll offset) are then
//! pulled back so every child paints within the group's own remaining scroll
//! extent — the group never lets a pinned child escape its bounds.
//!
//! Paint order is LAST child first, so earlier children (the pinned header
//! preceding its content) draw on top. Hit-testing walks first-to-last.

use flui_foundation::Variable;
use flui_foundation::geometry::{Axis, AxisDirection, Offset, Point, Rect, Size};
use flui_foundation::inspect::{Fields, Inspect};
use smallvec::{SmallVec, smallvec};

use flui_rendering::{
    constraints::{GrowthDirection, MovesAlong, SliverGeometry},
    context::{PaintContext, SliverHitTestContext, SliverLayoutContext},
    parent_data::SliverPhysicalParentData,
    traits::{PinnedBefore, RenderSliver},
};

use super::kept_place;

/// Inline capacity for per-child scratch offsets in [`RenderSliverMainAxisGroup`]:
/// groups of up to eight slivers lay out without touching the heap.
const INLINE_GROUP_CHILDREN: usize = 8;

/// Absolute values below this threshold collapse to zero, guarding the
/// running subtractions in the child constraint derivation against f64 drift.
const PRECISION_ERROR_TOLERANCE: f64 = flui_foundation::geometry::PRECISION_ERROR_TOLERANCE;

fn fix_precision_error(value: f64) -> f64 {
    if value.abs() < PRECISION_ERROR_TOLERANCE {
        0.0
    } else {
        value
    }
}

/// A sliver that lays out multiple sliver children sequentially along the
/// main axis and reports their composed geometry.
///
/// See the module docs for the layout contract and the paint/hit-test
/// ordering it guarantees.
#[derive(Clone)]
pub struct RenderSliverMainAxisGroup {
    /// Child count committed by the last layout — bounds the hit-test walk
    /// (the hit context carries no child count of its own).
    laid_out_child_count: usize,
    /// Effective axis direction (axis direction with growth direction applied)
    /// committed by the last layout, used to push each overlapped child's
    /// leading clip edge in [`RenderSliver::describe_approximate_paint_clip`].
    effective_direction: AxisDirection,
    /// The growth direction the last layout walked the children in.
    growth_direction: GrowthDirection,
    /// Per-child leading-edge clip inset from the group's leading edge, set
    /// when a preceding pinned or returning floating child overlaps that child.
    child_clip_corrections: SmallVec<[f64; INLINE_GROUP_CHILDREN]>,
}

impl Default for RenderSliverMainAxisGroup {
    fn default() -> Self {
        Self {
            laid_out_child_count: 0,
            effective_direction: AxisDirection::TopToBottom,
            growth_direction: GrowthDirection::Forward,
            child_clip_corrections: SmallVec::new(),
        }
    }
}

impl RenderSliverMainAxisGroup {
    /// Creates an empty group; children arrive through the render tree.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl std::fmt::Debug for RenderSliverMainAxisGroup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RenderSliverMainAxisGroup")
            .field("laid_out_children", &self.laid_out_child_count)
            .finish_non_exhaustive()
    }
}

impl Inspect for RenderSliverMainAxisGroup {
    fn kind(&self) -> &'static str {
        "RenderSliverMainAxisGroup"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl RenderSliver for RenderSliverMainAxisGroup {
    type Arity = Variable;
    type ParentData = SliverPhysicalParentData;

    /// The children laid out before this one, which are the later ones where the group grows in
    /// reverse.
    fn pinned_before_child(
        &self,
        child_slot: usize,
        _parent_data: Option<&SliverPhysicalParentData>,
    ) -> PinnedBefore {
        PinnedBefore::Children(match self.growth_direction {
            GrowthDirection::Forward => 0..child_slot,
            GrowthDirection::Reverse => child_slot + 1..self.laid_out_child_count,
        })
    }

    fn inspect_layout(&self, out: &mut Fields<'_>) {
        out.field("laid_out_children", &self.laid_out_child_count);
    }

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Variable, SliverPhysicalParentData>,
    ) -> flui_rendering::RenderResult<SliverGeometry> {
        let constraints = *ctx.constraints();
        let child_count = ctx.child_count();
        self.laid_out_child_count = child_count;
        self.growth_direction = constraints.growth_direction;
        self.child_clip_corrections.clear();

        if child_count == 0 {
            return Ok(SliverGeometry::ZERO);
        }

        let mut scroll_offset = 0.0_f64;
        let mut layout_offset = 0.0_f64;
        let mut max_paint_extent = 0.0_f64;
        let mut paint_offset = constraints.overlap;
        let mut max_scroll_obstruction_extent = 0.0_f64;
        let mut cache_origin = constraints.cache_origin;
        let mut remaining_cache_extent = constraints.remaining_cache_extent;

        // Per-child main-axis paint offsets, committed after the correction
        // passes below.
        let mut child_paint_offsets: SmallVec<[f64; INLINE_GROUP_CHILDREN]> =
            smallvec![0.0_f64; child_count];
        let mut child_paint_extents: SmallVec<[f64; INLINE_GROUP_CHILDREN]> =
            smallvec![0.0_f64; child_count];
        let mut child_overflows = false;
        let mut moves = MovesAlong::FREELY;
        let mut pinned_extent = 0.0_f64;
        let mut child_clip_corrections: SmallVec<[f64; INLINE_GROUP_CHILDREN]> =
            smallvec![0.0_f64; child_count];

        for walked in 0..child_count {
            let index = match constraints.growth_direction {
                GrowthDirection::Forward => walked,
                GrowthDirection::Reverse => child_count - 1 - walked,
            };
            let before_offset_paint_extent =
                self.calculate_paint_offset(&constraints, 0.0, scroll_offset);

            let child_scroll_offset = (constraints.scroll_offset - scroll_offset).max(0.0);
            let corrected_cache_origin = cache_origin.max(-child_scroll_offset);
            let cache_extent_correction = cache_origin - corrected_cache_origin;

            let mut child_constraints = constraints;
            child_constraints.scroll_offset = child_scroll_offset;
            child_constraints.cache_origin = corrected_cache_origin;
            let child_overlap =
                fix_precision_error(paint_offset - before_offset_paint_extent).max(0.0);
            child_constraints.overlap = child_overlap;
            if child_overlap > 0.0 {
                child_clip_corrections[index] = before_offset_paint_extent + child_overlap;
            }
            child_constraints.remaining_paint_extent = fix_precision_error(
                constraints.remaining_paint_extent - before_offset_paint_extent,
            )
            .max(0.0);
            child_constraints.remaining_cache_extent =
                fix_precision_error(remaining_cache_extent + cache_extent_correction).max(0.0);
            child_constraints.preceding_scroll_extent =
                scroll_offset + constraints.preceding_scroll_extent;
            child_constraints.edge_distance = constraints.edge_distance + scroll_offset;
            child_constraints.preceding_obstruction =
                constraints.preceding_obstruction + pinned_extent;
            // A group clips what its children would leave behind of themselves.
            child_constraints.starts_viewport = false;

            let child_geometry = ctx.layout_child(index, child_constraints)?;

            // A correction propagates upward unchanged; the viewport reruns
            // layout with the corrected offset (`RenderSliverPadding` does
            // the same).
            if let Some(correction) = child_geometry.scroll_offset_correction {
                return Ok(SliverGeometry::scroll_offset_correction(correction));
            }

            child_overflows |= child_geometry.has_visual_overflow;
            moves = moves.and(child_geometry.moves_along);
            pinned_extent += child_geometry.pinned_extent;
            let child_paint_offset = layout_offset + child_geometry.paint_origin;
            child_paint_offsets[index] = if child_geometry.visible || child_scroll_offset > 0.0 {
                child_paint_offset
            } else {
                // It is not reached yet: a scroll brings it in from where it stands in the content.
                scroll_offset - constraints.scroll_offset
            };
            child_paint_extents[index] = child_geometry.paint_extent;

            scroll_offset += child_geometry.scroll_extent;
            layout_offset += child_geometry.layout_extent;
            max_paint_extent += child_geometry.max_paint_extent;
            max_scroll_obstruction_extent += child_geometry.max_scroll_obstruction_extent;
            paint_offset = paint_offset.max(child_paint_offset + child_geometry.paint_extent);

            if child_geometry.cache_extent != 0.0 {
                remaining_cache_extent = fix_precision_error(
                    remaining_cache_extent - child_geometry.cache_extent + cache_extent_correction,
                )
                .max(0.0);
                cache_origin = (corrected_cache_origin + child_geometry.cache_extent).min(0.0);
            }

            debug_assert!(
                walked + 1 == child_count || max_paint_extent.is_finite(),
                "unreachable sliver: a sliver follows a sliver with an \
             infinite max paint extent"
            );
        }

        // Pull pinned children (and any child painting past the group's
        // remaining scroll extent) back inside the group's bounds.
        let remaining_extent = (scroll_offset - constraints.scroll_offset).max(0.0);
        // The end of the group pushes its pinned children off: there they are at another place in it.
        if max_scroll_obstruction_extent > 0.0 {
            let ends = constraints.edge_distance + scroll_offset;
            let pushes = ends - constraints.preceding_obstruction - max_scroll_obstruction_extent;
            moves = moves.and(kept_place::moves_outside(&constraints, pushes, ends));
        }
        if paint_offset > remaining_extent {
            let pinned_children_overflow =
                max_scroll_obstruction_extent > remaining_extent - constraints.overlap;
            let paint_correction = paint_offset - remaining_extent;
            paint_offset = remaining_extent;
            for index in 0..child_count {
                let child_paint_end = child_paint_offsets[index] + child_paint_extents[index];
                let child_is_pinned = ctx
                    .child_geometry(index)
                    .is_some_and(|g| g.visible && g.max_scroll_obstruction_extent > 0.0);
                if child_paint_end > remaining_extent
                    || (pinned_children_overflow && child_is_pinned)
                {
                    child_paint_offsets[index] -= paint_correction;
                }
                if child_clip_corrections[index] > 0.0 {
                    child_clip_corrections[index] =
                        (child_clip_corrections[index] - paint_correction).max(0.0);
                }
            }
        }

        let cache_extent = self.calculate_cache_offset(&constraints, 0.0, scroll_offset);
        let paint_extent = paint_offset.clamp(0.0, constraints.remaining_paint_extent);

        // Reversed effective axes (up/left) place each child from the far
        // edge — a final pass, run after `paint_extent` is known.
        let effective_direction = constraints
            .growth_direction
            .apply_to_axis_direction(constraints.axis_direction);
        let reversed = effective_direction.is_reversed();
        for index in 0..child_count {
            let main = if reversed {
                paint_extent - child_paint_offsets[index] - child_paint_extents[index]
            } else {
                child_paint_offsets[index]
            };
            let offset = match constraints.axis() {
                Axis::Vertical => Offset::new(0.0, main),
                Axis::Horizontal => Offset::new(main, 0.0),
            };
            ctx.position_child(index, offset);
        }

        self.effective_direction = effective_direction;
        self.child_clip_corrections = child_clip_corrections;

        Ok(SliverGeometry::new(scroll_offset, paint_extent, 0.0)
            .with_max_paint_extent(max_paint_extent)
            .with_max_scroll_obstruction(max_scroll_obstruction_extent)
            // What a group pins leaves with it.
            .with_pinned_extent(0.0)
            .with_cache_extent(cache_extent)
            .with_visual_overflow(
                child_overflows
                    || scroll_offset > constraints.remaining_paint_extent
                    || constraints.scroll_offset > 0.0,
            )
            .with_moves_along(moves))
    }

    /// Paint LAST child first so earlier children draw on top — a pinned
    /// header preceding its content must overlap it. A per-child
    /// `geometry.visible` gate is NOT restated here: FLUI's paint pipeline
    /// already skips any sliver whose committed geometry is invisible
    /// (`pipeline/owner/paint.rs`), and the harness paint-cull test pins
    /// that contract for this group.
    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        ctx.paint_children_reverse();
    }

    /// First-to-last child walk, stopping at the first hit. Positions resolve from the offsets layout
    /// committed; the walk is bounded by the children the last layout
    /// committed (the hit context carries no child count of its own).
    fn hit_test_children(
        &self,
        ctx: &mut SliverHitTestContext<'_, Variable, SliverPhysicalParentData>,
    ) -> bool {
        for index in 0..self.laid_out_child_count {
            if ctx.hit_test_child_at_layout_offset(index) {
                return true;
            }
        }
        false
    }

    fn describe_approximate_paint_clip(&self, child_slot: usize, size: Size) -> Option<Rect> {
        let correction = self
            .child_clip_corrections
            .get(child_slot)
            .copied()
            .unwrap_or(0.0);
        if correction <= 0.0 {
            return None;
        }
        let clip = Rect::from_origin_size(Point::ZERO, size);
        let (mut left, mut top) = (clip.min.x, clip.min.y);
        let (mut right, mut bottom) = (clip.max.x, clip.max.y);
        match self.effective_direction {
            AxisDirection::TopToBottom => top = (top + correction).min(bottom),
            AxisDirection::BottomToTop => bottom = (bottom - correction).max(top),
            AxisDirection::LeftToRight => left = (left + correction).min(right),
            AxisDirection::RightToLeft => right = (right - correction).max(left),
        }
        Some(Rect::from_ltrb(left, top, right, bottom))
    }
}

// A vertical group of two fixed-extent slivers must compose their scroll
// extents and lay the second past the first — covered by the render-object
// harness in `crates/flui-objects/tests/render_object_harness.rs` (catalog
// row + `harness_sliver_main_axis_group_composes_scroll_extents_and_places_children`).
