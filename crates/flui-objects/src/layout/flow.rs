//! `RenderFlow` — positions children with paint-time transform matrices
//! chosen by a [`FlowDelegate`], instead of layout-time offsets.
//!
//! Every other multi-child render object in this crate positions children
//! during layout (`ctx.position_child`); `RenderFlow` never does — every
//! child is positioned at [`Offset::ZERO`] by layout and repositioned purely
//! by paint-time [`FlowDelegate::paint_children`] transforms, so moving
//! children costs a repaint, not a relayout.
//!
//! # Hit-testing what was painted
//!
//! [`RenderBox::paint`] records the `(paint_order, transforms)` the delegate
//! chose into a per-node record, and [`RenderFlow::hit_test`] walks that
//! record: a hit lands on the child where it is on screen, runs no delegate
//! code and allocates nothing. A delegate whose state changed since the last
//! paint (its repaint listenable marks paint) is hit where it still shows
//! until the repaint lands. Before the first paint nothing is on screen, and
//! nothing is hit.
//!
//! The record lives in the render object, not in parent data: it is the
//! flow's own paint output, read only by the flow. `RenderFlow` uses plain
//! [`BoxParentData`].
//!
//! Semantics and coordinate mapping replay [`FlowDelegate::paint_children`]
//! against a non-drawing [`FlowPaintingContext::for_replay`] context instead
//! — legitimate because `paint_children` is contractually a pure function of
//! the delegate's own state plus child sizes (the same assumption
//! `should_repaint`/`should_relayout` already rely on), and a coordinate
//! query has to answer before the first paint too.
//!
//! # Repaint listenable
//!
//! Per ADR-0013, [`FlowDelegate::repaint`] returns an optional `Listenable`
//! that [`RenderBox::attach`] subscribes to (marking this node needing paint
//! on notify) and [`RenderBox::detach`] tears down; a delegate swap migrates
//! the subscription (as `RenderCustomPaint` does).
//!
//! # Coordinate mapping
//!
//! `apply_paint_transform` replays `paint_children` to recover the child's
//! paint matrix; the transform-to and
//! local-to-global queries live on `PipelineOwner`, because a FLUI render
//! object has no parent link.
//!
//! Semantics replays that same presentation to omit unpainted children and
//! apply their transforms within the flow's clip. Reading order remains
//! declarative child order independently of the delegate's stacking order.
//!
//! Per-child opacity is a group effect in the same transform scope. Zero
//! opacity omits the child from presentation, hit-testing and semantics;
//! partial opacity retains geometry and input without relayout.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::Variable;
use flui_foundation::geometry::{Matrix4, Offset, Point, Rect, Size};
use flui_foundation::panic::FirstPanic;
use flui_painting::paint::Clip;

use flui_rendering::{
    constraints::BoxConstraints,
    context::{
        BoxDryLayoutContext, BoxHitTestContext, BoxIntrinsicsContext, BoxLayoutContext,
        PaintContext,
    },
    delegates::{FlowDelegate, FlowPaintingContext},
    parent_data::BoxParentData,
    pipeline::LocalRenderInvalidationHandle,
    traits::{PaintClip, PaintEffects, RenderBox},
};

use crate::subscription::RenderSubscription;

/// What one [`FlowDelegate::paint_children`] call presented: the children in
/// paint order and each child's transform (`None` when it was not painted).
#[derive(Debug, Default)]
struct FlowPresentation {
    order: Vec<usize>,
    transforms: Vec<Option<Matrix4>>,
    /// The painting context's double-paint guard, kept for its storage.
    painted: Vec<bool>,
}

impl FlowPresentation {
    /// Empties the record for a pass over `children`, keeping its storage.
    fn reset(&mut self, children: usize) {
        self.order.clear();
        self.transforms.clear();
        self.transforms.resize(children, None);
        self.painted.clear();
        self.painted.resize(children, false);
    }
}

/// Positions children with paint-time transform matrices chosen by a
/// [`FlowDelegate`], rather than layout-time offsets.
///
/// See the module docs for why this needs no custom parent data and how
/// hit-testing reads what paint presented.
// NOT `Clone`: holds live per-node lifecycle state (a `LocalRenderInvalidationHandle` bound to
// its `RenderId` + a repaint-`Listenable` subscription id). Cloning would
// duplicate an id the clone does not own — move-only, like `RenderCustomPaint`
// / `RenderAnimatedSize` (the ADR-0013 siblings).
#[derive(Debug)]
pub struct RenderFlow {
    delegate: Rc<dyn FlowDelegate>,
    clip_behavior: Clip,
    /// Cached during [`RenderBox::perform_layout`]; read by
    /// [`RenderBox::paint`] and [`RenderBox::hit_test`] to hand
    /// [`FlowPaintingContext`] the child sizes without touching the
    /// (layout-only) child-layout context again.
    child_sizes: Vec<Size>,
    /// What the last completed [`RenderBox::paint`] presented, read by
    /// [`RenderBox::hit_test`]. Wrapped in [`Rc`] so `hit_test` clones the
    /// handle and drops its [`RefCell`] borrow before calling descendant hit
    /// tests, while steady-state `paint` mutates uniquely owned buffers in
    /// place through [`Rc::get_mut`].
    painted: RefCell<Rc<FlowPresentation>>,
    /// The buffer the next paint records into; it and `painted` trade
    /// places after every completed paint, so their storage is reused.
    spare: RefCell<Rc<FlowPresentation>>,
    /// Cached replay presentation shared across `visits_child_for_semantics`
    /// and `apply_paint_transform` while attached, avoiding `O(N^2)` delegate
    /// replays and `Vec` allocations. Wrapped in [`Rc`] so cache hits drop the
    /// [`RefCell`] borrow before invoking the reader closure.
    replayed: RefCell<Rc<FlowPresentation>>,
    /// `(replay_epoch, size)` under which `replayed` was last recorded, or
    /// `None` when invalidated or mid-replay.
    replayed_at: Cell<Option<(u64, Size)>>,
    /// Monotonic invalidation counter bumped on `perform_layout`, `paint`,
    /// `set_delegate`, `attach`, `detach`, and `delegate.repaint()` listener
    /// notifications.
    replay_epoch: Rc<Cell<u64>>,
    /// Self-dirty handle, held between [`RenderBox::attach`] and
    /// [`RenderBox::detach`] so the delegate's repaint `Listenable` can mark
    /// this node needing paint (ADR-0013). `None` while detached.
    render_invalidation_handle: Option<LocalRenderInvalidationHandle>,
    /// Active `add_listener` id on the delegate's repaint listenable, torn
    /// down in `detach` and migrated on a delegate swap.
    delegate_listener: Option<RenderSubscription>,
}

impl RenderFlow {
    /// Creates a flow render object with `clip_behavior = Clip::HardEdge`.
    pub fn new(delegate: Rc<dyn FlowDelegate>) -> Self {
        Self {
            delegate,
            clip_behavior: Clip::HardEdge,
            child_sizes: Vec::new(),
            painted: RefCell::new(Rc::new(FlowPresentation::default())),
            spare: RefCell::new(Rc::new(FlowPresentation::default())),
            replayed: RefCell::new(Rc::new(FlowPresentation::default())),
            replayed_at: Cell::new(None),
            replay_epoch: Rc::new(Cell::new(1)),
            render_invalidation_handle: None,
            delegate_listener: None,
        }
    }

    fn bump_replay_epoch(&self) {
        self.replayed_at.set(None);
        self.replay_epoch
            .set(self.replay_epoch.get().wrapping_add(1));
    }

    /// Subscribes the delegate's repaint [`Listenable`](flui_foundation::Listenable)
    /// (if any) to this node's self-dirty handle, so a notify marks the node
    /// needing paint. Returns the subscription id, or `None` when detached or
    /// the delegate has no repaint listenable.
    fn subscribe(&self, failure: &mut FirstPanic) -> Option<RenderSubscription> {
        let mark = self.render_invalidation_handle.as_ref()?.clone();
        let epoch = Rc::clone(&self.replay_epoch);
        let impact = flui_rendering::RenderUpdateImpact::PAINT
            | flui_rendering::RenderUpdateImpact::SEMANTICS;
        RenderSubscription::subscribe_callback(
            || self.delegate.repaint(),
            move || {
                epoch.set(epoch.get().wrapping_add(1));
                let _ = mark.request_update(impact);
            },
            failure,
        )
    }

    /// Tears down a subscription created by [`Self::subscribe`], removing it
    /// from the *same* delegate's repaint listenable it was added to.
    fn unsubscribe(subscription: Option<RenderSubscription>, failure: &mut FirstPanic) {
        if let Some(subscription) = subscription {
            subscription.close(failure);
        }
    }

    /// Builder: overrides the default clip behavior.
    #[must_use]
    pub fn with_clip_behavior(mut self, clip_behavior: Clip) -> Self {
        self.clip_behavior = clip_behavior;
        self
    }

    /// Returns the current clip behavior.
    #[inline]
    pub fn clip_behavior(&self) -> Clip {
        self.clip_behavior
    }

    /// The single sizing formula reused by layout, dry layout, and all four
    /// intrinsics.
    fn size(&self, constraints: BoxConstraints) -> Size {
        constraints.constrain(self.delegate.size(constraints))
    }

    /// Shared by both width intrinsics: min and max use the identical
    /// formula, and intrinsics never touch children.
    fn intrinsic_width(&self, height: f64) -> f64 {
        let width = self
            .size(BoxConstraints::tight_for_finite(f64::INFINITY, height))
            .width;
        if width.is_finite() { width } else { 0.0 }
    }

    /// Shared by both height intrinsics — see [`Self::intrinsic_width`].
    fn intrinsic_height(&self, width: f64) -> f64 {
        let height = self
            .size(BoxConstraints::tight_for_finite(width, f64::INFINITY))
            .height;
        if height.is_finite() { height } else { 0.0 }
    }

    fn with_replayed_presentation<R>(
        &self,
        size: Size,
        f: impl FnOnce(&FlowPresentation) -> R,
    ) -> R {
        let attached = self.render_invalidation_handle.is_some();
        let epoch = self.replay_epoch.get();
        if attached && self.replayed_at.get() == Some((epoch, size)) {
            let cached = Rc::clone(&self.replayed.borrow());
            return f(&cached);
        }
        self.replayed_at.set(None);
        let mut record_rc = std::mem::take(&mut *self.replayed.borrow_mut());
        {
            let record = if Rc::strong_count(&record_rc) == 1 {
                Rc::get_mut(&mut record_rc).expect("BUG: strong_count == 1 implies unique Rc")
            } else {
                record_rc = Rc::new(FlowPresentation::default());
                Rc::get_mut(&mut record_rc).expect("BUG: newly allocated Rc is unique")
            };
            record.reset(self.child_sizes.len());
            let FlowPresentation {
                order,
                transforms,
                painted,
            } = record;
            let mut context = FlowPaintingContext::for_replay(
                size,
                &self.child_sizes,
                order,
                transforms,
                painted,
            );
            self.delegate.paint_children(&mut context);
        }
        let result = f(&record_rc);
        *self.replayed.borrow_mut() = record_rc;
        if attached && self.replay_epoch.get() == epoch {
            self.replayed_at.set(Some((epoch, size)));
        }
        result
    }

    /// Replaces the delegate, reporting relayout, paint plus semantics, or neither.
    ///
    /// A delegate *type* change always relayouts; otherwise `should_relayout` on the
    /// new delegate (compared against the old one) wins, falling back to
    /// `should_repaint`. The caller is responsible for actually marking
    /// the render object dirty — this is paint/layout-affecting state,
    /// not a side-effecting setter.
    pub fn set_delegate(
        &mut self,
        delegate: Rc<dyn FlowDelegate>,
    ) -> flui_rendering::RenderUpdateImpact {
        let mut failure = FirstPanic::new();
        let impact = failure.contain(|| {
            let type_changed =
                !crate::dynamic_type::same_concrete_type(&*self.delegate, &*delegate);
            if type_changed || delegate.should_relayout(&*self.delegate) {
                flui_rendering::RenderUpdateImpact::LAYOUT
            } else if delegate.should_repaint(&*self.delegate) {
                flui_rendering::RenderUpdateImpact::PAINT
                    | flui_rendering::RenderUpdateImpact::SEMANTICS
            } else {
                flui_rendering::RenderUpdateImpact::NONE
            }
        });
        let Some(impact) = impact else {
            failure.retire(delegate);
            failure.resume();
            return flui_rendering::RenderUpdateImpact::NONE;
        };
        let outgoing = std::mem::replace(&mut self.delegate, delegate);
        self.bump_replay_epoch();
        let subscription = self.delegate_listener.take();
        Self::unsubscribe(subscription, &mut failure);
        self.delegate_listener = self.subscribe(&mut failure);
        failure.retire(outgoing);
        if failure.is_held()
            && let Some(handle) = self.render_invalidation_handle.as_ref()
        {
            failure.contain(|| {
                let _ = handle.request_update(impact);
            });
        }
        failure.resume();
        impact
    }

    /// Updates the clip behavior, affecting paint and the semantics clip.
    ///
    /// Reports `PAINT`, not a composited-layer update: the flow's clip is
    /// gated on `Clip::None` (see `paint_effects`), so a change can add or
    /// remove the clip layer — a structural change a layer patch cannot
    /// express. A non-`None` → non-`None` change would be patchable, but one
    /// impact per setter keeps the contract simple and the case is rare.
    pub fn set_clip_behavior(&mut self, clip_behavior: Clip) -> flui_rendering::RenderUpdateImpact {
        if self.clip_behavior == clip_behavior {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.clip_behavior = clip_behavior;
        flui_rendering::RenderUpdateImpact::PAINT | flui_rendering::RenderUpdateImpact::SEMANTICS
    }
}

impl flui_foundation::inspect::Inspect for RenderFlow {
    fn kind(&self) -> &'static str {
        "RenderFlow"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        // No delegate info is surfaced, so clip_behavior is the only field
        // worth reporting.
        out.field("clip_behavior", &self.clip_behavior);
    }
}

impl RenderBox for RenderFlow {
    type Arity = Variable;
    type ParentData = BoxParentData;

    /// `hit_test` misses outside the size before anything else, and the type
    /// has no hit-test transform or expanded hit area (ADR-0440).
    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let constraints = *ctx.constraints();
        let size = self.size(constraints);
        let n = ctx.child_count();
        self.bump_replay_epoch();
        self.child_sizes.clear();
        self.child_sizes.reserve(n);
        for i in 0..n {
            let inner = self.delegate.constraints_for_child(i, constraints);
            let child_size = ctx.layout_child(i, inner)?;
            // Children are NEVER positioned by layout, only by the
            // paint-time transform `FlowDelegate::paint_children` chooses.
            ctx.position_child(i, Offset::ZERO);
            self.child_sizes.push(child_size);
        }
        Ok(size)
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        _ctx: &mut BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        // Children are never touched for dry layout either.
        Ok(self.size(constraints))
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

    fn is_repaint_boundary(&self) -> bool {
        // Unconditional, as with `RenderRepaintBoundary`.
        true
    }

    /// The flow's own clip, reported as a paint effect so the pipeline opens
    /// it around the whole fragment `paint` records — outside every per-child
    /// transform scope the delegate pushes.
    ///
    /// Gated on `!= Clip::None` rather than reported unconditionally, as
    /// `RenderStack` does (no layer at all when clipping is off), so
    /// `set_clip_behavior` across `Clip::None` is a layer-COUNT change and
    /// stays a structural `PAINT` — the one clip producer whose clip can
    /// appear and disappear.
    fn paint_effects(&self, size: Size) -> PaintEffects {
        if self.clip_behavior == Clip::None {
            return PaintEffects::NONE;
        }
        PaintEffects::NONE.with_clip(PaintClip::Rect {
            rect: Rect::from_origin_size(Point::ZERO, size),
            behavior: self.clip_behavior,
        })
    }

    fn describe_approximate_paint_clip(&self, _child_slot: usize, size: Size) -> Option<Rect> {
        (self.clip_behavior != Clip::None).then(|| Rect::from_origin_size(Point::ZERO, size))
    }

    fn visits_child_for_semantics(&self, child_slot: usize, size: Size) -> bool {
        self.with_replayed_presentation(size, |record| {
            record
                .transforms
                .get(child_slot)
                .is_some_and(Option::is_some)
        })
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        // The clip (when any) is reported through `paint_effects` above and
        // opened by the pipeline around this whole fragment; only the
        // delegate's per-child transform scopes are recorded here.
        //
        // The new record is built in the spare buffer, so no borrow is held
        // while user code runs, and swapped in only once the delegate has
        // finished. A delegate that panics leaves the last record in place:
        // the pipeline fills the flow's box and leaves its children out of the
        // frame and the hit test (ADR-0478), and a pass that unwinds presents
        // nothing, so what the record describes is still the last frame's.
        self.bump_replay_epoch();
        let mut record_rc = std::mem::take(&mut *self.spare.borrow_mut());
        {
            let record = if Rc::strong_count(&record_rc) == 1 {
                Rc::get_mut(&mut record_rc).expect("BUG: strong_count == 1 implies unique Rc")
            } else {
                record_rc = Rc::new(FlowPresentation::default());
                Rc::get_mut(&mut record_rc).expect("BUG: newly allocated Rc is unique")
            };
            record.reset(self.child_sizes.len());
            let FlowPresentation {
                order,
                transforms,
                painted,
            } = record;
            let mut flow_ctx =
                FlowPaintingContext::for_paint(ctx, &self.child_sizes, order, transforms, painted);
            self.delegate.paint_children(&mut flow_ctx);
        }
        let outgoing = std::mem::replace(&mut *self.painted.borrow_mut(), record_rc);
        *self.spare.borrow_mut() = outgoing;
    }

    /// Multiplies in the transform the delegate painted the child under.
    ///
    /// **The default would be wrong here.** A flow paints each child under a
    /// per-child transform scope chosen by the delegate, not at its committed
    /// offset. A coordinate query must answer before the first paint too (see
    /// the module docs), so this replays `paint_children`.
    ///
    /// A child the delegate never painted contributes no transform and leaves
    /// the matrix alone.
    fn apply_paint_transform(
        &self,
        child: usize,
        _child_offset: Offset,
        size: Size,
        transform: &mut Matrix4,
    ) {
        let n = self.child_sizes.len();
        if child >= n {
            return;
        }
        let matrix = self.with_replayed_presentation(size, |record| {
            record.transforms.get(child).copied().flatten()
        });

        if let Some(matrix) = matrix {
            *transform *= matrix;
        }
    }

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Variable, BoxParentData>) -> bool {
        if !ctx.is_within_own_size() {
            return false;
        }

        // Clone the `Rc` handle and drop the `RefCell` borrow before invoking
        // descendant `hit_test` callbacks (ADR-0287). A re-entrant `hit_test`
        // still sees the live presentation, and a re-entrant `paint` allocates
        // a fresh buffer when `Rc::get_mut` sees an active reader without
        // `BorrowMutError`.
        let record = Rc::clone(&self.painted.borrow());
        let position = *ctx.position();
        // Reverse paint order = top-most-painted-first.
        for &index in record.order.iter().rev() {
            let Some(transform) = record.transforms.get(index).copied().flatten() else {
                continue;
            };
            // A transform whose map of the plane has no inverse means nothing of
            // the child is visible at any position — RenderTransform
            // parity, not a bug to propagate.
            let Some(inverse) = transform.flattened().try_inverse() else {
                continue;
            };
            let Some((local_x, local_y)) = inverse.unproject_to_plane(position.dx, position.dy)
            else {
                continue;
            };
            let child_hit = ctx.with_transform(transform, |ctx| {
                ctx.hit_test_child(index, Offset::new(local_x, local_y))
            });
            if child_hit {
                return true;
            }
        }
        false
    }

    /// Subscribes the delegate's repaint listenable (ADR-0013): a notify from
    /// the delegate's `repaint()` listenable now marks this node needing paint,
    /// so an animation-driven flow repaints without a widget rebuild.
    fn attach(&mut self, handle: LocalRenderInvalidationHandle) {
        self.bump_replay_epoch();
        self.render_invalidation_handle = Some(handle);
        let mut failure = FirstPanic::new();
        self.delegate_listener = self.subscribe(&mut failure);
        failure.resume();
    }

    /// Tears down the repaint subscription and drops the self-dirty handle.
    fn detach(&mut self) {
        self.bump_replay_epoch();
        self.render_invalidation_handle = None;
        let subscription = self.delegate_listener.take();
        let mut failure = FirstPanic::new();
        Self::unsubscribe(subscription, &mut failure);
        failure.resume();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flui_rendering::traits::RenderObject;

    #[derive(Debug)]
    struct TranslateDelegate(f64);

    impl FlowDelegate for TranslateDelegate {
        fn size(&self, constraints: BoxConstraints) -> Size {
            constraints.biggest()
        }

        fn constraints_for_child(
            &self,
            _index: usize,
            constraints: BoxConstraints,
        ) -> BoxConstraints {
            BoxConstraints::loose(constraints.biggest())
        }

        fn paint_children(&self, context: &mut FlowPaintingContext<'_, '_>) {
            for index in 0..context.child_count() {
                context.paint_child(index, Matrix4::translation(self.0, 0.0, 0.0));
            }
        }

        fn should_relayout(&self, _old_delegate: &dyn FlowDelegate) -> bool {
            false
        }

        fn should_repaint(&self, _old_delegate: &dyn FlowDelegate) -> bool {
            true
        }
    }

    #[test]
    fn hit_test_releases_painted_borrow_before_invoking_child_hit_test() {
        let mut flow = RenderFlow::new(Rc::new(TranslateDelegate(0.0)));
        flow.child_sizes.push(Size::new(20.0, 20.0));
        {
            let mut painted = flow.painted.borrow_mut();
            let record = Rc::get_mut(&mut *painted).expect("unique");
            record.reset(1);
            record.order.push(0);
            record.transforms[0] = Some(Matrix4::translation(10.0, 0.0, 0.0));
        }

        let size = Size::new(100.0, 100.0);
        let mut reentered = false;
        let outcome = RenderObject::hit_test_raw(
            &flow,
            Offset::new(15.0, 5.0),
            1,
            size,
            &mut |index, local_pos, _transform| {
                assert_eq!(index, 0);
                assert_eq!(local_pos, Some(Offset::new(5.0, 5.0)));
                reentered = true;

                // 1. Nested `hit_test_raw` must still see the active presentation.
                let mut nested_hit = false;
                let nested = RenderObject::hit_test_raw(
                    &flow,
                    Offset::new(15.0, 5.0),
                    1,
                    size,
                    &mut |_, _, _| {
                        nested_hit = true;
                        true
                    },
                );
                assert!(nested.add_self && nested_hit);

                // 2. Mutable access to `flow.painted` (as `RenderFlow::paint` takes) must not
                //    panic with `BorrowMutError`, and must preserve the newer record after outer
                //    `hit_test` returns.
                let mut updated = FlowPresentation::default();
                updated.reset(1);
                updated.order.push(0);
                updated.transforms[0] = Some(Matrix4::translation(40.0, 0.0, 0.0));
                *flow.painted.borrow_mut() = Rc::new(updated);
                true
            },
        );
        assert!(reentered);
        assert!(outcome.add_self);
        assert_eq!(
            flow.painted.borrow().transforms[0],
            Some(Matrix4::translation(40.0, 0.0, 0.0)),
            "outer hit_test completion must not overwrite a presentation replaced mid-call"
        );
    }

    #[test]
    fn replay_cache_clears_before_panicking_delegate_and_honors_mid_replay_invalidation() {
        #[derive(Debug)]
        struct FaultyReplayDelegate {
            panic_on_replay: Rc<Cell<bool>>,
            notify_mid_replay: Rc<Cell<bool>>,
            x: Rc<Cell<f64>>,
            notifier: Rc<flui_foundation::ChangeNotifier>,
        }

        impl FlowDelegate for FaultyReplayDelegate {
            fn size(&self, constraints: BoxConstraints) -> Size {
                constraints.biggest()
            }

            fn constraints_for_child(
                &self,
                _index: usize,
                constraints: BoxConstraints,
            ) -> BoxConstraints {
                BoxConstraints::loose(constraints.biggest())
            }

            fn paint_children(&self, context: &mut FlowPaintingContext<'_, '_>) {
                assert!(!self.panic_on_replay.get(), "replay boom");
                let tx = self.x.get();
                if self.notify_mid_replay.replace(false) {
                    self.x.set(tx + 50.0);
                    self.notifier.notify_listeners();
                }
                for index in 0..context.child_count() {
                    context.paint_child(index, Matrix4::translation(tx, 0.0, 0.0));
                }
            }

            fn should_relayout(&self, _old_delegate: &dyn FlowDelegate) -> bool {
                false
            }

            fn should_repaint(&self, _old_delegate: &dyn FlowDelegate) -> bool {
                true
            }

            fn repaint(&self) -> Option<Rc<dyn flui_foundation::Listenable>> {
                Some(self.notifier.clone())
            }
        }

        let mut owner =
            flui_rendering::PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let anchor = owner.insert(Box::new(crate::RenderColoredBox::red(10.0, 10.0))
            as Box<
                dyn flui_rendering::traits::RenderObject<flui_rendering::protocol::BoxProtocol>,
            >);
        let handle = owner
            .local_render_invalidation_handle(anchor)
            .expect("live anchor");

        let panic_on_replay = Rc::new(Cell::new(false));
        let notify_mid_replay = Rc::new(Cell::new(false));
        let x = Rc::new(Cell::new(12.0));
        let notifier = Rc::new(flui_foundation::ChangeNotifier::new());
        let mut flow = RenderFlow::new(Rc::new(FaultyReplayDelegate {
            panic_on_replay: Rc::clone(&panic_on_replay),
            notify_mid_replay: Rc::clone(&notify_mid_replay),
            x: Rc::clone(&x),
            notifier: Rc::clone(&notifier),
        }));
        flow.child_sizes.push(Size::new(20.0, 20.0));
        RenderBox::attach(&mut flow, handle);

        let size_a = Size::new(100.0, 100.0);
        let size_b = Size::new(120.0, 100.0);
        let mut m = Matrix4::IDENTITY;
        RenderBox::apply_paint_transform(&flow, 0, Offset::ZERO, size_a, &mut m);
        assert_eq!(m, Matrix4::translation(12.0, 0.0, 0.0));

        // 1. A replay at `size_b` that panics must not leave `size_a` marked valid over an emptied
        //    buffer.
        panic_on_replay.set(true);
        #[expect(
            clippy::disallowed_methods,
            reason = "unit test verifies unwind safety of RenderFlow::with_replayed_presentation"
        )]
        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut ignored = Matrix4::IDENTITY;
            RenderBox::apply_paint_transform(&flow, 0, Offset::ZERO, size_b, &mut ignored);
        }));
        assert!(unwound.is_err());
        panic_on_replay.set(false);
        x.set(24.0);
        let mut recovered = Matrix4::IDENTITY;
        RenderBox::apply_paint_transform(&flow, 0, Offset::ZERO, size_a, &mut recovered);
        assert_eq!(recovered, Matrix4::translation(24.0, 0.0, 0.0));

        // 2. A `repaint()` notification fired mid-replay bumps `replay_epoch`, so the stale replay
        //    is not cached as valid for subsequent queries.
        notifier.notify_listeners();
        notify_mid_replay.set(true);
        let mut during = Matrix4::IDENTITY;
        RenderBox::apply_paint_transform(&flow, 0, Offset::ZERO, size_a, &mut during);
        assert_eq!(during, Matrix4::translation(24.0, 0.0, 0.0));
        let mut after = Matrix4::IDENTITY;
        RenderBox::apply_paint_transform(&flow, 0, Offset::ZERO, size_a, &mut after);
        assert_eq!(after, Matrix4::translation(74.0, 0.0, 0.0));
    }
}
