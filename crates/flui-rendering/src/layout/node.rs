//! A configuration as a node of the two protocols.

use std::any::TypeId;

use flui_foundation::geometry::{Axis, Matrix4, Offset, Point, Rect, Size};
use flui_foundation::panic::FirstPanic;
use flui_foundation::{PopupId, Single};
use flui_interaction::events::PointerKind;
use flui_layer::TrackTime;
use flui_painting::paint::Clip;
use flui_semantics::SemanticsConfiguration;

use super::box_layout::{Commit, Question, Walk};
use super::children::InBox;
use super::hooks::Outside;
use super::{Boundary, BoxLayout, End, Hit, Line, Mounted, Render, Room, Shown, Targets, Through};
use crate::constraints::{BoxConstraints, SliverGeometry};
use crate::context::{
    BoxDryBaselineContext, BoxDryLayoutContext, BoxHitTestContext, BoxIntrinsicsContext,
    FragmentRecorder, PaintContext, SliverHitTestContext, SliverLayoutContext,
};
use crate::input_regions::InputRegionSink;
use crate::parent_data::{BoxParentData, SliverPhysicalParentData};
use crate::pipeline::{LocalRenderInvalidationHandle, TextSource};
use crate::protocol::{BoxProtocol, ChildRects, MainAxisPosition, Protocol, SliverProtocol};
use crate::storage::IntrinsicDimension;
use crate::traits::{HitTestOutcome, PaintClip, PaintEffects, RenderObject, TextBaseline};
use crate::{RenderResult, RenderUpdateImpact};

impl<T: Render> Mounted<T> {
    const fn shown(&self, size: Size) -> Shown<'_, T> {
        Shown::new(self.configuration(), size)
    }

    /// The size a box would take in `room`. Out of the picture it takes no room, and its child is not
    /// asked.
    fn answer(&self, room: Room, question: &Question<'_>, count: usize) -> RenderResult<Size>
    where
        T: BoxLayout,
    {
        if self.is_offstage() {
            return Ok(room.clamp(Size::ZERO));
        }
        self.size_in(room, question, count)
    }

    /// The size of a box in `room`, by one run of its layout over `count` children.
    fn size_in(&self, room: Room, walk: &dyn Walk, count: usize) -> RenderResult<Size>
    where
        T: BoxLayout,
    {
        let size = self
            .configuration()
            .layout(room, T::Children::lend(walk, count))?;
        // Out of the picture the child is laid out as it would be shown, and takes no room.
        if self.is_offstage() {
            return Ok(room.clamp(Size::ZERO));
        }
        // The size of the child itself is in the room, unless its layout failed: what stands in
        // for it stays as it is.
        if T::Children::PASSES_QUESTIONS_ON && count > 0 {
            return Ok(size);
        }
        Ok(room.clamp(size))
    }

    /// The clip that cuts the node now; `None` without the hook, and at [`Clip::None`].
    fn cut(&self, size: Size) -> Option<PaintClip> {
        T::HOOKS
            .clip
            .map(|clip| clip(&self.shown(size)))
            .filter(|clip| clip.behavior() != Clip::None)
    }

    /// Whether the node is out of the picture now, by [`Hooks::offstage`](super::Hooks::offstage).
    fn is_offstage(&self) -> bool {
        T::HOOKS
            .offstage
            .is_some_and(|offstage| offstage(self.configuration()))
    }

    /// What a position in the node's area meets.
    fn hit(&self) -> Hit {
        if self.is_offstage() {
            return Hit::NOTHING;
        }
        T::HOOKS
            .hit
            .map_or(Hit::CHILD, |hit| hit(self.configuration()))
    }

    /// The outcome of a position in the node's area. `hit_child` asks the child, at the position
    /// its layout committed, and `hit_self` whether the node itself is there.
    fn hit_in_area(
        &self,
        hit_child: impl FnOnce() -> bool,
        hit_self: impl FnOnce() -> bool,
    ) -> HitTestOutcome {
        let hit = self.hit();
        if hit.asks_child && hit_child() {
            return HitTestOutcome::new(true, !hit.lets_through);
        }
        if !hit_self() {
            return HitTestOutcome::miss();
        }
        HitTestOutcome::new(
            hit.own.registers_self(),
            hit.own.blocks_below() && !hit.lets_through,
        )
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
            if self.is_offstage() {
                return;
            }
            let mut ctx = PaintContext::<Single>::new(recorder, text, child_count, size);
            match T::HOOKS.paint {
                Some(paint) => paint(&self.shown(size), &mut ctx),
                None => ctx.paint_child(),
            }
        }

        fn skip_paint(&self) -> bool {
            T::HOOKS
                .skip_paint
                .is_some_and(|skip_paint| skip_paint(self.configuration()))
        }

        fn paint_effects(&self, size: Size) -> PaintEffects {
            // Over the nothing it paints, a filter or a blend mode would still change pixels.
            if self.is_offstage() {
                return PaintEffects::NONE;
            }
            let shown = self.shown(size);
            let effects = T::HOOKS
                .effects
                .map_or(PaintEffects::NONE, |effects| effects(&shown));
            match T::HOOKS.clip {
                Some(clip) => effects.with_clip(clip(&shown)),
                None => effects,
            }
        }

        fn draws_itself(&self) -> bool {
            T::HOOKS.paint.is_some()
        }

        fn is_repaint_boundary(&self) -> bool {
            T::HOOKS.boundary.is_some() || T::HOOKS.popup.is_some()
        }

        fn is_paint_anchor(&self) -> bool {
            T::HOOKS.popup.is_some() || matches!(T::HOOKS.boundary, Some(Boundary::PaintAnchor))
        }

        fn popup(&self) -> Option<PopupId> {
            T::HOOKS.popup.map(|popup| popup(self.configuration()))
        }

        fn joins_hits_below(&self) -> bool {
            self.hit().joins_below
        }

        fn blocks_hit_slop(&self) -> bool {
            self.hit().is_barrier()
        }

        fn targets(&self) -> Targets {
            T::HOOKS
                .targets
                .map_or(Targets::NONE, |targets| targets(self.configuration()))
        }

        fn reports_input_regions(&self) -> bool {
            T::HOOKS.adds_regions.is_some()
        }

        fn describe_input_regions(&self, size: Size, regions: &mut InputRegionSink) {
            if self.is_offstage() {
                return;
            }
            if let Some(adds_regions) = T::HOOKS.adds_regions {
                adds_regions(&self.shown(size), regions);
            }
            if T::HOOKS
                .claims_presses
                .is_some_and(|claims_presses| claims_presses(self.configuration()))
            {
                regions.claim_presses();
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

        fn attach(&mut self, handle: LocalRenderInvalidationHandle) {
            self.mount(handle);
        }

        fn detach(&mut self) {
            self.unmount();
        }

        fn sample_animations(&mut self, failure: &mut FirstPanic) -> RenderUpdateImpact {
            self.sample(failure)
        }

        fn track_settled(&mut self, at: TrackTime) -> RenderUpdateImpact {
            self.settle(at)
        }

        fn excludes_semantics_subtree(&self) -> bool {
            self.is_offstage()
                || T::HOOKS
                    .excludes_semantics
                    .is_some_and(|excludes| excludes(self.configuration()))
        }
    };
}

impl<T: BoxLayout> RenderObject<BoxProtocol> for Mounted<T> {
    answers_of_both_protocols!();

    fn perform_layout_raw(
        &mut self,
        ctx: &mut <BoxProtocol as Protocol>::ErasedLayoutContext<'_>,
    ) -> RenderResult<Size> {
        let room = Room::from(ctx.constraints());
        let count = ctx.child_count();
        // Hidden until the body places it, laid out or not.
        for slot in 0..count {
            ctx.leave_out_child(slot);
        }
        let walk = Commit::new(ctx, self.configuration().kind());
        self.size_in(room, &walk, count)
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
        let in_size = ctx.is_within_own_size();
        if (!in_size && matches!(T::HOOKS.outside, Outside::Misses))
            || self
                .cut(size)
                .is_some_and(|clip| !clip.contains(Point::new(position.dx, position.dy)))
        {
            return HitTestOutcome::miss();
        }
        let mut hit_child = || child_count > 0 && ctx.hit_test_child_at_layout_offset(0);
        if !in_size {
            return HitTestOutcome::from_hit(self.hit().asks_child && hit_child());
        }
        if T::HOOKS
            .hit_shape
            .is_some_and(|hit_shape| !hit_shape(&self.shown(size), position))
        {
            return HitTestOutcome::miss();
        }
        self.hit_in_area(hit_child, || {
            T::HOOKS
                .hit_self
                .is_none_or(|hit_self| hit_self(&self.shown(size), position))
        })
    }

    /// The hit test misses outside the size but for the hooks that reach past it (ADR-0440):
    /// [`Hooks::hit_area`](super::Hooks::hit_area),
    /// [`Hooks::bounds_no_hits`](super::Hooks::bounds_no_hits) and
    /// [`Hooks::asks_child_outside_size`](super::Hooks::asks_child_outside_size).
    fn hit_test_stays_in_size(&self) -> bool {
        T::HOOKS.hit_area.is_none() && matches!(T::HOOKS.outside, Outside::Misses)
    }

    fn describe_approximate_paint_clip(&self, _child_slot: usize, size: Size) -> Option<Rect> {
        self.cut(size).map(|clip| clip.approximate_bounds(size))
    }

    fn hit_slop_area(&self, size: Size, kind: PointerKind) -> Option<Rect> {
        T::HOOKS
            .hit_area
            .filter(|_| !self.is_offstage())
            .and_then(|hit_area| hit_area(&self.shown(size), kind))
    }

    fn constraints_hold(
        &self,
        cached_constraints: &BoxConstraints,
        cached_size: &Size,
        incoming_constraints: &BoxConstraints,
    ) -> bool {
        T::HOOKS.same_room.is_some_and(|same_room| {
            incoming_constraints.is_satisfied_by(*cached_size)
                && same_room(
                    self.configuration(),
                    Room::from(*cached_constraints),
                    Room::from(*incoming_constraints),
                )
        })
    }

    fn takes_rooms(&self) -> bool {
        true
    }

    fn content_size_raw(
        &self,
        room: Room,
        ctx: &mut BoxDryLayoutContext<'_>,
    ) -> RenderResult<Size> {
        let count = ctx.child_count();
        self.answer(room, &Question::new(ctx.route()), count)
    }

    /// The intrinsic as an old parent reads it: the content along one axis, tight across at the
    /// extent, or open across at infinity (ADR-0521 §8).
    fn intrinsic_raw(
        &self,
        dimension: IntrinsicDimension,
        extent: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        let count = ctx.child_count();
        if T::Children::PASSES_QUESTIONS_ON && count > 0 && !self.is_offstage() {
            return ctx.child_intrinsic(0, dimension, extent);
        }
        let (axis, end) = match dimension {
            IntrinsicDimension::MinWidth => (Axis::Horizontal, End::Least),
            IntrinsicDimension::MaxWidth => (Axis::Horizontal, End::Most),
            IntrinsicDimension::MinHeight => (Axis::Vertical, End::Least),
            IntrinsicDimension::MaxHeight => (Axis::Vertical, End::Most),
        };
        let mut room = Room::from(BoxConstraints::UNCONSTRAINED).asking(axis, end);
        if extent.is_finite() {
            room = room.give(axis.opposite(), extent..=extent);
        }
        let size = self.answer(room, &Question::new(ctx.route()), count)?;
        Ok(axis.select_size(size))
    }

    fn dry_layout_raw(
        &self,
        constraints: BoxConstraints,
        ctx: &mut BoxDryLayoutContext<'_>,
    ) -> RenderResult<Size> {
        let count = ctx.child_count();
        self.answer(Room::from(constraints), &Question::new(ctx.route()), count)
    }

    fn dry_baseline_raw(
        &self,
        constraints: BoxConstraints,
        baseline: TextBaseline,
        ctx: &mut BoxDryBaselineContext<'_>,
    ) -> RenderResult<Option<f64>> {
        let count = ctx.child_count();
        if self.is_offstage() || matches!(T::HOOKS.line, Line::None) || count == 0 {
            return Ok(None);
        }
        if T::Children::PASSES_QUESTIONS_ON {
            return ctx.child_dry_baseline(0, constraints, baseline);
        }
        let question = Question::new(ctx.route());
        self.size_in(Room::from(constraints), &question, count)?;
        question.line_of_child(baseline)
    }

    fn forwards_baseline_to_only_child(&self) -> bool {
        matches!(T::HOOKS.line, Line::Child) && !self.is_offstage()
    }

    fn child_parent_data_type_id(&self) -> TypeId {
        TypeId::of::<BoxParentData>()
    }
}

impl<T: Render<Children = Through>> RenderObject<SliverProtocol> for Mounted<T> {
    answers_of_both_protocols!();

    /// The child's geometry unchanged, a scroll offset correction included. Offstage it is nothing: a
    /// child out of the picture corrects no scroll.
    fn perform_layout_raw(
        &mut self,
        ctx: &mut <SliverProtocol as Protocol>::ErasedLayoutContext<'_>,
    ) -> RenderResult<SliverGeometry> {
        let mut ctx = SliverLayoutContext::<Single, SliverPhysicalParentData>::from_erased(ctx);
        if ctx.child_count() == 0 {
            return Ok(SliverGeometry::ZERO);
        }
        let constraints = *ctx.constraints();
        let geometry = ctx.layout_child(0, constraints)?;
        if self.is_offstage() {
            return Ok(SliverGeometry::ZERO);
        }
        Ok(geometry)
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
                T::HOOKS.clip.is_none()
                    && T::HOOKS.hit_shape.is_none()
                    && T::HOOKS.hit_self.is_none()
                    && T::HOOKS.hit_area.is_none()
                    && !matches!(T::HOOKS.outside, Outside::ChildShownElsewhere),
                "a render object with a `clip`, a `hit_shape`, a `hit_self` or a `hit_area` hook, or \
                 that `asks_child_outside_size`, stands in a box tree alone: a sliver is hit in \
                 its hit test extent"
            );
        }
        const {
            assert!(
                T::HOOKS.popup.is_none(),
                "a render object with a `popup` hook stands in a box tree alone: a popup's surface \
                 shows a box"
            );
        }
        let mut ctx = SliverHitTestContext::<Single, SliverPhysicalParentData>::new(
            position,
            size,
            child_count,
            ChildRects::NONE,
            hit_child,
        );
        self.hit_in_area(|| ctx.hit_test_child_at_layout_offset(0), || true)
    }

    fn child_parent_data_type_id(&self) -> TypeId {
        TypeId::of::<SliverPhysicalParentData>()
    }
}
