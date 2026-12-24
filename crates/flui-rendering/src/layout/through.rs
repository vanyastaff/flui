//! The two protocols of a node whose one child takes its place.

use std::any::TypeId;

use flui_foundation::Single;
use flui_foundation::geometry::{Matrix4, Offset, Size};

use super::{Mounted, Render, Shown, Through};
use crate::RenderResult;
use crate::constraints::{BoxConstraints, SliverGeometry};
use crate::context::proxy_queries::{
    forward_dry_baseline, forward_dry_layout, forward_hit_test, forward_max_intrinsic_height,
    forward_max_intrinsic_width, forward_min_intrinsic_height, forward_min_intrinsic_width,
};
use crate::context::{
    BoxDryBaselineContext, BoxDryLayoutContext, BoxHitTestContext, BoxIntrinsicsContext,
    BoxLayoutContext, FragmentRecorder, PaintContext, SliverHitTestContext, SliverLayoutContext,
};
use crate::parent_data::{BoxParentData, SliverPhysicalParentData};
use crate::pipeline::TextSource;
use crate::protocol::{BoxProtocol, ChildRects, MainAxisPosition, Protocol, SliverProtocol};
use crate::storage::IntrinsicDimension;
use crate::traits::{HitTestOutcome, PaintEffects, RenderObject, TextBaseline};

/// What the hooks answer, the same in both protocols. `T::HOOKS` is a constant, so a hook that is
/// not set leaves only its default behind.
impl<T: Render> Mounted<T> {
    fn hooked_effects(&self, size: Size) -> PaintEffects {
        T::HOOKS.effects.map_or(PaintEffects::NONE, |effects| {
            effects(&Shown::new(self.configuration(), size))
        })
    }

    fn hooked_skip_paint(&self) -> bool {
        T::HOOKS
            .skip_paint
            .is_some_and(|skip_paint| skip_paint(self.configuration()))
    }

    fn hooked_visits(&self, slot: usize, size: Size) -> bool {
        T::HOOKS
            .visits
            .is_none_or(|visits| visits(&Shown::new(self.configuration(), size), slot))
    }
}

impl<T: Render<Children = Through>> RenderObject<BoxProtocol> for Mounted<T> {
    fn perform_layout_raw(
        &mut self,
        ctx: &mut <BoxProtocol as Protocol>::ErasedLayoutContext<'_>,
    ) -> RenderResult<Size> {
        let mut ctx = BoxLayoutContext::<Single, BoxParentData>::from_erased(ctx);
        let constraints = *ctx.constraints();
        if ctx.child_count() == 0 {
            return Ok(constraints.smallest());
        }
        // A child nobody positions stands at the origin.
        ctx.layout_child(0, constraints)
    }

    fn constraints_hold(
        &self,
        cached_constraints: &BoxConstraints,
        _cached_geometry: &Size,
        incoming_constraints: &BoxConstraints,
    ) -> bool {
        cached_constraints == incoming_constraints
    }

    fn paint_raw(
        &self,
        recorder: &mut FragmentRecorder,
        text: TextSource<'_>,
        child_count: usize,
        size: Size,
    ) {
        PaintContext::<Single>::new(recorder, text, child_count, size).paint_children_in_order();
    }

    fn hit_test_raw(
        &self,
        position: Offset,
        child_count: usize,
        size: Size,
        hit_child: &mut dyn FnMut(usize, Option<Offset>, Option<Matrix4>) -> bool,
    ) -> HitTestOutcome {
        let mut ctx = BoxHitTestContext::<Single, BoxParentData>::new(
            position,
            size,
            child_count,
            ChildRects::NONE,
            hit_child,
        );
        HitTestOutcome::from_hit(forward_hit_test(child_count > 0, &mut ctx))
    }

    /// [`forward_hit_test`] misses outside the size, and no hook moves or grows the area
    /// (ADR-0440).
    fn hit_test_stays_in_size(&self) -> bool {
        true
    }

    fn intrinsic_raw(
        &self,
        dimension: IntrinsicDimension,
        extent: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        match dimension {
            IntrinsicDimension::MinWidth => forward_min_intrinsic_width(ctx, extent),
            IntrinsicDimension::MaxWidth => forward_max_intrinsic_width(ctx, extent),
            IntrinsicDimension::MinHeight => forward_min_intrinsic_height(ctx, extent),
            IntrinsicDimension::MaxHeight => forward_max_intrinsic_height(ctx, extent),
        }
    }

    fn dry_layout_raw(
        &self,
        constraints: BoxConstraints,
        ctx: &mut BoxDryLayoutContext<'_>,
    ) -> RenderResult<Size> {
        forward_dry_layout(constraints, ctx)
    }

    fn dry_baseline_raw(
        &self,
        constraints: BoxConstraints,
        baseline: TextBaseline,
        ctx: &mut BoxDryBaselineContext<'_>,
    ) -> RenderResult<Option<f64>> {
        forward_dry_baseline(constraints, baseline, ctx)
    }

    fn forwards_baseline_to_only_child(&self) -> bool {
        true
    }

    fn skip_paint(&self) -> bool {
        self.hooked_skip_paint()
    }

    fn paint_effects(&self, size: Size) -> PaintEffects {
        self.hooked_effects(size)
    }

    fn visits_child_for_semantics(&self, child_slot: usize, size: Size) -> bool {
        self.hooked_visits(child_slot, size)
    }

    fn child_parent_data_type_id(&self) -> TypeId {
        TypeId::of::<BoxParentData>()
    }
}

impl<T: Render<Children = Through>> RenderObject<SliverProtocol> for Mounted<T> {
    /// The child's geometry unchanged, a scroll offset correction included.
    fn perform_layout_raw(
        &mut self,
        ctx: &mut <SliverProtocol as Protocol>::ErasedLayoutContext<'_>,
    ) -> RenderResult<SliverGeometry> {
        let mut ctx = SliverLayoutContext::<Single, SliverPhysicalParentData>::from_erased(ctx);
        if ctx.child_count() == 0 {
            return Ok(SliverGeometry::ZERO);
        }
        let constraints = *ctx.constraints();
        ctx.layout_child(0, constraints)
    }

    fn paint_raw(
        &self,
        recorder: &mut FragmentRecorder,
        text: TextSource<'_>,
        child_count: usize,
        size: Size,
    ) {
        PaintContext::<Single>::new(recorder, text, child_count, size).paint_children_in_order();
    }

    fn hit_test_raw(
        &self,
        position: MainAxisPosition,
        child_count: usize,
        size: Size,
        hit_child: &mut dyn FnMut(usize, Option<MainAxisPosition>, Option<Matrix4>) -> bool,
    ) -> HitTestOutcome {
        let mut ctx = SliverHitTestContext::<Single, SliverPhysicalParentData>::new(
            position,
            size,
            child_count,
            ChildRects::NONE,
            hit_child,
        );
        HitTestOutcome::from_hit(ctx.hit_test_child_at_layout_offset(0))
    }

    fn skip_paint(&self) -> bool {
        self.hooked_skip_paint()
    }

    fn paint_effects(&self, size: Size) -> PaintEffects {
        self.hooked_effects(size)
    }

    fn visits_child_for_semantics(&self, child_slot: usize, size: Size) -> bool {
        self.hooked_visits(child_slot, size)
    }

    fn child_parent_data_type_id(&self) -> TypeId {
        TypeId::of::<SliverPhysicalParentData>()
    }
}
