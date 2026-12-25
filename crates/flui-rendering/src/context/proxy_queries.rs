//! Shared helpers for single-child proxy boxes that pass layout queries
//! through to their child unchanged.

use flui_foundation::Single;
use flui_foundation::geometry::{Offset, Size};

use crate::constraints::BoxConstraints;
use crate::parent_data::BoxParentData;
use crate::traits::TextBaseline;

use super::{
    BoxDryBaselineContext, BoxDryLayoutContext, BoxHitTestContext, BoxIntrinsicsContext,
    BoxLayoutContext,
};

/// Minimum intrinsic width: child answer, or `0.0` when childless.
#[inline]
pub fn forward_min_intrinsic_width(
    ctx: &mut BoxIntrinsicsContext<'_>,
    height: f64,
) -> crate::error::RenderResult<f64> {
    if ctx.child_count() == 0 {
        Ok(0.0)
    } else {
        ctx.child_min_intrinsic_width(0, height)
    }
}

/// Maximum intrinsic width: child answer, or `0.0` when childless.
#[inline]
pub fn forward_max_intrinsic_width(
    ctx: &mut BoxIntrinsicsContext<'_>,
    height: f64,
) -> crate::error::RenderResult<f64> {
    if ctx.child_count() == 0 {
        Ok(0.0)
    } else {
        ctx.child_max_intrinsic_width(0, height)
    }
}

/// Minimum intrinsic height: child answer, or `0.0` when childless.
#[inline]
pub fn forward_min_intrinsic_height(
    ctx: &mut BoxIntrinsicsContext<'_>,
    width: f64,
) -> crate::error::RenderResult<f64> {
    if ctx.child_count() == 0 {
        Ok(0.0)
    } else {
        ctx.child_min_intrinsic_height(0, width)
    }
}

/// Maximum intrinsic height: child answer, or `0.0` when childless.
#[inline]
pub fn forward_max_intrinsic_height(
    ctx: &mut BoxIntrinsicsContext<'_>,
    width: f64,
) -> crate::error::RenderResult<f64> {
    if ctx.child_count() == 0 {
        Ok(0.0)
    } else {
        ctx.child_max_intrinsic_height(0, width)
    }
}

/// Dry layout: child size under the same constraints, or `smallest()` when
/// childless (matches transparent proxy `perform_layout` with no child).
#[inline]
pub fn forward_dry_layout(
    constraints: BoxConstraints,
    ctx: &mut BoxDryLayoutContext<'_>,
) -> crate::error::RenderResult<Size> {
    if ctx.child_count() == 0 {
        Ok(constraints.smallest())
    } else {
        ctx.child_dry_layout(0, constraints)
    }
}

/// Dry baseline: child answer under the same constraints, or `None` when
/// childless.
#[inline]
pub fn forward_dry_baseline(
    constraints: BoxConstraints,
    baseline: TextBaseline,
    ctx: &mut BoxDryBaselineContext<'_>,
) -> crate::error::RenderResult<Option<f64>> {
    if ctx.child_count() == 0 {
        Ok(None)
    } else {
        ctx.child_dry_baseline(0, constraints, baseline)
    }
}

/// Live layout for a transparent proxy: the child laid out under the
/// unmodified constraints, positioned at the origin, its size adopted —
/// or `smallest()` when childless. Child presence is recorded in
/// `has_child` so the paint/hit-test paths can consult it without a
/// context.
#[inline]
pub fn forward_layout(
    has_child: &mut bool,
    ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
) -> crate::error::RenderResult<Size> {
    let constraints = *ctx.constraints();
    if ctx.child_count() > 0 {
        *has_child = true;
        let child_size = ctx.layout_child(0, constraints)?;
        ctx.position_child(0, Offset::ZERO);
        Ok(child_size)
    } else {
        *has_child = false;
        Ok(constraints.smallest())
    }
}

/// Hit test for a transparent proxy: inside its own bounds the answer is
/// the child's (tested at the origin, where [`forward_layout`] positioned
/// it); outside, or when childless, a miss.
#[inline]
pub fn forward_hit_test(
    has_child: bool,
    ctx: &mut BoxHitTestContext<'_, Single, BoxParentData>,
) -> bool {
    if !ctx.is_within_own_size() {
        return false;
    }
    if has_child {
        ctx.hit_test_child_at_offset(0, Offset::ZERO)
    } else {
        false
    }
}

/// Expands the four intrinsic overrides for a pure single-child passthrough proxy.
#[macro_export]
macro_rules! forward_single_child_intrinsics {
    () => {
        fn compute_min_intrinsic_width(
            &self,
            height: f64,
            ctx: &mut $crate::context::BoxIntrinsicsContext<'_>,
        ) -> $crate::RenderResult<f64> {
            $crate::context::proxy_queries::forward_min_intrinsic_width(ctx, height)
        }

        fn compute_max_intrinsic_width(
            &self,
            height: f64,
            ctx: &mut $crate::context::BoxIntrinsicsContext<'_>,
        ) -> $crate::RenderResult<f64> {
            $crate::context::proxy_queries::forward_max_intrinsic_width(ctx, height)
        }

        fn compute_min_intrinsic_height(
            &self,
            width: f64,
            ctx: &mut $crate::context::BoxIntrinsicsContext<'_>,
        ) -> $crate::RenderResult<f64> {
            $crate::context::proxy_queries::forward_min_intrinsic_height(ctx, width)
        }

        fn compute_max_intrinsic_height(
            &self,
            width: f64,
            ctx: &mut $crate::context::BoxIntrinsicsContext<'_>,
        ) -> $crate::RenderResult<f64> {
            $crate::context::proxy_queries::forward_max_intrinsic_height(ctx, width)
        }
    };
}

/// Forwards live and dry baselines for a single child placed at the origin.
///
/// Independent of the childless sizing policy: painters and mouse regions
/// can preserve their child's baselines while choosing their own empty size.
#[macro_export]
macro_rules! forward_single_child_baselines {
    () => {
        fn compute_dry_baseline(
            &self,
            constraints: $crate::constraints::BoxConstraints,
            baseline: $crate::traits::TextBaseline,
            ctx: &mut $crate::context::BoxDryBaselineContext<'_>,
        ) -> $crate::RenderResult<Option<f64>> {
            $crate::context::proxy_queries::forward_dry_baseline(constraints, baseline, ctx)
        }

        // The live counterpart of the dry-baseline forward above. It is a flag
        // rather than a forwarding body because
        // `compute_distance_to_actual_baseline` takes no context: the driver
        // walks to the child on this object's behalf. Both forwards live in
        // this one macro so a proxy cannot answer the dry and live queries
        // differently.
        fn forwards_baseline_to_only_child(&self) -> bool {
            true
        }
    };
}

/// Expands the query overrides for a pure single-child passthrough proxy.
#[macro_export]
macro_rules! forward_single_child_box_queries {
    () => {
        $crate::forward_single_child_intrinsics!();
        $crate::forward_single_child_baselines!();

        fn compute_dry_layout(
            &self,
            constraints: $crate::constraints::BoxConstraints,
            ctx: &mut $crate::context::BoxDryLayoutContext<'_>,
        ) -> $crate::RenderResult<$crate::__MacroSize> {
            $crate::context::proxy_queries::forward_dry_layout(constraints, ctx)
        }
    };
}

/// Expands the standard `perform_layout` for a pure single-child passthrough
/// proxy: child laid out under the unmodified constraints at the origin, its
/// size adopted (or `smallest()` when childless), with child presence recorded
/// in the implementor's `has_child` field.
/// The emitted signature is deliberately concrete — `Single` arity with
/// `BoxParentData` — because that is the only shape the forwarding helper
/// supports (it lays out and positions child index 0 with plain box parent
/// data). On an implementor with any other `Arity`/`ParentData` the method
/// signature no longer matches the trait's, so a misapplication surfaces as
/// an immediate incompatible-signature error at the impl rather than a type
/// mismatch deep inside the macro body.
#[macro_export]
macro_rules! forward_single_child_box_layout {
    () => {
        fn perform_layout(
            &mut self,
            ctx: &mut $crate::context::BoxLayoutContext<
                '_,
                $crate::__MacroSingle,
                $crate::parent_data::BoxParentData,
            >,
        ) -> $crate::RenderResult<$crate::__MacroSize> {
            $crate::context::proxy_queries::forward_layout(&mut self.has_child, ctx)
        }
    };
}

/// Expands the standard `hit_test` for a pure single-child passthrough proxy:
/// inside its own bounds, defer to the child at the origin (presence read from
/// the implementor's `has_child` field); otherwise a miss. It also declares
/// `RenderBox::HIT_TEST_STAYS_IN_SIZE`, which that body keeps (ADR-0440), so a
/// type with a hit-test transform or an expanded hit area calls
/// [`forward_hit_test`] from a `hit_test` of its own instead.
/// Deliberately concrete over `Single`/`BoxParentData` for the same reason as
/// [`forward_single_child_box_layout!`]: the helper only supports that shape,
/// and a concrete signature turns a misapplication into an immediate
/// incompatible-signature error at the impl.
#[macro_export]
macro_rules! forward_single_child_box_hit_test {
    () => {
        const HIT_TEST_STAYS_IN_SIZE: bool = true;

        fn hit_test(
            &self,
            ctx: &mut $crate::context::BoxHitTestContext<
                '_,
                $crate::__MacroSingle,
                $crate::parent_data::BoxParentData,
            >,
        ) -> bool {
            $crate::context::proxy_queries::forward_hit_test(self.has_child, ctx)
        }
    };
}
