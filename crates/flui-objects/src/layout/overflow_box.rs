//! Overflow box render objects — lay child out under modified or fixed constraints.
//!
//! * [`RenderConstrainedOverflowBox`] — optional per-axis constraint overrides
//!   let the child intentionally exceed the parent's available space.
//! * [`RenderSizedOverflowBox`] — claims a fixed requested size for
//!   itself while laying the child out under the incoming constraints; the child
//!   may overflow.
//!
//! Both use [`AligningShiftedBox`] for child positioning and hit-testing.

use flui_foundation::Single;
use flui_foundation::geometry::Size;
use flui_painting::Alignment;

use flui_rendering::{
    constraints::BoxConstraints,
    context::{
        BoxDryBaselineContext, BoxDryLayoutContext, BoxHitTestContext, BoxIntrinsicsContext,
        BoxLayoutContext,
    },
    parent_data::BoxParentData,
    traits::RenderBox,
};

use super::shifted_box::AligningShiftedBox;

// ============================================================================
// OverflowBoxFit
// ============================================================================

/// Determines how `RenderConstrainedOverflowBox` computes its own size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, flui_foundation::inspect::Inspect)]
#[non_exhaustive]
pub enum OverflowBoxFit {
    /// Size to the maximum extent allowed by the parent constraints (`constraints.biggest()`).
    /// The child may be smaller or larger than this.
    ///
    /// This is the default — the overflow box claims all available space, and
    /// any child that exceeds it "overflows" without affecting the parent's size.
    #[default]
    Max,
    /// Size to the child's laid-out size, constrained by the parent constraints.
    ///
    /// Uses `constraints.constrain(child_size)`.  The box can still be painted
    /// beyond its claimed size if the child's inner constraints allow a larger
    /// child, but relayout propagation is bounded by `constraints`.
    DeferToChild,
}

// ============================================================================
// RenderConstrainedOverflowBox
// ============================================================================

/// A render box that lets its child be laid out as if it lived in a box of a
/// different size, potentially overflowing the parent's constraints.
///
/// Each per-axis override (`min_width`, `max_width`, `min_height`,
/// `max_height`) replaces the corresponding incoming constraint value when
/// `Some`; negative or `NaN` bounds clamp to `0.0`, and unset or inverted
/// bounds adjust to maintain `min <= max`. This lets the child expand past the
/// parent's limits for scrollable overflow, clipped overflow, or other
/// intentional over-draws.
///
/// The `fit` knob controls how this object reports its own size back to its
/// parent: `Max` (take all available space) or `DeferToChild` (shrink-wrap
/// the child within constraints).
#[derive(Debug, Clone)]
pub struct RenderConstrainedOverflowBox {
    /// Per-axis constraint overrides (all optional).
    min_width: Option<f64>,
    max_width: Option<f64>,
    min_height: Option<f64>,
    max_height: Option<f64>,
    /// How to determine this box's own size relative to the parent constraints.
    fit: OverflowBoxFit,
    /// Handles child alignment and hit-testing.
    inner: AligningShiftedBox,
}

impl RenderConstrainedOverflowBox {
    /// Creates the render object with `Alignment::CENTER` and `OverflowBoxFit::Max`.
    pub fn new(
        alignment: Alignment,
        min_width: Option<f64>,
        max_width: Option<f64>,
        min_height: Option<f64>,
        max_height: Option<f64>,
        fit: OverflowBoxFit,
    ) -> Self {
        Self {
            min_width,
            max_width,
            min_height,
            max_height,
            fit,
            inner: AligningShiftedBox::new(alignment),
        }
    }

    /// Convenience: unconstrained overflow with `Alignment::CENTER` / `Max` fit.
    pub fn centered() -> Self {
        Self::new(
            Alignment::CENTER,
            None,
            None,
            None,
            None,
            OverflowBoxFit::Max,
        )
    }

    // --- authoritative impact setters ----------------------------------------

    /// Replaces the child alignment.
    ///
    /// Delegates to the inner shared alignment component's own setter; an
    /// alignment change is a relayout-affecting change.
    pub fn set_alignment(&mut self, alignment: Alignment) -> flui_rendering::RenderUpdateImpact {
        if self.inner.set_alignment(alignment) {
            flui_rendering::RenderUpdateImpact::LAYOUT
        } else {
            flui_rendering::RenderUpdateImpact::NONE
        }
    }

    /// Replaces the optional minimum-width override.
    pub fn set_min_width(&mut self, min_width: Option<f64>) -> flui_rendering::RenderUpdateImpact {
        if self.min_width == min_width {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.min_width = min_width;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// Replaces the optional maximum-width override.
    pub fn set_max_width(&mut self, max_width: Option<f64>) -> flui_rendering::RenderUpdateImpact {
        if self.max_width == max_width {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.max_width = max_width;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// Replaces the optional minimum-height override.
    pub fn set_min_height(
        &mut self,
        min_height: Option<f64>,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.min_height == min_height {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.min_height = min_height;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// Replaces the optional maximum-height override.
    pub fn set_max_height(
        &mut self,
        max_height: Option<f64>,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.max_height == max_height {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.max_height = max_height;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// Replaces the fit mode.
    pub fn set_fit(&mut self, fit: OverflowBoxFit) -> flui_rendering::RenderUpdateImpact {
        if self.fit == fit {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.fit = fit;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    // --- helpers -------------------------------------------------------------

    /// Computes the constraints passed to the child.
    ///
    /// Replaces each axis with the corresponding override when `Some`, clamps
    /// negative or `NaN` bounds to `0.0`, and adjusts an unset or inverted
    /// bound so `min <= max`.
    fn inner_constraints(&self, constraints: BoxConstraints) -> BoxConstraints {
        let resolve_axis = |min_ov: Option<f64>, max_ov: Option<f64>, p_min: f64, p_max: f64| {
            let mut min = min_ov.unwrap_or(p_min);
            let mut max = max_ov.unwrap_or(p_max);
            if min.is_nan() || min < 0.0 {
                min = 0.0;
            }
            if max.is_nan() || max < 0.0 {
                max = 0.0;
            }
            match (min_ov, max_ov) {
                (None, Some(_)) => min = min.min(max),
                _ => max = max.max(min),
            }
            (min, max)
        };
        let (min_w, max_w) = resolve_axis(
            self.min_width,
            self.max_width,
            constraints.min_width,
            constraints.max_width,
        );
        let (min_h, max_h) = resolve_axis(
            self.min_height,
            self.max_height,
            constraints.min_height,
            constraints.max_height,
        );
        BoxConstraints::new(min_w, max_w, min_h, max_h)
    }

    /// Computes this object's claimed size given the child size.
    fn parent_size(&self, constraints: BoxConstraints, child_size: Size) -> Size {
        match self.fit {
            OverflowBoxFit::Max => constraints.biggest(),
            OverflowBoxFit::DeferToChild => constraints.constrain(child_size),
        }
    }
}

impl flui_foundation::inspect::Inspect for RenderConstrainedOverflowBox {
    fn kind(&self) -> &'static str {
        "RenderConstrainedOverflowBox"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        // An override of infinity means "unbounded" (let the child overflow); no override is
        // absent. The two differ, so both are described as they are.
        let unit = flui_foundation::inspect::Unit::LogicalPx;
        out.field("min_width", &self.min_width).unit(unit);
        out.field("max_width", &self.max_width).unit(unit);
        out.field("min_height", &self.min_height).unit(unit);
        out.field("max_height", &self.max_height).unit(unit);
        out.field("fit", &self.fit);
    }
}

impl RenderBox for RenderConstrainedOverflowBox {
    type Arity = Single;
    type ParentData = BoxParentData;

    /// `hit_test` misses outside the size before anything else, and the type
    /// has no hit-test transform or expanded hit area (ADR-0440).
    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    fn forwards_baseline_to_only_child(&self) -> bool {
        true
    }

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let constraints = *ctx.constraints();

        if ctx.child_count() == 0 {
            self.inner.clear_child_baselines();
            return Ok(match self.fit {
                OverflowBoxFit::Max => constraints.biggest(),
                OverflowBoxFit::DeferToChild => constraints.smallest(),
            });
        }

        let inner_constraints = self.inner_constraints(constraints);
        let child_size = ctx.layout_child(0, inner_constraints)?;
        let our_size = self.parent_size(constraints, child_size);

        self.inner.align_child(ctx, our_size, child_size);
        self.inner.record_child_baselines(ctx)?;
        Ok(our_size)
    }

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Single, BoxParentData>) -> bool {
        self.inner.hit_test(ctx)
    }

    // ---- intrinsic dimensions -----------------------------------------------
    //
    // All four intrinsics delegate to the child.
    // No constraint override is applied — intrinsics are a property of the
    // child's content, independent of what constraints we pass during layout.

    fn compute_min_intrinsic_width(
        &self,
        height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        if ctx.child_count() == 0 {
            return Ok(0.0);
        }
        ctx.child_min_intrinsic_width(0, height)
    }

    fn compute_max_intrinsic_width(
        &self,
        height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        if ctx.child_count() == 0 {
            return Ok(0.0);
        }
        ctx.child_max_intrinsic_width(0, height)
    }

    fn compute_min_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        if ctx.child_count() == 0 {
            return Ok(0.0);
        }
        ctx.child_min_intrinsic_height(0, width)
    }

    fn compute_max_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        if ctx.child_count() == 0 {
            return Ok(0.0);
        }
        ctx.child_max_intrinsic_height(0, width)
    }

    /// Dry layout uses the SAME inner (override) constraints as `perform_layout`,
    /// so FLUI's dry size always equals its laid-out size (the dry==committed
    /// invariant), so the two never diverge. Concretely, with override `maxW=50` under incoming
    /// `(0,200)` and a child intrinsic of 100, dry = 50 (== the committed
    /// layout), where passing the outer constraints would give 100.
    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        ctx: &mut BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        if ctx.child_count() == 0 {
            return Ok(match self.fit {
                OverflowBoxFit::Max => constraints.biggest(),
                OverflowBoxFit::DeferToChild => constraints.smallest(),
            });
        }
        let inner_constraints = self.inner_constraints(constraints);
        let child_size = ctx.child_dry_layout(0, inner_constraints)?;
        Ok(self.parent_size(constraints, child_size))
    }

    fn compute_dry_baseline(
        &self,
        constraints: BoxConstraints,
        baseline: flui_rendering::traits::TextBaseline,
        ctx: &mut BoxDryBaselineContext<'_>,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        if ctx.child_count() == 0 {
            return Ok(None);
        }
        let inner_constraints = self.inner_constraints(constraints);
        let child_size = ctx.child_dry_layout(0, inner_constraints)?;
        let our_size = self.parent_size(constraints, child_size);
        let Some(child_baseline) = ctx.child_dry_baseline(0, inner_constraints, baseline)? else {
            return Ok(None);
        };
        Ok(Some(self.inner.dry_baseline(
            our_size,
            child_size,
            child_baseline,
        )))
    }
}

// ============================================================================
// RenderSizedOverflowBox
// ============================================================================

/// Claims a fixed `requested_size` for itself while laying its child out under
/// the incoming constraints (unchanged).  The child may overflow.
///
/// This is the inverse of `RenderSizedBox`: the *box* claims a specific size,
/// but the *child* is allowed to be a different size.  Useful for sizing an
/// indicator or placeholder while a larger or smaller piece of content renders
/// behind it.
#[derive(Debug, Clone)]
pub struct RenderSizedOverflowBox {
    /// The size this box reports to its parent (`constraints.constrain(requested_size)`).
    requested_size: Size,
    /// Handles child alignment and hit-testing.
    inner: AligningShiftedBox,
}

impl RenderSizedOverflowBox {
    /// Creates the render object.
    pub fn new(alignment: Alignment, requested_size: Size) -> Self {
        Self {
            requested_size,
            inner: AligningShiftedBox::new(alignment),
        }
    }

    /// Convenience: center-aligned, requests `(width, height)` logical pixels.
    pub fn centered(width: f64, height: f64) -> Self {
        Self::new(Alignment::CENTER, Size::new(width, height))
    }

    /// Returns the current requested size.
    #[inline]
    pub fn requested_size(&self) -> Size {
        self.requested_size
    }

    /// Replaces the child alignment.
    ///
    /// Delegates to the inner shared alignment component's own setter; an
    /// alignment change is a relayout-affecting change.
    pub fn set_alignment(&mut self, alignment: Alignment) -> flui_rendering::RenderUpdateImpact {
        if self.inner.set_alignment(alignment) {
            flui_rendering::RenderUpdateImpact::LAYOUT
        } else {
            flui_rendering::RenderUpdateImpact::NONE
        }
    }

    /// Replaces the requested size and reports layout when changed.
    pub fn set_requested_size(
        &mut self,
        requested_size: Size,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.requested_size == requested_size {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.requested_size = requested_size;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }
}

impl flui_foundation::inspect::Inspect for RenderSizedOverflowBox {
    fn kind(&self) -> &'static str {
        "RenderSizedOverflowBox"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("requested_width", &self.requested_size.width)
            .unit(flui_foundation::inspect::Unit::LogicalPx);
        out.field("requested_height", &self.requested_size.height)
            .unit(flui_foundation::inspect::Unit::LogicalPx);
    }
}

impl RenderBox for RenderSizedOverflowBox {
    type Arity = Single;
    type ParentData = BoxParentData;

    /// `hit_test` misses outside the size before anything else, and the type
    /// has no hit-test transform or expanded hit area (ADR-0440).
    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    fn forwards_baseline_to_only_child(&self) -> bool {
        true
    }

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let constraints = *ctx.constraints();
        let our_size = constraints.constrain(self.requested_size);

        if ctx.child_count() == 0 {
            self.inner.clear_child_baselines();
            return Ok(our_size);
        }

        // Child uses incoming (parent) constraints, NOT the requested size.
        // This is the key contract: we claim one size, child lives in another.
        let child_size = ctx.layout_child(0, constraints)?;
        self.inner.align_child(ctx, our_size, child_size);
        self.inner.record_child_baselines(ctx)?;
        Ok(our_size)
    }

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Single, BoxParentData>) -> bool {
        self.inner.hit_test(ctx)
    }

    // ---- intrinsic dimensions -----------------------------------------------
    //
    // All four intrinsics report `requested_size` (the size this box claims
    // for itself), regardless of the child.
    // (The child is laid out under the incoming constraints and may overflow, so
    // the child's intrinsics do not describe this box's size.)

    fn compute_min_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.requested_size.width)
    }

    fn compute_max_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.requested_size.width)
    }

    fn compute_min_intrinsic_height(
        &self,
        _width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.requested_size.height)
    }

    fn compute_max_intrinsic_height(
        &self,
        _width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.requested_size.height)
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        _ctx: &mut BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        // Our own size is always `constrain(requested_size)`, regardless of child.
        Ok(constraints.constrain(self.requested_size))
    }

    fn compute_dry_baseline(
        &self,
        constraints: BoxConstraints,
        baseline: flui_rendering::traits::TextBaseline,
        ctx: &mut BoxDryBaselineContext<'_>,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        if ctx.child_count() == 0 {
            return Ok(None);
        }
        let our_size = constraints.constrain(self.requested_size);
        // Child is laid out under incoming constraints (same as perform_layout).
        let child_size = ctx.child_dry_layout(0, constraints)?;
        let Some(child_baseline) = ctx.child_dry_baseline(0, constraints, baseline)? else {
            return Ok(None);
        };
        Ok(Some(self.inner.dry_baseline(
            our_size,
            child_size,
            child_baseline,
        )))
    }
}

// ===========================================================================
// Tests
// ===========================================================================

#[cfg(test)]
mod inner_constraints_tests {
    use super::*;

    #[test]
    fn single_bound_override_never_inverts_constraints() {
        let tight = BoxConstraints::tight(Size::new(100.0, 100.0));

        let max_only = RenderConstrainedOverflowBox::new(
            Alignment::CENTER,
            None,
            Some(50.0),
            None,
            None,
            OverflowBoxFit::Max,
        );
        let c = max_only.inner_constraints(tight);
        assert_eq!(c.min_width, 50.0);
        assert_eq!(c.max_width, 50.0);

        let min_only = RenderConstrainedOverflowBox::new(
            Alignment::CENTER,
            Some(200.0),
            None,
            None,
            None,
            OverflowBoxFit::Max,
        );
        let c = min_only.inner_constraints(tight);
        assert_eq!(c.min_width, 200.0);
        assert_eq!(c.max_width, 200.0);

        let nan_ov = RenderConstrainedOverflowBox::new(
            Alignment::CENTER,
            Some(f64::NAN),
            None,
            None,
            Some(-10.0),
            OverflowBoxFit::Max,
        );
        let c = nan_ov.inner_constraints(tight);
        assert_eq!(c.min_width, 0.0);
        assert_eq!(c.max_width, 100.0);
        assert_eq!(c.min_height, 0.0);
        assert_eq!(c.max_height, 0.0);
    }
}
