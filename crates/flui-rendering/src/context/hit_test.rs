//! [`HitTestContext`]: what a render object tests a position through.
//!
//! # Example
//!
//! ```
//! # use flui_foundation::Variable;
//! # use flui_foundation::geometry::{Offset, Size};
//! # use flui_rendering::context::{BoxHitTestContext, BoxLayoutContext};
//! # use flui_rendering::parent_data::BoxParentData;
//! # use flui_rendering::traits::RenderBox;
//! # use flui_rendering::{PaintContext, RenderResult};
//! # #[derive(Debug, Default)]
//! # struct Column;
//! # impl flui_foundation::inspect::Inspect for Column {
//! #     fn kind(&self) -> &'static str { "Column" }
//! #     fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
//! # }
//! # impl RenderBox for Column {
//! #     type Arity = Variable;
//! #     type ParentData = BoxParentData;
//! #     fn perform_layout(&mut self, ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>) -> RenderResult<Size> {
//! #         Ok(ctx.constraints().biggest())
//! #     }
//! #     fn paint(&self, _ctx: &mut PaintContext<'_, Variable>) {}
//! fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Variable, BoxParentData>) -> bool {
//!     // Quick bounds check against the size committed by layout.
//!     if !ctx.is_within_own_size() {
//!         return false;
//!     }
//!
//!     // Test children first (reverse paint order), each at its laid-out offset.
//!     for i in (0..ctx.child_count()).rev() {
//!         if ctx.hit_test_child_at_layout_offset(i) {
//!             return true;
//!         }
//!     }
//!
//!     // Add ourselves as a hit target.
//!     ctx.register_self_hit_entry();
//!     true
//! }
//! # }
//! ```

use std::marker::PhantomData;

use flui_foundation::Arity;
use flui_foundation::geometry::{Axis, Matrix4, Offset, Point, Rect, Size};
use flui_interaction::pointer::{CursorRequest, PointerTarget};

use crate::layout::Runs;
use crate::{
    parent_data::ParentData,
    protocol::{BoxProtocol, ChildRects, MainAxisPosition, Protocol, SliverProtocol},
};

// ============================================================================
// HIT TEST CONTEXT
// ============================================================================

/// The walk's route to a child of the node under test: `(index, position, transform)`.
///
/// - `position`: `Some` when the parent has already moved the position into the child's frame,
///   `None` when the child is tested at its laid-out offset, which the walk subtracts.
/// - `transform`: the forward (paint-direction) transform of the scopes open around the call,
///   `None` outside of any. The walk pushes its inverse for the duration of the child's test, so
///   it reaches `HitTestEntry.transform`. A sliver opens no scope: the transform its layout placed
///   a child under is committed with the child's offset, and the walk reads it there.
///
/// Answers whether the child's subtree was hit.
pub(crate) type HitTestChildCallback<'a, P> =
    &'a mut dyn FnMut(usize, Option<<P as Protocol>::Position>, Option<Matrix4>) -> bool;

/// What a render object tests a position through: the position, its children, and the entry it
/// leaves on the hit path.
pub struct HitTestContext<'ctx, P: Protocol, A: Arity, PD: ParentData> {
    position: P::Position,
    hit_child: HitTestChildCallback<'ctx, P>,
    /// How many children the walk can visit for this node.
    child_count: usize,
    /// The laid-out rects of the children, when the walk lends them (ADR-0440).
    child_rects: ChildRects<'ctx>,
    /// The forward transform of the scopes open now, the outermost first.
    transform: Option<Matrix4>,
    /// The node's laid-out size in local pixels, from
    /// [`RenderState`](crate::storage::RenderState): the bounds of a box. A sliver's bounds are
    /// tested by the walk, before the sliver is entered.
    own_size: Size,
    /// Whether this render object should be appended to the global hit-test
    /// path even when its `hit_test` return value keeps sibling traversal open.
    self_hit_entry_registered: bool,
    /// The pointer target the part hit routes to, over the node-wide one.
    self_hit_pointer_target: Option<PointerTarget>,
    /// The cursor the part hit asks for, over the node-wide one.
    self_hit_cursor: Option<CursorRequest>,
    _node: PhantomData<(A, PD)>,
}

/// Gives the context its transform back when a scope ends, by a return or by a panic.
struct HitTestTransformGuard<'scope, 'ctx, P: Protocol, A: Arity, PD: ParentData> {
    context: &'scope mut HitTestContext<'ctx, P, A, PD>,
    outer: Option<Matrix4>,
}

impl<P: Protocol, A: Arity, PD: ParentData> Drop for HitTestTransformGuard<'_, '_, P, A, PD> {
    fn drop(&mut self) {
        self.context.transform = self.outer;
    }
}

impl<P: Protocol, A: Arity, PD: ParentData> std::fmt::Debug for HitTestContext<'_, P, A, PD> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // `hit_child` is the walk's live recursion.
        f.debug_struct("HitTestContext")
            .field("position", &self.position)
            .field("child_count", &self.child_count)
            .field("transform", &self.transform)
            .field("own_size", &self.own_size)
            .field("self_hit_entry_registered", &self.self_hit_entry_registered)
            .finish_non_exhaustive()
    }
}

impl<'ctx, P: Protocol, A: Arity, PD: ParentData> HitTestContext<'ctx, P, A, PD> {
    /// The context of a node of `own_size` under `position`, whose children `hit_child` tests.
    pub(crate) fn new(
        position: P::Position,
        own_size: Size,
        child_count: usize,
        child_rects: ChildRects<'ctx>,
        hit_child: HitTestChildCallback<'ctx, P>,
    ) -> Self {
        Self {
            position,
            hit_child,
            child_count,
            child_rects,
            transform: None,
            own_size,
            self_hit_entry_registered: false,
            self_hit_pointer_target: None,
            self_hit_cursor: None,
            _node: PhantomData,
        }
    }

    /// How many children the walk can visit for this node: the valid
    /// indices for [`Self::hit_test_child`] and
    /// [`Self::hit_test_child_at_layout_offset`].
    pub fn child_count(&self) -> usize {
        self.child_count
    }

    /// Gets the hit test position in local coordinates.
    pub fn position(&self) -> &P::Position {
        &self.position
    }

    /// Requests that the pipeline append this render object to the global
    /// hit-test path even if this object's `hit_test` returns `false`.
    ///
    /// This is the translucent hit-test side effect: receive the event, but
    /// keep testing siblings visually behind this node.
    pub fn register_self_hit_entry(&mut self) {
        self.self_hit_entry_registered = true;
    }

    pub(crate) fn self_hit_entry_registered(&self) -> bool {
        self.self_hit_entry_registered
    }

    pub(crate) fn self_hit_pointer_target(&self) -> Option<PointerTarget> {
        self.self_hit_pointer_target.clone()
    }

    pub(crate) fn take_self_hit_cursor(&mut self) -> Option<CursorRequest> {
        self.self_hit_cursor.take()
    }

    // ════════════════════════════════════════════════════════════════════════
    // CHILD TESTING
    // ════════════════════════════════════════════════════════════════════════

    /// Tests a child at a caller-supplied position.
    ///
    /// # Caller contract
    ///
    /// `position` must ALREADY be local to the child: this method hands it
    /// over verbatim, so any reframing the caller performed to compute it
    /// is invisible here — it does not, by itself, tell the driver to
    /// record anything on the `HitTestResult` transform stack. Whether the
    /// walk pushes something for THIS call depends on whether it is made
    /// inside an open transform scope (see below) and, absent
    /// that, on the parent/child pairing:
    ///
    /// - box parent → any child, and sliver parent → sliver child: outside
    ///   a scope, the driver pushes nothing on this path.
    ///   Sound only when the child is committed at `Offset::ZERO` (a
    ///   transparent passthrough that never repositions its child); a
    ///   nonzero offset here silently yields an un-localized position, and
    ///   the sliver walk carries a `debug_assert!` for exactly that.
    /// - sliver parent → box child: the driver DOES push the child's paint
    ///   offset, because crossing into a box frame always decomposes the
    ///   position into box-local coordinates.
    ///
    /// Prefer
    /// [`hit_test_child_at_layout_offset`](Self::hit_test_child_at_layout_offset)
    /// whenever the child has a real laid-out offset — it lets the driver
    /// resolve and push the offset uniformly and cannot silently deliver an
    /// un-localized position. Reach for
    /// `with_transform`/`with_offset` (below) plus this method only when the
    /// child's effective position was computed some OTHER way — e.g. a
    /// paint-time-only offset that never lands in `RenderState.offset`, or an
    /// inverted delegate-supplied matrix (`RenderFlow`).
    ///
    /// # Scopes reach the driver
    ///
    /// A child tested inside [`with_transform`](HitTestContext::with_transform) or
    /// [`with_offset`](HitTestContext::with_offset), which a box has, carries that transform on
    /// its `HitTestEntry`: the driver pushes the inverse for the duration of the child's test, as
    /// it does for `hit_test_transform`.
    pub fn hit_test_child(&mut self, index: usize, position: P::Position) -> bool {
        (self.hit_child)(index, Some(position), self.transform)
    }

    /// Tests a child at its laid-out position (`RenderState.offset`):
    /// the parent supplies no offset, the driver resolves it and pushes
    /// it onto the transform stack. THE safe way to hit-test children
    /// positioned during layout; parents no longer mirror offsets in their
    /// own fields, and unlike [`hit_test_child`](Self::hit_test_child) this
    /// cannot forget the push.
    pub fn hit_test_child_at_layout_offset(&mut self, index: usize) -> bool {
        (self.hit_child)(index, None, self.transform)
    }
}

// ============================================================================
// BOX-SPECIFIC EXTENSIONS
// ============================================================================

impl<'ctx, A: Arity, PD: ParentData> HitTestContext<'ctx, BoxProtocol, A, PD> {
    // ════════════════════════════════════════════════════════════════════════
    // TRANSFORM SCOPES
    // ════════════════════════════════════════════════════════════════════════
    //
    // Unlike the driver-level `HitTestResult::push_transform`/`push_offset`
    // (RAW primitives: the caller supplies the ALREADY-INVERTED,
    // global-to-local value; see `crates/flui-interaction/docs/HIT_TESTING.md`),
    // these take the FORWARD, paint-direction transform: the same value a
    // render object already computes to know where its child sits
    // (`RenderFlow`'s per-child delegate matrix).

    /// Runs `f` with a FORWARD (paint-direction) `transform` applied to the children it tests,
    /// inside the transform of the scopes around it, and gives the outer one back before
    /// returning or unwinding from a panic.
    ///
    /// The transform goes on the child's `HitTestEntry`; the position handed to
    /// [`hit_test_child`](Self::hit_test_child) is still the caller's to map.
    pub fn with_transform<R>(
        &mut self,
        transform: Matrix4,
        f: impl FnOnce(&mut HitTestContext<'ctx, BoxProtocol, A, PD>) -> R,
    ) -> R {
        // Each is drawn as a layer of its own, which keeps no depth for the next (ADR-0437).
        let transform = transform.flattened();
        let outer = self.transform;
        self.transform = Some(outer.map_or(transform, |outer| outer * transform));
        let guard = HitTestTransformGuard {
            context: self,
            outer,
        };
        f(&mut *guard.context)
    }

    /// Runs `f` inside a [`with_transform`](Self::with_transform) scope that moves by `offset`.
    pub fn with_offset<R>(
        &mut self,
        offset: Offset,
        f: impl FnOnce(&mut HitTestContext<'ctx, BoxProtocol, A, PD>) -> R,
    ) -> R {
        self.with_transform(Matrix4::translation(offset.dx, offset.dy, 0.0), f)
    }

    /// Whether the position lies inside `bounds`.
    #[must_use]
    pub fn is_within_bounds(&self, bounds: Rect) -> bool {
        bounds.contains(Point::new(self.position.dx, self.position.dy))
    }

    // ════════════════════════════════════════════════════════════════════════
    // BOX POSITION HELPERS
    // ════════════════════════════════════════════════════════════════════════

    /// Gets the X coordinate of the hit position.
    #[must_use]
    pub fn x(&self) -> f64 {
        self.position.dx
    }

    /// Gets the Y coordinate of the hit position.
    #[must_use]
    pub fn y(&self) -> f64 {
        self.position.dy
    }

    /// Gets the hit position as an Offset.
    #[must_use]
    pub fn offset(&self) -> Offset {
        self.position
    }

    /// Returns position translated by the given offset.
    #[must_use]
    pub fn position_minus(&self, offset: Offset) -> Offset {
        self.position - offset
    }

    // ════════════════════════════════════════════════════════════════════════
    // BOX HIT HELPERS
    // ════════════════════════════════════════════════════════════════════════

    /// Checks if position is within a rectangle at origin with given size.
    #[must_use]
    pub fn is_within_size(&self, width: f64, height: f64) -> bool {
        let pos = self.position;
        pos.dx >= 0.0 && pos.dx < width && pos.dy >= 0.0 && pos.dy < height
    }

    /// The node's laid-out size, resolved by the driver from
    /// `RenderState` (2B field dedup — objects no longer cache it).
    #[must_use]
    pub fn own_size(&self) -> Size {
        self.own_size
    }

    /// Checks if the hit position is within this node's own laid-out
    /// bounds — the default [`RenderBox::hit_test`](crate::traits::RenderBox::hit_test)
    /// gate. Equivalent to `is_within_size(own_size.width, own_size.height)`
    /// but reads the driver-supplied size instead of a per-object field.
    #[must_use]
    pub fn is_within_own_size(&self) -> bool {
        self.is_within_size(self.own_size.width, self.own_size.height)
    }

    /// Routes this hit's pointer events to `target`, in place of the
    /// node-wide [`RenderBox::targets`](crate::traits::RenderBox::targets).
    ///
    /// For a node whose parts answer a pointer differently: a paragraph
    /// routes a hit on a link to that link's target and a hit on plain text
    /// to none. It applies only when this node is hit — `hit_test` returns
    /// `true` or registers the node's entry.
    pub fn set_self_hit_pointer_target(&mut self, target: PointerTarget) {
        self.self_hit_pointer_target = Some(target);
    }

    /// Asks for `cursor` over this hit, in place of the node-wide
    /// [`RenderBox::targets`](crate::traits::RenderBox::targets),
    /// under the same condition as
    /// [`set_self_hit_pointer_target`](Self::set_self_hit_pointer_target).
    pub fn set_self_hit_cursor(&mut self, cursor: CursorRequest) {
        self.self_hit_cursor = Some(cursor);
    }

    /// Tests a child that stands at `offset`, for an offset the layout did not record.
    ///
    /// The position is moved into the child's frame and the offset goes on the child's
    /// `HitTestEntry`, as [`hit_test_child_at_layout_offset`](Self::hit_test_child_at_layout_offset)
    /// does for a laid-out one (see `crates/flui-interaction/docs/HIT_TESTING.md`).
    pub fn hit_test_child_at_offset(&mut self, index: usize, offset: Offset) -> bool {
        let local_position = self.position_minus(offset);
        // No offset is no frame change. Leaving the scope closed keeps the transform `None`,
        // which spares the driver an inverse of the identity at each level; most callers are
        // proxies on the pointer path that pass `Offset::ZERO`.
        if offset == Offset::ZERO {
            return self.hit_test_child(index, local_position);
        }
        self.with_offset(offset, |ctx| ctx.hit_test_child(index, local_position))
    }

    /// Tests the children at their laid-out offsets, topmost (highest index)
    /// first, for a parent whose last layout placed them one after another
    /// along `axis`, in index order or its reverse, none overlapping the next
    /// (a row or a column without negative spacing). Returns whether a child
    /// was hit, as testing each child from the last with
    /// [`hit_test_child_at_layout_offset`](Self::hit_test_child_at_layout_offset)
    /// does.
    ///
    /// When the walk lends the children's laid-out rects, because each child
    /// is hit only inside its own size (`RenderBox::HIT_TEST_STAYS_IN_SIZE`)
    /// and this node has not been marked for layout since it placed them, a
    /// binary search over the rects finds the child under the position, and
    /// only a child whose rect holds it is entered: O(log n) rect reads and
    /// O(1) children entered (ADR-0440). Otherwise, and when a child the search
    /// reads has no rect, every child is tested in turn. A parent that keeps the
    /// order gets the same hits either way; a debug build asserts the order of
    /// the children the search reads back. The search reads the direction
    /// from the first and last rects, so a reversed row or column passes
    /// nothing more.
    pub fn hit_test_children_in_sequence(&mut self, axis: Axis) -> bool {
        self.try_hit_test_children_in_sequence(0..self.child_count, axis)
            .unwrap_or_else(|| {
                (0..self.child_count)
                    .rev()
                    .any(|index| self.hit_test_child_at_layout_offset(index))
            })
    }

    /// Tests the children that the last layout placed in runs as `runs` says, the topmost first, as
    /// testing each from the last does. Where the walk lends their rects a search finds those under
    /// the position (ADR-0440).
    pub(crate) fn hit_test_children_in_runs(&mut self, runs: Runs) -> bool {
        if let Some(under) = self.child_rects.children_under_in_runs(runs, self.position) {
            return under
                .into_iter()
                .any(|index| self.hit_test_child_at_layout_offset(index));
        }
        (0..self.child_count)
            .rev()
            .any(|index| self.hit_test_child_at_layout_offset(index))
    }

    /// Searches a contiguous `range` of children placed in sequence along
    /// `axis`, highest index first, when the walk lent their laid-out rects
    /// (ADR-0440). Returns `Some(hit)` when the rects were lent and every
    /// probed child in `range` had one, or `None` when rects were not lent,
    /// `range` exceeds the child count, or a probed child had no rect so the
    /// caller can fall back to scanning.
    pub fn try_hit_test_children_in_sequence(
        &mut self,
        range: std::ops::Range<usize>,
        axis: Axis,
    ) -> Option<bool> {
        if range.end > self.child_count {
            return None;
        }
        let position = self.position;
        let under = self
            .child_rects
            .children_under_in_range(range, axis, position)?;
        Some(
            under
                .into_iter()
                .any(|index| self.hit_test_child_at_layout_offset(index)),
        )
    }
}

// ============================================================================
// SLIVER-SPECIFIC EXTENSIONS
// ============================================================================

impl<A: Arity, PD: ParentData> HitTestContext<'_, SliverProtocol, A, PD> {
    /// Whether the position lies inside `bounds`, read as cross-axis width by main-axis height
    /// from the sliver's own origin.
    #[must_use]
    pub fn is_within_bounds(&self, bounds: Rect) -> bool {
        self.position.main_axis >= 0.0
            && self.position.main_axis < bounds.height()
            && self.position.cross_axis >= 0.0
            && self.position.cross_axis < bounds.width()
    }

    /// Gets the main axis position.
    #[must_use]
    pub fn main_axis(&self) -> f64 {
        self.position.main_axis
    }

    /// Gets the cross axis position.
    #[must_use]
    pub fn cross_axis(&self) -> f64 {
        self.position.cross_axis
    }

    /// Gets the position as MainAxisPosition.
    #[must_use]
    pub fn main_axis_position(&self) -> MainAxisPosition {
        self.position
    }
}
