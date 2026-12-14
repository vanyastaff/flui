//! RenderRepaintBoundary — marks a repaint boundary for paint caching.
//!
//! A pure proxy render object (single-child, pass-through layout) whose sole
//! purpose is to return `true` from [`is_repaint_boundary`] so the pipeline
//! allocates a dedicated compositing layer for this subtree.  When the child
//! tree needs repainting, only this subtree's layer is invalidated — siblings
//! and ancestors keep their cached paint results.
//!
//! [`is_repaint_boundary`]: flui_rendering::traits::RenderObject::is_repaint_boundary

use flui_foundation::Single;
use flui_foundation::geometry::{Offset, Size};

use flui_rendering::{
    context::{BoxHitTestContext, BoxLayoutContext, PaintContext},
    parent_data::BoxParentData,
    traits::RenderBox,
};

/// A render object that marks its subtree as a repaint boundary.
///
/// `RenderRepaintBoundary` is a pure proxy: single-child, pass-through
/// layout, no visual effect of its own.  Its sole purpose is the
/// `is_repaint_boundary() → true` override that tells the pipeline to cache
/// the painted subtree on a dedicated compositing layer.
///
/// # Debug Metrics
///
/// A `paint_count` counter is available for diagnostics.  Increment it via
/// [`increment_paint_count`](Self::increment_paint_count) each time the
/// pipeline repaints this boundary.
///
/// # Implementation Note
///
/// This type implements `RenderBox` and overrides `is_repaint_boundary` and
/// `always_needs_compositing` — hooks added to `RenderBox` so the blanket
/// `impl RenderObject<BoxProtocol> for T where T: RenderBox` forwards them
/// to the concrete type without requiring direct protocol-trait access.
#[derive(Debug, Clone, Default)]
pub struct RenderRepaintBoundary {
    /// Debug metric: number of times this subtree was repainted.
    paint_count: u32,
    /// Whether a child was attached at the last layout — gates hit-testing
    /// (a childless boundary must not absorb hits).
    has_child: bool,
}

impl RenderRepaintBoundary {
    /// Creates a new repaint boundary.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the number of times this subtree has been repainted.
    pub fn paint_count(&self) -> u32 {
        self.paint_count
    }

    /// Increments the repaint counter (saturating at `u32::MAX`).
    pub fn increment_paint_count(&mut self) {
        self.paint_count = self.paint_count.saturating_add(1);
    }
}

impl flui_foundation::inspect::Inspect for RenderRepaintBoundary {
    fn kind(&self) -> &'static str {
        "RenderRepaintBoundary"
    }

    fn inspect(&self, _out: &mut flui_foundation::inspect::Fields<'_>) {}
}

// ============================================================================
// RenderBox impl
// ============================================================================

impl RenderBox for RenderRepaintBoundary {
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
            self.has_child = true;
            // Pass-through: layout child with same constraints, adopt child size.
            ctx.layout_child(0, constraints)
        } else {
            self.has_child = false;
            // No child — take minimum size.
            Ok(constraints.smallest())
        }
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Single>) {
        // No visual effect of its own — splice the child in order. The
        // boundary split (OffsetLayer + rebase to ZERO) is the paint
        // walk's job, keyed off `is_repaint_boundary()`.
        ctx.paint_child();
    }

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Single, BoxParentData>) -> bool {
        // Pure pass-through (the boundary is hit iff its child is hit). Without this override the
        // trait default `is_within_own_size()` would absorb the hit on the
        // boundary itself and never recurse — blocking the entire subtree from
        // receiving pointer events.
        if !ctx.is_within_own_size() {
            return false;
        }
        self.has_child && ctx.hit_test_child_at_offset(0, Offset::ZERO)
    }

    // === Optimization boundaries (the KEY overrides) ========================

    fn is_repaint_boundary(&self) -> bool {
        true
    }

    fn always_needs_compositing(&self) -> bool {
        true
    }

    // === Query pass-through =================================================

    flui_rendering::forward_single_child_box_queries!();
}

// ============================================================================
// Tests
// ============================================================================
