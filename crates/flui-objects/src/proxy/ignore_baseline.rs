//! [`RenderIgnoreBaseline`] — hides its child's baseline from the parent.
//!
//! A pure proxy in every other respect: it lays the child out under its own
//! constraints, adopts the child's size, paints and hit-tests straight
//! through, and forwards all four intrinsics. Only the two baseline queries
//! are answered `None`.
//!
//! # What it is for
//!
//! A baseline-aligning parent — a `RenderFlex` row with
//! `CrossAxisAlignment::Baseline` — shifts each child down so their baselines
//! meet, and sizes itself to the tallest ascent plus the deepest descent. A
//! child with a large font therefore drags the whole row taller and pushes its
//! siblings down. Wrapping that child here takes it out of the baseline
//! computation: the parent sees no baseline, so it neither aligns the child
//! nor lets it grow the row, and the child sits flush at the cross start.

use flui_foundation::Single;
use flui_foundation::geometry::{Offset, Size};

use flui_rendering::{
    constraints::BoxConstraints,
    context::{BoxDryBaselineContext, BoxHitTestContext, BoxLayoutContext, PaintContext},
    parent_data::BoxParentData,
    traits::{RenderBox, TextBaseline},
};

/// Excludes its child from the parent's baseline computation.
///
/// Layout, paint, hit-testing and intrinsics pass straight through to the
/// child; both baseline queries answer `None` regardless of what the child
/// reports, so a baseline-aligning parent treats this subtree as having no
/// baseline at all.
#[derive(Debug, Clone, Default)]
pub struct RenderIgnoreBaseline;

impl RenderIgnoreBaseline {
    /// Creates a baseline-hiding proxy.
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

impl flui_foundation::inspect::Inspect for RenderIgnoreBaseline {
    fn kind(&self) -> &'static str {
        "RenderIgnoreBaseline"
    }

    fn inspect(&self, _out: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for RenderIgnoreBaseline {
    type Arity = Single;
    type ParentData = BoxParentData;

    /// `hit_test` misses outside the size before anything else, and the type
    /// has no hit-test transform or expanded hit area (ADR-0440).
    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let constraints = *ctx.constraints();
        if ctx.child_count() > 0 {
            ctx.layout_child(0, constraints)
        } else {
            Ok(constraints.smallest())
        }
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Single>) {
        ctx.paint_child();
    }

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Single, BoxParentData>) -> bool {
        if !ctx.is_within_own_size() {
            return false;
        }
        ctx.hit_test_child_at_offset(0, Offset::ZERO)
    }

    /// Always `None` — this is the whole point of the type. The child's own
    /// baseline is deliberately not forwarded.
    fn compute_distance_to_actual_baseline(
        &self,
        _baseline: TextBaseline,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        Ok(None)
    }

    /// Always `None`, for the same reason as the live query — a dry pass that
    /// forwarded the child's baseline would let a baseline-aligning parent
    /// size itself around a baseline that layout then refuses to report.
    fn compute_dry_baseline(
        &self,
        _constraints: BoxConstraints,
        _baseline: TextBaseline,
        _ctx: &mut BoxDryBaselineContext<'_>,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        Ok(None)
    }

    flui_rendering::forward_single_child_intrinsics!();

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        ctx: &mut flui_rendering::context::BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        flui_rendering::context::proxy_queries::forward_dry_layout(constraints, ctx)
    }
}
