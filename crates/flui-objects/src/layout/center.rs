//! `RenderCenter` — centers a single child within available space.
//!
//! Delegates to [`AligningShiftedBox`] at `Alignment::CENTER` and the shared
//! [`positioned_box_size`] helper:
//!
//! - **Unbounded shrink-wrap:** no factor + `max_width = ∞` shrinks to the
//!   child width instead of returning an infinite size.
//! - **Factors are not clamped:** `with_width_factor` / `with_height_factor`
//!   only require `>= 0.0`; values above 1.0 are valid.
//!
//! # Byte-identity guarantee
//!
//! `Alignment::CENTER.along_size(size − child) == (size − child) * 0.5`
//! (IEEE-754: `x * 0.5 == x / 2.0`), so all bounded `harness_center_*` tests
//! remain green without modification.

use flui_foundation::Single;
use flui_foundation::geometry::Size;
use flui_painting::Alignment;

use crate::layout::{
    align::{positioned_box_size, positioned_box_size_no_child},
    shifted_box::AligningShiftedBox,
};
use flui_rendering::{
    constraints::BoxConstraints,
    context::{
        BoxDryBaselineContext, BoxDryLayoutContext, BoxHitTestContext, BoxIntrinsicsContext,
        BoxLayoutContext,
    },
    parent_data::BoxParentData,
    traits::{RenderBox, TextBaseline},
};

/// A render object that centers its child within the available space.
///
/// The child receives loose constraints (can be any size up to the parent's
/// max), then is placed at the center of the available space.
///
/// # Example
///
/// ```
/// use flui_objects::RenderCenter;
///
/// let center = RenderCenter::new();
/// assert_eq!(center.width_factor(), None);
/// assert_eq!(center.height_factor(), None);
/// ```
#[derive(Debug, Clone)]
pub struct RenderCenter {
    inner: AligningShiftedBox,
    /// Width factor (`>= 0.0`); if set, width = `child.width * factor`.
    width_factor: Option<f64>,
    /// Height factor (`>= 0.0`); if set, height = `child.height * factor`.
    height_factor: Option<f64>,
}

impl Default for RenderCenter {
    fn default() -> Self {
        Self::new()
    }
}

impl RenderCenter {
    /// Creates a new center render object.
    pub fn new() -> Self {
        Self {
            inner: AligningShiftedBox::new(Alignment::CENTER),
            width_factor: None,
            height_factor: None,
        }
    }

    /// Creates a center with a width factor.
    ///
    /// The factor must be `>= 0.0`; values above 1.0 are valid.
    #[must_use]
    pub fn with_width_factor(mut self, factor: f64) -> Self {
        debug_assert!(factor >= 0.0, "width_factor must be >= 0.0 (got {factor})");
        self.width_factor = Some(factor);
        self
    }

    /// Creates a center with a height factor.
    ///
    /// The factor must be `>= 0.0`; values above 1.0 are valid.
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

    /// Updates widget-owned sizing factors while preserving layout caches.
    pub fn update_factors(
        &mut self,
        width_factor: Option<f64>,
        height_factor: Option<f64>,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.width_factor == width_factor && self.height_factor == height_factor {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.width_factor = width_factor;
        self.height_factor = height_factor;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }
}

impl flui_foundation::inspect::Inspect for RenderCenter {
    fn kind(&self) -> &'static str {
        "RenderCenter"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("width_factor", &self.width_factor);
        out.field("height_factor", &self.height_factor);
    }
}

impl RenderBox for RenderCenter {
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

        tracing::debug!(
            "RenderCenter::perform_layout: constraints={:?}, child_count={}",
            constraints,
            ctx.child_count()
        );

        if ctx.child_count() > 0 {
            let child_size = ctx.layout_single_child_loose()?;

            tracing::debug!("RenderCenter: child_size={:?}", child_size);

            let parent_size = positioned_box_size(
                &constraints,
                child_size,
                self.width_factor,
                self.height_factor,
            );
            self.inner.align_child(ctx, parent_size, child_size);
            self.inner.record_child_baselines(ctx)?;

            tracing::debug!(
                "RenderCenter: my_size={:?}, child_offset={:?}",
                parent_size,
                self.inner.child_offset()
            );

            Ok(parent_size)
        } else {
            self.inner.clear_child_baselines();
            let size =
                positioned_box_size_no_child(&constraints, self.width_factor, self.height_factor);
            tracing::debug!("RenderCenter: no child, size={:?}", size);
            Ok(size)
        }
    }

    fn compute_min_intrinsic_width(
        &self,
        height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        if ctx.child_count() == 0 {
            return Ok(0.0);
        }
        Ok(ctx.child_min_intrinsic_width(0, height)? * self.width_factor.unwrap_or(1.0))
    }

    fn compute_max_intrinsic_width(
        &self,
        height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        if ctx.child_count() == 0 {
            return Ok(0.0);
        }
        Ok(ctx.child_max_intrinsic_width(0, height)? * self.width_factor.unwrap_or(1.0))
    }

    fn compute_min_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        if ctx.child_count() == 0 {
            return Ok(0.0);
        }
        Ok(ctx.child_min_intrinsic_height(0, width)? * self.height_factor.unwrap_or(1.0))
    }

    fn compute_max_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        if ctx.child_count() == 0 {
            return Ok(0.0);
        }
        Ok(ctx.child_max_intrinsic_height(0, width)? * self.height_factor.unwrap_or(1.0))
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
        // For CENTER: along_size gives (size-child).dy * 0.5 = free_h * 0.5.
        Ok(Some(self.inner.dry_baseline(
            parent_size,
            child_size,
            child_baseline,
        )))
    }

    fn compute_distance_to_actual_baseline(
        &self,
        baseline: TextBaseline,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        Ok(self.inner.actual_baseline(baseline))
    }

    // paint() uses the default no-op — Center just positions children.

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Single, BoxParentData>) -> bool {
        self.inner.hit_test(ctx)
    }
}
