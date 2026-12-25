//! The two protocols of a node whose one child takes its place.

use std::any::TypeId;

use flui_foundation::Single;
use flui_foundation::geometry::{Matrix4, Offset, Rect, Size};
use flui_interaction::events::PointerKind;
use flui_interaction::pointer::HitMetadata;
use flui_semantics::SemanticsConfiguration;

use super::{Boundary, Hit, Mounted, Render, Shown, Through};
use crate::RenderResult;
use crate::constraints::{BoxConstraints, SliverGeometry};
use crate::context::proxy_queries::{
    forward_dry_baseline, forward_dry_layout, forward_max_intrinsic_height,
    forward_max_intrinsic_width, forward_min_intrinsic_height, forward_min_intrinsic_width,
};
use crate::context::{
    BoxDryBaselineContext, BoxDryLayoutContext, BoxHitTestContext, BoxIntrinsicsContext,
    BoxLayoutContext, FragmentRecorder, PaintContext, SliverHitTestContext, SliverLayoutContext,
};
use crate::input_regions::InputRegionSink;
use crate::parent_data::{BoxParentData, SliverPhysicalParentData};
use crate::pipeline::TextSource;
use crate::protocol::{BoxProtocol, ChildRects, MainAxisPosition, Protocol, SliverProtocol};
use crate::storage::IntrinsicDimension;
use crate::traits::{HitTestOutcome, PaintEffects, RenderObject, TextBaseline};

impl<T: Render> Mounted<T> {
    const fn shown(&self, size: Size) -> Shown<'_, T> {
        Shown::new(self.configuration(), size)
    }

    /// What a position in the node's area meets.
    fn hit(&self) -> Hit {
        T::HOOKS
            .hit
            .map_or(Hit::CHILD, |hit| hit(self.configuration()))
    }

    /// The outcome of a position in the node's area. `hit_child` asks the child, at the position
    /// its layout committed.
    fn hit_in_area(&self, hit_child: impl FnOnce() -> bool) -> HitTestOutcome {
        let hit = self.hit();
        if hit.asks_child && hit_child() {
            return HitTestOutcome::from_hit(true);
        }
        HitTestOutcome::new(hit.own.registers_self(), hit.own.blocks_below())
    }
}

/// The methods of `RenderObject` that ask the same of a box and of a sliver: the paint of the
/// child, and the hooks that both have an answer for. `T::HOOKS` is a constant, so a hook that is
/// not set leaves only its default behind.
macro_rules! answers_of_both_protocols {
    () => {
        fn paint_raw(
            &self,
            recorder: &mut FragmentRecorder,
            text: TextSource<'_>,
            child_count: usize,
            size: Size,
        ) {
            PaintContext::<Single>::new(recorder, text, child_count, size)
                .paint_children_in_order();
        }

        fn skip_paint(&self) -> bool {
            T::HOOKS
                .skip_paint
                .is_some_and(|skip_paint| skip_paint(self.configuration()))
        }

        fn paint_effects(&self, size: Size) -> PaintEffects {
            T::HOOKS
                .effects
                .map_or(PaintEffects::NONE, |effects| effects(&self.shown(size)))
        }

        fn is_repaint_boundary(&self) -> bool {
            T::HOOKS.boundary.is_some()
        }

        fn is_paint_anchor(&self) -> bool {
            matches!(T::HOOKS.boundary, Some(Boundary::PaintAnchor))
        }

        fn joins_hits_below(&self) -> bool {
            self.hit().joins_below
        }

        fn blocks_hit_slop(&self) -> bool {
            self.hit().is_barrier()
        }

        fn metadata(&self) -> Option<HitMetadata> {
            T::HOOKS
                .targets
                .and_then(|targets| targets(self.configuration()).metadata)
        }

        fn reports_input_regions(&self) -> bool {
            T::HOOKS.adds_regions.is_some()
        }

        fn describe_input_regions(&self, size: Size, regions: &mut InputRegionSink) {
            if let Some(adds_regions) = T::HOOKS.adds_regions {
                adds_regions(&self.shown(size), regions);
            }
            if T::HOOKS
                .passes_presses
                .is_some_and(|passes_presses| passes_presses(self.configuration()))
            {
                regions.pass_presses_through();
            }
        }

        fn visits_child_for_semantics(&self, child_slot: usize, size: Size) -> bool {
            T::HOOKS
                .visits
                .is_none_or(|visits| visits(&self.shown(size), child_slot))
        }

        fn describe_semantics_configuration(&self, semantics: &mut SemanticsConfiguration) {
            if let Some(describe) = T::HOOKS.semantics {
                describe(self.configuration(), semantics);
            }
        }

        fn excludes_semantics_subtree(&self) -> bool {
            T::HOOKS
                .excludes_semantics
                .is_some_and(|excludes| excludes(self.configuration()))
        }
    };
}

impl<T: Render<Children = Through>> RenderObject<BoxProtocol> for Mounted<T> {
    answers_of_both_protocols!();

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
        let in_area = ctx.is_within_own_size()
            && T::HOOKS
                .hit_shape
                .is_none_or(|hit_shape| hit_shape(&self.shown(size), position));
        if !in_area {
            return HitTestOutcome::miss();
        }
        self.hit_in_area(|| child_count > 0 && ctx.hit_test_child_at_offset(0, Offset::ZERO))
    }

    /// The hit test misses outside the size, and [`Hooks::hit_area`](super::Hooks::hit_area) is
    /// the one hook that reaches past it (ADR-0440).
    fn hit_test_stays_in_size(&self) -> bool {
        T::HOOKS.hit_area.is_none()
    }

    fn hit_slop_area(&self, size: Size, kind: PointerKind) -> Option<Rect> {
        T::HOOKS
            .hit_area
            .and_then(|hit_area| hit_area(&self.shown(size), kind))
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

    fn child_parent_data_type_id(&self) -> TypeId {
        TypeId::of::<BoxParentData>()
    }
}

impl<T: Render<Children = Through>> RenderObject<SliverProtocol> for Mounted<T> {
    answers_of_both_protocols!();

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

    /// The walk enters a sliver only at a position in its hit test extent, so that is the area.
    fn hit_test_raw(
        &self,
        position: MainAxisPosition,
        child_count: usize,
        size: Size,
        hit_child: &mut dyn FnMut(usize, Option<MainAxisPosition>, Option<Matrix4>) -> bool,
    ) -> HitTestOutcome {
        const {
            assert!(
                T::HOOKS.hit_shape.is_none() && T::HOOKS.hit_area.is_none(),
                "a render object with a `hit_shape` or a `hit_area` hook stands in a box tree \
                 alone: a sliver is hit in its hit test extent"
            );
        }
        let mut ctx = SliverHitTestContext::<Single, SliverPhysicalParentData>::new(
            position,
            size,
            child_count,
            ChildRects::NONE,
            hit_child,
        );
        self.hit_in_area(|| ctx.hit_test_child_at_layout_offset(0))
    }

    fn child_parent_data_type_id(&self) -> TypeId {
        TypeId::of::<SliverPhysicalParentData>()
    }
}
