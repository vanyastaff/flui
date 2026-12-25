//! `RenderAlign` — positions a single child according to an [`Alignment`].
//!
//! Stores a **resolved** [`Alignment`] (not `AlignmentGeometry`): the widget
//! that configures it resolves a directional alignment against the ambient
//! reading direction first, as `flui-widgets`' `Align` does.
//!
//! Width and height factors are optional multipliers that control how much of
//! the parent's space this object claims when an axis is unconstrained.  See
//! [`positioned_box_size`].

use flui_foundation::Single;
use flui_foundation::geometry::Size;
use flui_painting::Alignment;

use crate::layout::shifted_box::AligningShiftedBox;
use flui_rendering::{
    constraints::BoxConstraints,
    context::{
        BoxDryBaselineContext, BoxDryLayoutContext, BoxHitTestContext, BoxIntrinsicsContext,
        BoxLayoutContext,
    },
    parent_data::BoxParentData,
    traits::{RenderBox, TextBaseline},
};

// ============================================================================
// Helper — shared by RenderAlign and RenderCenter
// ============================================================================

/// `extent × factor` (an unset factor is `1.0`), saturated at `f64::MAX`: a
/// finite factor over a finite extent can overflow the product, and a box
/// must never publish non-finite geometry.
fn scaled_extent(extent: f64, factor: Option<f64>) -> f64 {
    (extent * factor.unwrap_or(1.0)).min(f64::MAX)
}

/// Computes the parent size for a positioned box (Align / Center).
///
/// Sizing branches:
///
/// - `shrink_width = width_factor.is_some() || max_width.is_infinite()`
///   → shrinking: `width = child_width * width_factor.unwrap_or(1.0)`;
///   → expanding: `width = f64::INFINITY` (clamped by `constrain`).
/// - Same logic for height.
///
/// This is the single canonical source for both live layout and dry-layout so
/// the two never drift.
pub(crate) fn positioned_box_size(
    constraints: &BoxConstraints,
    child_size: Size,
    width_factor: Option<f64>,
    height_factor: Option<f64>,
) -> Size {
    let shrink_width = width_factor.is_some() || constraints.max_width.is_infinite();
    let shrink_height = height_factor.is_some() || constraints.max_height.is_infinite();

    let width = if shrink_width {
        scaled_extent(child_size.width, width_factor)
    } else {
        f64::INFINITY
    };
    let height = if shrink_height {
        scaled_extent(child_size.height, height_factor)
    } else {
        f64::INFINITY
    };
    constraints.constrain(Size::new(width, height))
}

/// Computes the no-child size for a positioned box.
///
/// When there is no child, a shrinking axis is `0` and an expanding axis is
/// infinite (clamped by `constrain`).
pub(crate) fn positioned_box_size_no_child(
    constraints: &BoxConstraints,
    width_factor: Option<f64>,
    height_factor: Option<f64>,
) -> Size {
    let shrink_width = width_factor.is_some() || constraints.max_width.is_infinite();
    let shrink_height = height_factor.is_some() || constraints.max_height.is_infinite();
    constraints.constrain(Size::new(
        if shrink_width { 0.0 } else { f64::INFINITY },
        if shrink_height { 0.0 } else { f64::INFINITY },
    ))
}

// ============================================================================
// RenderAlign
// ============================================================================

/// A render object that positions its child according to an [`Alignment`].
///
/// By default expands to fill the parent in both axes.  If a factor is set,
/// or the axis is unconstrained, the object shrinks to `child_size * factor`
/// (or `child_size * 1.0 = child_size` when only the unbounded flag fires).
///
/// Factors must be `>= 0.0` (asserted in debug builds).
#[derive(Debug, Clone)]
pub struct RenderAlign {
    inner: AligningShiftedBox,
    width_factor: Option<f64>,
    height_factor: Option<f64>,
}

impl RenderAlign {
    /// Creates a new `RenderAlign` with the given resolved alignment.
    pub fn new(alignment: Alignment) -> Self {
        Self {
            inner: AligningShiftedBox::new(alignment),
            width_factor: None,
            height_factor: None,
        }
    }

    /// Sets a width factor (`>= 0.0`).
    ///
    /// When set, the object's width becomes `child_width * factor` rather than
    /// expanding to the parent's max width.
    #[must_use]
    pub fn with_width_factor(mut self, factor: f64) -> Self {
        debug_assert!(factor >= 0.0, "width_factor must be >= 0.0 (got {factor})");
        self.width_factor = Some(factor);
        self
    }

    /// Sets a height factor (`>= 0.0`).
    ///
    /// When set, the object's height becomes `child_height * factor` rather
    /// than expanding to the parent's max height.
    #[must_use]
    pub fn with_height_factor(mut self, factor: f64) -> Self {
        debug_assert!(factor >= 0.0, "height_factor must be >= 0.0 (got {factor})");
        self.height_factor = Some(factor);
        self
    }

    /// Returns the width factor.
    pub fn width_factor(&self) -> Option<f64> {
        self.width_factor
    }

    /// Returns the height factor.
    pub fn height_factor(&self) -> Option<f64> {
        self.height_factor
    }

    /// Updates all widget-owned layout configuration without replacing
    /// layout-computed child offsets or baseline caches.
    pub fn update_configuration(
        &mut self,
        alignment: Alignment,
        width_factor: Option<f64>,
        height_factor: Option<f64>,
    ) -> flui_rendering::RenderUpdateImpact {
        let alignment_changed = self.inner.set_alignment(alignment);
        let changed = alignment_changed
            || self.width_factor != width_factor
            || self.height_factor != height_factor;
        self.width_factor = width_factor;
        self.height_factor = height_factor;
        if changed {
            flui_rendering::RenderUpdateImpact::LAYOUT
        } else {
            flui_rendering::RenderUpdateImpact::NONE
        }
    }
}

impl flui_foundation::inspect::Inspect for RenderAlign {
    fn kind(&self) -> &'static str {
        "RenderAlign"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("width_factor", &self.width_factor);
        out.field("height_factor", &self.height_factor);
    }
}

impl RenderBox for RenderAlign {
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
            let child_size = ctx.layout_single_child_loose()?;
            let parent_size = positioned_box_size(
                &constraints,
                child_size,
                self.width_factor,
                self.height_factor,
            );
            self.inner.align_child(ctx, parent_size, child_size);
            self.inner.record_child_baselines(ctx)?;
            Ok(parent_size)
        } else {
            self.inner.clear_child_baselines();
            Ok(positioned_box_size_no_child(
                &constraints,
                self.width_factor,
                self.height_factor,
            ))
        }
    }

    fn compute_distance_to_actual_baseline(
        &self,
        baseline: TextBaseline,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        Ok(self.inner.actual_baseline(baseline))
    }

    fn compute_min_intrinsic_width(
        &self,
        height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        if ctx.child_count() == 0 {
            return Ok(0.0);
        }
        Ok(scaled_extent(
            ctx.child_min_intrinsic_width(0, height)?,
            self.width_factor,
        ))
    }

    fn compute_max_intrinsic_width(
        &self,
        height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        if ctx.child_count() == 0 {
            return Ok(0.0);
        }
        Ok(scaled_extent(
            ctx.child_max_intrinsic_width(0, height)?,
            self.width_factor,
        ))
    }

    fn compute_min_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        if ctx.child_count() == 0 {
            return Ok(0.0);
        }
        Ok(scaled_extent(
            ctx.child_min_intrinsic_height(0, width)?,
            self.height_factor,
        ))
    }

    fn compute_max_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        if ctx.child_count() == 0 {
            return Ok(0.0);
        }
        Ok(scaled_extent(
            ctx.child_max_intrinsic_height(0, width)?,
            self.height_factor,
        ))
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        ctx: &mut BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        if ctx.child_count() == 0 {
            return Ok(positioned_box_size_no_child(
                &constraints,
                self.width_factor,
                self.height_factor,
            ));
        }
        let child_size = ctx.child_dry_layout(0, constraints.loosen())?;
        Ok(positioned_box_size(
            &constraints,
            child_size,
            self.width_factor,
            self.height_factor,
        ))
    }

    fn compute_dry_baseline(
        &self,
        constraints: BoxConstraints,
        baseline: TextBaseline,
        ctx: &mut BoxDryBaselineContext<'_>,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        if ctx.child_count() == 0 {
            return Ok(None);
        }
        let child_constraints = constraints.loosen();
        let Some(child_baseline) = ctx.child_dry_baseline(0, child_constraints, baseline)? else {
            return Ok(None);
        };
        let child_size = ctx.child_dry_layout(0, child_constraints)?;
        let parent_size = positioned_box_size(
            &constraints,
            child_size,
            self.width_factor,
            self.height_factor,
        );
        // Dry baseline = the alignment's vertical offset of the child inside
        // the parent, plus the child's baseline.
        Ok(Some(self.inner.dry_baseline(
            parent_size,
            child_size,
            child_baseline,
        )))
    }

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Single, BoxParentData>) -> bool {
        self.inner.hit_test(ctx)
    }
}
