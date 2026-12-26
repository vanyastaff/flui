//! `RenderCustomSingleChildLayoutBox` — delegates size, child constraints, and
//! child position to a [`SingleChildLayoutDelegate`].
//!
//! The contract: the delegate's parent size is always constrained by incoming
//! constraints, intrinsics probe `size(tight_for_finite(...))`, dry layout
//! never touches the child, and live/dry baselines add the delegated child
//! offset to the child's baseline.

use std::rc::Rc;

use flui_foundation::Single;
use flui_foundation::geometry::{Offset, Size};

use flui_rendering::{
    constraints::{BoxConstraints, Constraints},
    context::{
        BoxDryBaselineContext, BoxDryLayoutContext, BoxHitTestContext, BoxIntrinsicsContext,
        BoxLayoutContext,
    },
    delegates::SingleChildLayoutDelegate,
    parent_data::BoxParentData,
    traits::{RenderBox, TextBaseline},
};

/// A single-child render box whose layout is controlled by a delegate.
#[derive(Debug, Clone)]
pub struct RenderCustomSingleChildLayoutBox {
    delegate: Rc<dyn SingleChildLayoutDelegate>,
    has_child: bool,
    child_offset: Offset,
    child_baselines: [Option<f64>; 2],
}

impl RenderCustomSingleChildLayoutBox {
    /// Creates a custom single-child layout box.
    pub fn new(delegate: Rc<dyn SingleChildLayoutDelegate>) -> Self {
        Self {
            delegate,
            has_child: false,
            child_offset: Offset::ZERO,
            child_baselines: [None; 2],
        }
    }

    /// Returns the current layout delegate.
    pub fn delegate(&self) -> &dyn SingleChildLayoutDelegate {
        &*self.delegate
    }

    /// Replaces the delegate and returns whether layout must be recomputed.
    ///
    /// The identical delegate instance is a no-op;
    /// changing the concrete delegate type forces relayout; otherwise the new
    /// delegate's `should_relayout(old_delegate)` decides.
    pub fn set_delegate(
        &mut self,
        delegate: Rc<dyn SingleChildLayoutDelegate>,
    ) -> flui_rendering::RenderUpdateImpact {
        if Rc::ptr_eq(&self.delegate, &delegate) {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        let type_changed = !crate::dynamic_type::same_concrete_type(&*self.delegate, &*delegate);
        let relayout = type_changed || delegate.should_relayout(&*self.delegate);
        self.delegate = delegate;
        if relayout {
            flui_rendering::RenderUpdateImpact::LAYOUT
        } else {
            flui_rendering::RenderUpdateImpact::NONE
        }
    }

    /// Delegate size, then incoming constraints.
    fn size(&self, constraints: BoxConstraints) -> Size {
        constraints.constrain(self.delegate.size(constraints))
    }

    /// The constraints the child is laid out under: tight to the size the delegate fixes, if it
    /// fixes one.
    fn child_constraints(&self, constraints: BoxConstraints) -> BoxConstraints {
        match self.delegate.fixed_child_size() {
            Some(size) => BoxConstraints::tight(size),
            None => self.delegate.constraints_for_child(constraints),
        }
    }

    fn child_size_for_position(child_constraints: BoxConstraints, actual_child_size: Size) -> Size {
        if child_constraints.is_tight() {
            child_constraints.smallest()
        } else {
            actual_child_size
        }
    }

    fn intrinsic_width(&self, height: f64) -> f64 {
        let width = self
            .size(BoxConstraints::tight_for_finite(f64::INFINITY, height))
            .width;
        if width.is_finite() { width } else { 0.0 }
    }

    fn intrinsic_height(&self, width: f64) -> f64 {
        let height = self
            .size(BoxConstraints::tight_for_finite(width, f64::INFINITY))
            .height;
        if height.is_finite() { height } else { 0.0 }
    }

    fn clear_child_state(&mut self) {
        self.has_child = false;
        self.child_offset = Offset::ZERO;
        self.child_baselines = [None; 2];
    }

    fn record_child_baselines(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> flui_rendering::RenderResult<()> {
        self.child_baselines = [
            ctx.child_distance_to_actual_baseline(0, TextBaseline::Alphabetic)?,
            ctx.child_distance_to_actual_baseline(0, TextBaseline::Ideographic)?,
        ];
        Ok(())
    }
}

impl flui_foundation::inspect::Inspect for RenderCustomSingleChildLayoutBox {
    fn kind(&self) -> &'static str {
        "RenderCustomSingleChildLayoutBox"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        #[expect(
            deprecated,
            reason = "a user layout delegate has only its `Debug` text"
        )]
        out.value(
            "delegate",
            flui_foundation::inspect::Value::Debug(flui_foundation::inspect::Untyped::new(
                &self.delegate,
            )),
        );
    }
}

impl RenderBox for RenderCustomSingleChildLayoutBox {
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
        let size = self.size(constraints);

        if ctx.child_count() == 0 {
            self.clear_child_state();
            return Ok(size);
        }

        self.has_child = true;
        if self.delegate.fixed_child_size().is_some() {
            let own = self.delegate.constraints_for_child(constraints);
            self.delegate
                .child_would_take(ctx.child_dry_layout(0, own)?);
        }
        let child_constraints = self.child_constraints(constraints);
        let child_size = ctx.layout_child(0, child_constraints)?;
        let child_size_for_position = Self::child_size_for_position(child_constraints, child_size);
        self.child_offset = self
            .delegate
            .position_for_child(size, child_size_for_position);
        ctx.position_child(0, self.child_offset);
        self.record_child_baselines(ctx)?;

        Ok(size)
    }

    fn compute_distance_to_actual_baseline(
        &self,
        baseline: TextBaseline,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        let index = match baseline {
            TextBaseline::Alphabetic => 0,
            TextBaseline::Ideographic => 1,
        };
        Ok(self.child_baselines[index].map(|raw| raw + self.child_offset.dy))
    }

    fn compute_min_intrinsic_width(
        &self,
        height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.intrinsic_width(height))
    }

    fn compute_max_intrinsic_width(
        &self,
        height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.intrinsic_width(height))
    }

    fn compute_min_intrinsic_height(
        &self,
        width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.intrinsic_height(width))
    }

    fn compute_max_intrinsic_height(
        &self,
        width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.intrinsic_height(width))
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        _ctx: &mut BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(self.size(constraints))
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
        let child_constraints = self.child_constraints(constraints);
        let Some(child_baseline) = ctx.child_dry_baseline(0, child_constraints, baseline)? else {
            return Ok(None);
        };
        let child_size = if child_constraints.is_tight() {
            child_constraints.smallest()
        } else {
            ctx.child_dry_layout(0, child_constraints)?
        };
        let size = self.size(constraints);
        let child_offset = self.delegate.dry_position_for_child(size, child_size);
        Ok(Some(child_baseline + child_offset.dy))
    }

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Single, BoxParentData>) -> bool {
        if !ctx.is_within_own_size() {
            return false;
        }
        self.has_child && ctx.hit_test_child_at_layout_offset(0)
    }
}
