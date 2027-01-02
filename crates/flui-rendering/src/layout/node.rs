//! A configuration as a node of the two protocols.

use std::any::TypeId;

use flui_foundation::geometry::{Axis, Matrix4, Offset, Point, Rect, Size};
use flui_foundation::inspect::Fields;
use flui_foundation::{PopupId, Single};
use flui_interaction::events::PointerKind;
use flui_layer::TrackTime;
use flui_painting::paint::Clip;
use flui_semantics::{SemanticsConfiguration, SemanticsRegions};

use super::box_layout::{Commit, Question, Reader, Walk, line_seen_from_above};
use super::children::{InBox, InSliver};
use super::hooks::{Cut, HitAt, Outside};
use super::memory::{DueDraft, Leaves, Outcome, Recall, Settled};
use super::shown::{ChildPlace, Presented, SliverLaid};
use super::{
    Boundary, BoxLayout, Children, End, Hit, LaidOutNode, LayoutContext, Line, Mounted, Pose,
    Render, Room, Sampling, Targets, Verdict,
};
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
use crate::traits::{
    ContentFit, HitTestOutcome, LineOwner, PaintClip, PaintEffects, PaintTransform, RenderObject,
    TextBaseline,
};
use crate::{RenderResult, RenderUpdateImpact};

/// How the child of a box is seen in it.
enum ChildPresentation {
    /// Where the layout placed it.
    InPlace,
    /// Through a matrix that leaves an area of it.
    Under(Presented),
    /// Not at all.
    Nowhere,
}

/// Whether a type names a hook [`RenderObject::paint_effects`] reads.
const fn draws_with_effects<T: Render>() -> bool {
    T::HOOKS.effects.is_some()
        || T::HOOKS.transform.is_some()
        || T::HOOKS.present.is_some()
        || matches!(T::HOOKS.cut, Cut::Layer(_))
}

/// Whether the picture of a type is that of its children, each where the layout put it, and nothing else:
/// it names no hook that draws, cuts, moves or hides any of it.
const fn only_holds_children<T: Render>() -> bool {
    !draws_with_effects::<T>()
        && T::HOOKS.paint.is_none()
        && matches!(T::HOOKS.cut, Cut::Nothing)
        && T::HOOKS.offstage.is_none()
        && T::HOOKS.popup.is_none()
        && !matches!(T::HOOKS.boundary, Some(Boundary::PaintAnchor))
}

impl<T: Render> Mounted<T> {
    fn laid_out_node(&self, size: Size) -> LaidOutNode<'_, T> {
        LaidOutNode::new(
            self.configuration(),
            size,
            self.child_place(),
            self.laid(),
            self.left(),
        )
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
        // Nothing follows from a question.
        self.size_in(room, question, count, &mut Outcome::new())
    }

    /// The size of a box in `room`, by one run of its layout over `count` children, which leaves
    /// `outcome`.
    fn size_in(
        &self,
        room: Room,
        walk: &dyn Walk,
        count: usize,
        outcome: &mut Outcome<T>,
    ) -> RenderResult<Size>
    where
        T: BoxLayout,
    {
        let size = self.configuration().layout(
            room,
            T::Children::lend(walk, count),
            &mut LayoutContext::new(self.memory(), outcome, walk),
        )?;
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

    /// The clip that cuts the node or its child now; `None` without the hook, and at [`Clip::None`].
    fn cut(&self, size: Size) -> Option<PaintClip> {
        T::HOOKS
            .cut
            .shape(&self.laid_out_node(size))
            .filter(|clip| clip.behavior() != Clip::None)
    }

    /// Whether the clip leaves `at`, in the coordinates the node paints in, to be hit.
    fn leaves(&self, size: Size, at: Point) -> bool {
        self.cut(size)
            .is_none_or(|clip| !clip.is_empty() && clip.contains(at))
    }

    /// What assistive technology and the input regions are told the child in `slot` is cut to: of
    /// one that [`Hooks::visits`](super::Hooks::visits) leaves out, nothing.
    fn cut_told_of(&self, slot: usize, size: Size) -> Option<Rect> {
        self.cut(size)
            .filter(|_| self.visits(slot, size))
            .map(|clip| clip.approximate_bounds(size))
    }

    /// Whether the child in `slot` is presented to assistive technology and to the collection of
    /// input regions.
    fn presents(&self, slot: usize, size: Size) -> bool {
        !self.is_awaiting_layout()
            && !matches!(self.seen(size), ChildPresentation::Nowhere)
            && !self.is_only_drawn(slot)
            && self.visits(slot, size)
    }

    fn visits(&self, slot: usize, size: Size) -> bool {
        T::HOOKS
            .visits
            .is_none_or(|visits| visits(&self.laid_out_node(size), slot))
    }

    /// Where the line of `kind` is.
    fn line(&self, kind: TextBaseline) -> Line {
        T::HOOKS
            .line
            .map_or(T::Children::LINE, |line| line(self.configuration(), kind))
    }

    /// The line a run left, by [`Hooks::kept_line`](super::Hooks::kept_line).
    fn line_in(left: &T::Left, kind: TextBaseline) -> Option<f64> {
        let line = T::HOOKS.kept_line?(left.value()?, kind)?;
        line_seen_from_above(line, 0.0)
    }

    /// How the child is seen in a box of `size`.
    fn seen(&self, size: Size) -> ChildPresentation {
        let Some(present) = T::HOOKS.present else {
            return ChildPresentation::InPlace;
        };
        match present(&self.laid_out_node(size)) {
            Some(presented) if !presented.is_collapsed() => ChildPresentation::Under(presented),
            _ => ChildPresentation::Nowhere,
        }
    }

    /// The matrix the box is drawn under, its child included, whether that is a layer, a plain
    /// move or leaves no area.
    fn matrix_of_whole(&self, size: Size) -> Option<Matrix4>
    where
        Self: RenderObject<BoxProtocol>,
    {
        match T::HOOKS.transform {
            Some(_) => self.pose(size)?.at_rest(),
            None => RenderObject::<BoxProtocol>::paint_effects(self, size)
                .and_then(|effects| effects.matrix_at_rest()),
        }
    }

    /// How the whole box is shown.
    fn pose(&self, size: Size) -> Option<Pose> {
        T::HOOKS
            .transform
            .and_then(|transform| transform(&self.laid_out_node(size)))
    }

    /// Draws the node and its children in a box of `size`.
    fn paint_content(
        &self,
        ctx: &mut PaintContext<'_, <T::Children as Children>::Arity>,
        size: Size,
    ) {
        if let Some(paint) = T::HOOKS.paint {
            return paint(&self.laid_out_node(size), ctx);
        }
        match self.seen(size) {
            ChildPresentation::InPlace => ctx.paint_children_in_order(),
            // A matrix that is no move is in `paint_effects`.
            ChildPresentation::Under(presented) => match presented.as_move() {
                Some(by) => ctx.paint_slot_at(0, self.child_place().origin() + by),
                None => ctx.paint_children_in_order(),
            },
            ChildPresentation::Nowhere => {}
        }
    }

    /// Whether the node is out of the picture now, by [`Hooks::offstage`](super::Hooks::offstage).
    fn is_offstage(&self) -> bool {
        T::HOOKS
            .offstage
            .is_some_and(|offstage| offstage(self.configuration()))
    }

    /// Whether nothing of the node is painted or hit now: it is [offstage](Self::is_offstage), or
    /// its hooks wait for a layout to end.
    fn is_out_of_picture(&self) -> bool {
        self.is_offstage() || self.is_awaiting_layout()
    }

    /// What a position in the node's area meets.
    fn hit(&self) -> Hit {
        if self.is_out_of_picture() {
            return Hit::NOTHING;
        }
        match T::HOOKS.hit {
            Some(hit) => hit(self.configuration()),
            // The two hooks say all of where the node itself is hit, also where it has no child.
            None if T::HOOKS.hit_over_child.is_some() || T::HOOKS.hit_under_child.is_some() => {
                Hit::CHILD
            }
            None => T::Children::HIT,
        }
    }

    /// Whether the child in `slot` is a part of the picture alone.
    fn is_only_drawn(&self, slot: usize) -> bool {
        T::HOOKS
            .only_drawn
            .is_some_and(|only_drawn| only_drawn(self.configuration(), slot))
    }

    /// Asks the children of a box at the position of `ctx`, where they are seen, the last first.
    fn hit_children_as_seen(
        &self,
        size: Size,
        ctx: &mut BoxHitTestContext<'_, <T::Children as Children>::Arity, BoxParentData>,
    ) -> bool {
        let presented = match self.seen(size) {
            ChildPresentation::Nowhere => return false,
            ChildPresentation::Under(presented) if presented.is_hit_where_seen() => presented,
            ChildPresentation::Under(_) | ChildPresentation::InPlace => {
                let asks_each = T::HOOKS.only_drawn.is_some();
                let runs = T::HOOKS
                    .in_runs
                    .filter(|_| !asks_each)
                    .and_then(|runs| runs(&self.laid_out_node(size)));
                if let Some(runs) = runs {
                    return ctx.hit_test_children_in_runs(runs);
                }
                let in_sequence = T::HOOKS
                    .in_sequence
                    .filter(|_| !asks_each)
                    .and_then(|axis| axis(self.configuration()));
                if let Some(axis) = in_sequence {
                    return ctx.hit_test_children_in_sequence(axis);
                }
                return (0..ctx.child_count())
                    .rev()
                    .filter(|&slot| !self.is_only_drawn(slot))
                    .any(|slot| ctx.hit_test_child_at_layout_offset(slot));
            }
        };
        // The map the matrix makes of the plane, as the walk inverts any other (ADR-0113, ADR-0437).
        let origin = self.child_place().origin();
        let forward =
            presented.matrix().flattened() * Matrix4::translation(origin.dx, origin.dy, 0.0);
        let at = ctx.offset();
        let Some((x, y)) = forward
            .try_inverse()
            .and_then(|inverse| inverse.unproject_to_plane(at.dx, at.dy))
        else {
            return false;
        };
        ctx.with_transform(forward, |ctx| ctx.hit_test_child(0, Offset::new(x, y)))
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
            if self.is_out_of_picture() {
                return;
            }
            let mut ctx = PaintContext::<<T::Children as Children>::Arity>::new(
                recorder,
                text,
                child_count,
                size,
            );
            match self
                .cut(size)
                .filter(|_| matches!(T::HOOKS.cut, Cut::InPaint(_)))
            {
                // Nothing recorded in it is seen, so a sliver records nothing. A box does all
                // the same: a leader in it still leads.
                Some(clip) if clip.is_empty() && self.laid().is_some() => {}
                Some(clip) => ctx.with_clip(clip, |ctx| self.paint_content(ctx, size)),
                None => self.paint_content(&mut ctx, size),
            }
        }

        fn skip_paint(&self, size: Size) -> bool {
            T::HOOKS
                .skip_paint
                .is_some_and(|skip_paint| skip_paint(self.configuration()))
                || self.pose(size).is_some_and(|pose| pose.is_collapsed())
        }

        fn paint_effects(&self, size: Size) -> Option<PaintEffects> {
            // Most types draw with no effect, and answer so without asking a hook.
            if const { !draws_with_effects::<T>() } {
                return None;
            }
            // Over the nothing it paints, a filter or a blend mode would still change pixels.
            if self.is_out_of_picture() {
                return None;
            }
            let shown = self.laid_out_node(size);
            let mut effects = T::HOOKS.effects.map(|effects| effects(&shown));
            // A plain move is `own_move`.
            if let Some(pose) = self.pose(size) {
                pose.draw_on(&mut effects);
            }
            if let ChildPresentation::Under(presented) = self.seen(size)
                && presented.as_move().is_none()
            {
                effects.get_or_insert_with(|| PaintEffects::NONE).transform =
                    Some(PaintTransform::at_rest(*presented.matrix()));
            }
            if let Cut::Layer(clip) = T::HOOKS.cut
                && let Some(clip) = clip(&shown)
            {
                effects.get_or_insert_with(|| PaintEffects::NONE).clip = Some(clip);
            }
            effects
        }

        fn only_holds_children(&self) -> bool {
            !self.is_awaiting_layout() && const { only_holds_children::<T>() }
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
            if self.is_out_of_picture() {
                return;
            }
            if let Some(adds_regions) = T::HOOKS.adds_regions {
                adds_regions(&self.laid_out_node(size), regions);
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
            self.presents(child_slot, size)
        }

        fn content_fit(&self, _: Size) -> ContentFit {
            if T::HOOKS.holds_children {
                ContentFit::HoldsChildren
            } else {
                ContentFit::Unjudged
            }
        }

        fn describe_semantics_configuration(&self, semantics: &mut SemanticsConfiguration) {
            if let Some(describe) = T::HOOKS.semantics {
                describe(self.configuration(), semantics);
            }
        }

        fn semantics_regions(&self, size: Size) -> SemanticsRegions {
            T::HOOKS
                .semantics_regions
                .filter(|_| !self.is_out_of_picture())
                .map_or_else(SemanticsRegions::default, |regions| {
                    regions(&self.laid_out_node(size))
                })
        }

        fn attach(&mut self, handle: LocalRenderInvalidationHandle) {
            self.mount(handle);
        }

        fn detach(&mut self) {
            self.unmount();
        }

        fn sample_animations(&mut self, sampling: &mut Sampling) -> RenderUpdateImpact {
            self.sample(sampling)
        }

        fn take_draft(&mut self) -> Option<DueDraft> {
            Self::take_draft(self)
        }

        fn settle_draft(&mut self, draft: DueDraft, verdict: Verdict) -> Option<Settled> {
            Self::settle_draft(self, draft, verdict)
        }

        fn describe_approximate_paint_clip(&self, child_slot: usize, size: Size) -> Option<Rect> {
            self.cut_told_of(child_slot, size)
        }

        fn inspect_layout(&self, size: Size, out: &mut Fields<'_>) {
            if let Some(inspect) = T::HOOKS.inspect {
                inspect(&self.laid_out_node(size), out);
            }
            self.inspect_memory(out);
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

        fn reading_rank(&self) -> i32 {
            T::HOOKS
                .reading_rank
                .map_or(0, |hook| hook(self.configuration()))
        }
    };
}

impl<T: BoxLayout> RenderObject<BoxProtocol> for Mounted<T> {
    answers_of_both_protocols!();

    fn own_move(&self, size: Size) -> Option<Offset> {
        self.pose(size)?.own_move()
    }

    /// The matrix the child is seen through moves the child alone, not the box itself.
    fn drawn_transform(&self, size: Size) -> Option<Matrix4> {
        match T::HOOKS.present {
            Some(_) => None,
            None => self.matrix_of_whole(size),
        }
    }

    /// In the coordinates the child is seen in, whether the matrix is a layer, a plain move or
    /// leaves no area of it.
    fn apply_paint_transform(
        &self,
        _: usize,
        child_offset: Offset,
        size: Size,
        transform: &mut Matrix4,
    ) {
        let seen = match T::HOOKS.present {
            Some(present) => present(&self.laid_out_node(size)).map(|seen| *seen.matrix()),
            None => self.matrix_of_whole(size),
        };
        if let Some(seen) = seen {
            *transform *= seen;
        }
        transform.translate_within(child_offset.dx, child_offset.dy);
    }

    fn perform_layout_raw(
        &mut self,
        ctx: &mut <BoxProtocol as Protocol>::ErasedLayoutContext<'_>,
    ) -> RenderResult<Size> {
        self.begin_layout();
        let constraints = ctx.constraints();
        let room = Room::from(constraints);
        let count = ctx.child_count();
        // Hidden until the body places it, laid out or not.
        for slot in 0..count {
            ctx.leave_out_child(slot);
        }
        let walk = Commit::new(ctx, self.configuration().kind());
        let mut outcome = Outcome::new();
        let size = self.size_in(room, &walk, count, &mut outcome)?;
        let placed = walk.placement();

        if (T::Children::KEEPS_PLACE
            || T::Recall::KEEPS_DRAFTS
            || size_of::<T::Left>() > 0
            || outcome.contribution.is_some())
            && BoxProtocol::validate_layout_output("Mounted", &constraints, &size).is_ok()
        {
            let place = ChildPlace {
                rect: placed.map(|placed| placed.rect),
                // Over a stand-in for a failed descendant a child is shown where it was placed, and
                // what it really takes is not known. One that is not shown decides nothing.
                is_sound: placed.is_none_or(|placed| placed.is_sound),
            };
            // First, since one that panics fails the layout.
            self.contribute(outcome.contribution);
            self.end_layout(place, size);
            self.leave(outcome.draft);
            self.show(outcome.left);
        }
        Ok(size)
    }

    fn hit_test_raw(
        &self,
        position: Offset,
        child_count: usize,
        size: Size,
        hit_child: &mut dyn FnMut(usize, Option<Offset>, Option<Matrix4>) -> bool,
    ) -> HitTestOutcome {
        self.hit_test_raw_with_child_rects(position, child_count, size, ChildRects::NONE, hit_child)
    }

    fn hit_test_raw_with_child_rects(
        &self,
        position: Offset,
        child_count: usize,
        size: Size,
        child_rects: ChildRects<'_>,
        hit_child: &mut dyn FnMut(usize, Option<Offset>, Option<Matrix4>) -> bool,
    ) -> HitTestOutcome {
        let mut ctx = BoxHitTestContext::<<T::Children as Children>::Arity, BoxParentData>::new(
            position,
            size,
            child_count,
            child_rects,
            hit_child,
        );
        const {
            assert!(
                T::HOOKS.present.is_none()
                    || (T::HOOKS.paint.is_none() && T::Children::KNOWS_PLACE),
                "a render object with a `present` hook has no `paint` hook, and children that say \
                 where the child lies: `Through`, or `One<BoxProtocol, Kept>`"
            );
        }
        const {
            assert!(
                T::HOOKS.present.is_none()
                    || (T::HOOKS.only_drawn.is_none() && !matches!(T::HOOKS.cut, Cut::InPaint(_))),
                "a render object with a `present` hook has no `only_drawn` hook, since its child is \
                 the one shown, and no `clip_in_paint` hook, since the matrix would move the clip"
            );
        }
        const {
            assert!(
                T::HOOKS.transform.is_none()
                    || (T::HOOKS.present.is_none()
                        && matches!(T::HOOKS.cut, Cut::Nothing)
                        && T::HOOKS.popup.is_none()
                        && T::HOOKS.hit_area.is_none()
                        && T::HOOKS.semantics.is_none()
                        && T::HOOKS.semantics_regions.is_none()
                        && T::HOOKS.adds_regions.is_none()
                        && T::HOOKS.claims_presses.is_none()
                        && T::HOOKS.passes_presses.is_none()),
                "a render object with a `transform` hook has no `present`, `clip`, `clip_in_paint`, \
                 `clip_child`, \
                 `popup`, `hit_area`, `semantics`, `semantics_regions`, `adds_regions`, \
                 `claims_presses` or `passes_presses` hook: those are read where the box lies, not \
                 where the matrix shows it"
            );
        }
        const {
            assert!(
                !matches!(T::HOOKS.cut, Cut::Child(_)) || T::HOOKS.paint.is_some(),
                "a render object with a `clip_child` hook has a `paint` hook, which opens that clip \
                 around the child: `clip` and `clip_in_paint` cut a node that draws nothing outside"
            );
        }
        const {
            assert!(
                (T::HOOKS.hit_over_child.is_none() && T::HOOKS.hit_under_child.is_none())
                    || (T::HOOKS.hit.is_none() && T::HOOKS.hit_self.is_none()),
                "a render object with a `hit_over_child` or a `hit_under_child` hook has no `hit` and \
                 no `hit_self` hook: the first two say all of where the node itself is hit"
            );
        }
        const {
            assert!(
                T::HOOKS.line.is_none() || T::HOOKS.kept_line.is_none(),
                "a render object with a `kept_line` hook has no `line` hook: its line is what the \
                 layout left"
            );
        }
        const {
            assert!(
                T::HOOKS.line.is_none() || T::Children::MAY_HAVE_CHILD,
                "a render object without children has no `line` hook: a line is read below a node \
                 that has a child"
            );
        }
        let in_size = ctx.is_within_own_size();
        let is_left = || self.leaves(size, Point::new(position.dx, position.dy));
        let cuts_child_alone = matches!(T::HOOKS.cut, Cut::Child(_));
        if (!in_size && matches!(T::HOOKS.outside, Outside::Misses))
            || (!cuts_child_alone && !is_left())
        {
            return HitTestOutcome::miss();
        }
        let mut hit_child = || {
            (!cuts_child_alone || is_left())
                && T::HOOKS
                    .hit_child
                    .is_none_or(|hit_child| hit_child(&self.laid_out_node(size), position))
                && self.hit_children_as_seen(size, &mut ctx)
        };
        if !in_size {
            return HitTestOutcome::from_hit(self.hit().asks_child && hit_child());
        }
        if T::HOOKS
            .hit_shape
            .is_some_and(|hit_shape| !hit_shape(&self.laid_out_node(size), position))
        {
            return HitTestOutcome::miss();
        }
        // Where the node says itself what of it is hit, with a cursor of the position.
        let part_hit = |part: Option<HitAt<T>>| {
            part.filter(|_| !self.is_out_of_picture())
                .and_then(|part| part(&self.laid_out_node(size), position))
                .map(|cursor| HitTestOutcome::from_hit(true).with_cursor(cursor))
        };
        if let Some(over) = part_hit(T::HOOKS.hit_over_child) {
            return over;
        }
        let outcome = self.hit_in_area(hit_child, || {
            T::HOOKS
                .hit_self
                .is_none_or(|hit_self| hit_self(&self.laid_out_node(size), position))
        });
        if outcome.add_self {
            return outcome;
        }
        part_hit(T::HOOKS.hit_under_child).unwrap_or(outcome)
    }

    /// The hit test misses outside the size but for the hooks that reach past it (ADR-0440):
    /// [`Hooks::hit_area`](super::Hooks::hit_area), [`Hooks::transform`](super::Hooks::transform),
    /// [`Hooks::bounds_no_hits`](super::Hooks::bounds_no_hits) and
    /// [`Hooks::asks_child_outside_size`](super::Hooks::asks_child_outside_size).
    fn hit_test_stays_in_size(&self) -> bool {
        T::HOOKS.hit_area.is_none()
            && T::HOOKS.transform.is_none()
            && matches!(T::HOOKS.outside, Outside::Misses)
    }

    /// The walk refuses a collapsed matrix, which has no inverse.
    fn hit_test_transform(&self, size: Size, at: TrackTime) -> Option<Matrix4> {
        self.pose(size)?.hit_through(at)
    }

    fn hit_slop_area(&self, size: Size, kind: PointerKind) -> Option<Rect> {
        T::HOOKS
            .hit_area
            .filter(|_| !self.is_offstage())
            .and_then(|hit_area| hit_area(&self.laid_out_node(size), kind))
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
        if T::HOOKS.kept_line.is_some() && !self.is_offstage() {
            let mut outcome = Outcome::new();
            let question = Question::new(ctx.route());
            self.size_in(Room::from(constraints), &question, count, &mut outcome)?;
            return Ok(Self::line_in(&outcome.left, baseline));
        }
        if self.is_offstage() || count == 0 {
            return Ok(None);
        }
        let reader = match self.line(baseline) {
            Line::Child => Reader::First,
            Line::Of(slot) if slot < count => Reader::Of(slot),
            Line::Highest => Reader::Highest,
            Line::Of(_) | Line::None => return Ok(None),
            Line::At(line) => return Ok(line_seen_from_above(line, 0.0)),
        };
        if T::Children::PASSES_QUESTIONS_ON {
            return ctx.child_dry_baseline(0, constraints, baseline);
        }
        let question = Question::about_line(ctx.route(), reader);
        self.size_in(
            Room::from(constraints),
            &question,
            count,
            &mut Outcome::new(),
        )?;
        question.line_of_children(baseline)
    }

    fn line_owner(&self, baseline: TextBaseline) -> LineOwner {
        if self.is_offstage() || T::HOOKS.kept_line.is_some() {
            return LineOwner::Itself;
        }
        match self.line(baseline) {
            Line::Child => LineOwner::FirstChild,
            Line::Of(slot) => LineOwner::Child(slot),
            Line::Highest => LineOwner::HighestChild,
            Line::At(line) if line_seen_from_above(line, 0.0).is_some() => LineOwner::FirstChild,
            Line::At(_) | Line::None => LineOwner::Itself,
        }
    }

    fn actual_baseline_raw(&self, baseline: TextBaseline) -> RenderResult<Option<f64>> {
        if T::HOOKS.kept_line.is_some() && !self.is_offstage() {
            return Ok(Self::line_in(self.left(), baseline));
        }
        // The walk asks once it found a child, and walks on where the answer is `None`.
        Ok(match self.line(baseline) {
            Line::At(line) if !self.is_offstage() => line_seen_from_above(line, 0.0),
            _ => None,
        })
    }

    fn child_parent_data_type_id(&self) -> TypeId {
        TypeId::of::<<T::Children as InBox>::Data>()
    }
}

impl<T: Render<Children: InSliver>> RenderObject<SliverProtocol> for Mounted<T> {
    answers_of_both_protocols!();

    /// The child's geometry unchanged, a scroll offset correction included. Offstage it is nothing: a
    /// child out of the picture corrects no scroll.
    fn perform_layout_raw(
        &mut self,
        ctx: &mut <SliverProtocol as Protocol>::ErasedLayoutContext<'_>,
    ) -> RenderResult<SliverGeometry> {
        let mut ctx = SliverLayoutContext::<Single, SliverPhysicalParentData>::from_erased(ctx);
        self.begin_layout();
        if ctx.child_count() == 0 {
            return Ok(SliverGeometry::ZERO);
        }
        let constraints = *ctx.constraints();
        let mut geometry = ctx.layout_child(0, constraints)?;
        if self.is_offstage() {
            return Ok(SliverGeometry::ZERO);
        }
        if let Some(hook) = T::HOOKS.moves_along {
            geometry.moves_along =
                (geometry.moves_along).and(hook(self.configuration(), &constraints, &geometry));
        }
        // The walk refuses a geometry that does not hold together, and the node then has no layout.
        if T::Children::KEEPS_LAYOUT && geometry.validation_error().is_none() {
            self.end_sliver_layout(SliverLaid {
                constraints: ctx.served_child_constraints(0).unwrap_or(constraints),
                geometry,
            });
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
                T::HOOKS.hit_shape.is_none()
                    && T::HOOKS.hit_self.is_none()
                    && T::HOOKS.hit_area.is_none()
                    && T::HOOKS.hit_over_child.is_none()
                    && T::HOOKS.hit_under_child.is_none()
                    && !matches!(T::HOOKS.outside, Outside::ChildShownElsewhere),
                "a render object with a `hit_shape`, a `hit_self`, a `hit_area`, a `hit_over_child` or a \
                 `hit_under_child` hook, or that \
                 `asks_child_outside_size`, stands in a box tree alone: a sliver is hit in its hit \
                 test extent"
            );
        }
        const {
            assert!(
                T::HOOKS.popup.is_none(),
                "a render object with a `popup` hook stands in a box tree alone: a popup's surface \
                 shows a box"
            );
        }
        const {
            assert!(
                T::HOOKS.present.is_none(),
                "a render object with a `present` hook stands in a box tree alone: a sliver states a \
                 transform where it places a child"
            );
        }
        const {
            assert!(
                T::HOOKS.transform.is_none() && T::HOOKS.hit_child.is_none(),
                "a render object with a `transform` or a `hit_child` hook stands in a box tree \
                 alone: a sliver states a transform where it places a child, and is hit in its hit \
                 test extent"
            );
        }
        const {
            assert!(
                match T::HOOKS.cut {
                    Cut::Nothing => true,
                    Cut::Child(_) => false,
                    _ => T::Children::KEEPS_LAYOUT,
                },
                "a render object with a `clip` or a `clip_in_paint` hook stands in a sliver tree \
                 with the children `Through<Kept>` alone, since the clip is computed from the last \
                 layout, and one with a `clip_child` hook in a box tree alone"
            );
        }
        if self.is_awaiting_layout()
            || self
                .laid()
                .is_some_and(|laid| !self.leaves(size, laid.paint_position(position)))
        {
            return HitTestOutcome::miss();
        }
        let mut ctx = SliverHitTestContext::<Single, SliverPhysicalParentData>::new(
            position,
            size,
            child_count,
            ChildRects::NONE,
            hit_child,
        );
        self.hit_in_area(
            || !self.is_only_drawn(0) && ctx.hit_test_child_at_layout_offset(0),
            || true,
        )
    }

    fn child_parent_data_type_id(&self) -> TypeId {
        TypeId::of::<SliverPhysicalParentData>()
    }
}
