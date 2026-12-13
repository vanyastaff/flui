//! Rich HitTestContext with ergonomic API for hit testing operations.
//!
//! This module provides `HitTestContext`, a high-level wrapper around a protocol's
//! typed hit-test context that offers ergonomic APIs for common hit testing
//! patterns.
//!
//! # Features
//!
//! - **Position Access**: Easy access to hit position in local coordinates
//! - **Hit Detection**: Simplified bounds checking and hit detection
//! - **Child Testing**: Helper methods for testing children with transforms
//! - **Result Management**: Easy hit entry addition and result access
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

use flui_foundation::Arity;
use flui_foundation::geometry::{Axis, Matrix4, Offset, Rect, Size};

use crate::{
    parent_data::ParentData,
    protocol::{HitTestContextApi, MainAxisPosition, Protocol},
};
use flui_interaction::pointer::{CursorRequest, PointerTarget};

// ============================================================================
// HIT TEST CONTEXT
// ============================================================================

/// Rich hit test context with ergonomic API for common hit testing patterns.
///
/// This context wraps the protocol's typed hit-test context ([`Protocol::HitTestContext`]) and provides:
/// - Easy position access and bounds checking
/// - Child hit testing with automatic transforms
/// - Result management helpers
pub struct HitTestContext<'ctx, P: Protocol, A: Arity, PD: ParentData> {
    /// The protocol's typed hit-test context.
    inner: P::HitTestContext<'ctx, A, PD>,
    /// The node's laid-out size in local pixels, resolved by the driver
    /// from [`RenderState`](crate::storage::RenderState) (geometry's sole
    /// owner). The box protocol uses it for the default bounds gate
    /// (`is_within_own_size`); the sliver protocol leaves it `Size::ZERO`
    /// (its hit gate is driver-owned). 2B field dedup: render objects no
    /// longer cache their own size.
    own_size: Size,
    /// How many children the walk can visit for this node.
    child_count: usize,
    /// Whether this render object should be appended to the global hit-test
    /// path even when its `hit_test` return value keeps sibling traversal open.
    self_hit_entry_registered: bool,
    /// The pointer target the part hit routes to, over the node-wide one.
    self_hit_pointer_target: Option<PointerTarget>,
    /// The cursor the part hit asks for, over the node-wide one.
    self_hit_cursor: Option<CursorRequest>,
}

/// Owns the matching pop while lending the context to a scoped callback.
struct HitTestTransformGuard<'scope, 'ctx, P: Protocol, A: Arity, PD: ParentData> {
    context: &'scope mut HitTestContext<'ctx, P, A, PD>,
}

impl<P: Protocol, A: Arity, PD: ParentData> Drop for HitTestTransformGuard<'_, '_, P, A, PD> {
    fn drop(&mut self) {
        self.context.inner.pop_transform();
    }
}

impl<P: Protocol, A: Arity, PD: ParentData> std::fmt::Debug for HitTestContext<'_, P, A, PD> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // `inner` is the protocol's typed context (may hold live driver callbacks);
        // report only the driver-resolved scalars.
        f.debug_struct("HitTestContext")
            .field("own_size", &self.own_size)
            .field("self_hit_entry_registered", &self.self_hit_entry_registered)
            .finish_non_exhaustive()
    }
}

impl<'ctx, P: Protocol, A: Arity, PD: ParentData> HitTestContext<'ctx, P, A, PD> {
    /// Creates a new hit test context wrapping the protocol's typed context.
    ///
    /// `own_size` is the node's laid-out size from `RenderState`; the
    /// box bounds gate (`is_within_own_size`) reads it. Sliver callers
    /// pass `Size::ZERO` (unused — the driver owns the sliver gate).
    pub fn new(inner: P::HitTestContext<'ctx, A, PD>, own_size: Size) -> Self {
        Self {
            inner,
            own_size,
            child_count: 0,
            self_hit_entry_registered: false,
            self_hit_pointer_target: None,
            self_hit_cursor: None,
        }
    }

    /// Sets how many children the walk can visit for this node (zero unless
    /// set, as for a leaf).
    #[must_use]
    pub fn with_child_count(mut self, child_count: usize) -> Self {
        self.child_count = child_count;
        self
    }

    /// How many children the walk can visit for this node: the valid
    /// indices for [`Self::hit_test_child`] and
    /// [`Self::hit_test_child_at_layout_offset`].
    pub fn child_count(&self) -> usize {
        self.child_count
    }

    // ════════════════════════════════════════════════════════════════════════
    // POSITION ACCESS
    // ════════════════════════════════════════════════════════════════════════

    /// Gets the hit test position in local coordinates.
    pub fn position(&self) -> &P::Position {
        self.inner.position()
    }

    // ════════════════════════════════════════════════════════════════════════
    // HIT DETECTION
    // ════════════════════════════════════════════════════════════════════════

    /// Checks if position is within the given bounds.
    pub fn is_within_bounds(&self, bounds: Rect) -> bool {
        self.inner.is_hit(bounds)
    }

    /// Alias for is_within_bounds for semantic clarity.
    pub fn is_hit(&self, bounds: Rect) -> bool {
        self.inner.is_hit(bounds)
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
    /// walk pushes something for THIS call depends on whether a transform
    /// was pushed on this context before calling (see below) and, absent
    /// that, on the parent/child pairing:
    ///
    /// - box parent → any child, and sliver parent → sliver child: with no
    ///   ctx-level push in effect, the driver pushes nothing on this path.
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
    /// un-localized position. Reach for `push_offset`/`push_transform`/
    /// `with_transform`/`with_offset` (below) plus this method only when the
    /// child's effective position was computed some OTHER way — e.g. a
    /// paint-time-only offset that never lands in `RenderState.offset`
    /// (`RenderFractionalTranslation`), an inverted delegate-supplied matrix
    /// (`RenderFlow`), or an inverted scale/alignment matrix
    /// (`RenderFittedBox`).
    ///
    /// # Ctx-level pushes ARE forwarded to the driver
    ///
    /// A transform pushed on this context (`push_offset`, `push_transform`,
    /// or the `with_offset`/`with_transform` scope helpers) before calling
    /// this method is folded into the shared `HitTestResult` for the
    /// duration of the recursive call: the driver pushes its INVERSE
    /// (mirroring `hit_test_transform`'s own forward-then-invert handling),
    /// so `HitTestEntry.transform` composes correctly. Only the box
    /// protocol does this — `BoxHitTestContext`'s ctx-level stack reaches
    /// the driver; the sliver protocol's ctx-level stack stays a no-op
    /// (main-axis position covers its needs).
    pub fn hit_test_child(&mut self, index: usize, position: P::Position) -> bool {
        self.inner.hit_test_child(index, position)
    }

    /// Tests a child at its laid-out position (`RenderState.offset`)
    /// — the parent supplies no offset, the driver resolves it and pushes
    /// it onto the transform stack. THE safe way to hit-test children
    /// positioned during layout; parents no longer mirror offsets in their
    /// own fields, and unlike [`hit_test_child`](Self::hit_test_child) this
    /// cannot forget the push.
    pub fn hit_test_child_at_layout_offset(&mut self, index: usize) -> bool {
        self.inner.hit_test_child_at_layout_offset(index)
    }

    // ════════════════════════════════════════════════════════════════════════
    // TRANSFORM MANAGEMENT
    // ════════════════════════════════════════════════════════════════════════
    //
    // Unlike the driver-level `HitTestResult::push_transform`/`push_offset`
    // (RAW primitives — the caller supplies the ALREADY-INVERTED,
    // global-to-local value; see `crates/flui-interaction/docs/HIT_TESTING.md`),
    // these ctx-level methods take the FORWARD, paint-direction transform —
    // the same value a render object already computes to know where its
    // child sits (`RenderFractionalTranslation`'s pixel offset,
    // `RenderFlow`'s per-child delegate matrix). The bridge from this
    // context to the driver — `hit_test_child`/`hit_test_child_at_layout_offset`
    // above — inverts it for you when composing the real
    // `HitTestEntry.transform`, mirroring `HitTestResult::with_paint_transform`.
    // A push here only takes effect for hit-test calls made on THIS context
    // before the matching pop; it does not retroactively affect entries
    // already added.

    /// Pushes a FORWARD (paint-direction) transform, applied to the next
    /// `hit_test_child`/`hit_test_child_at_layout_offset` call on this
    /// context (see the section doc above). Must be paired with
    /// [`pop_transform`](Self::pop_transform) — prefer
    /// [`with_transform`](Self::with_transform), which pairs them for you.
    pub fn push_transform(&mut self, transform: Matrix4) {
        self.inner.push_transform(transform);
    }

    /// Removes the most recently pushed transform or offset.
    pub fn pop_transform(&mut self) {
        self.inner.pop_transform();
    }

    /// Pushes a FORWARD (paint-direction) offset — see
    /// [`push_transform`](Self::push_transform)'s doc; a pure translation
    /// convenience over the same mechanism.
    pub fn push_offset(&mut self, offset: Offset) {
        self.inner.push_offset(offset);
    }

    /// Runs `f` with `transform` pushed (see
    /// [`push_transform`](Self::push_transform)) and pops it before
    /// returning or unwinding from a panic. Raw pushes inside `f` must still
    /// be paired with their own pops.
    pub fn with_transform<F, R>(&mut self, transform: Matrix4, f: F) -> R
    where
        F: FnOnce(&mut Self) -> R,
    {
        self.inner.push_transform(transform);
        let guard = HitTestTransformGuard { context: self };
        f(&mut *guard.context)
    }

    /// Runs `f` with `offset` pushed (see
    /// [`push_offset`](Self::push_offset)) and pops it before returning or
    /// unwinding from a panic. Raw pushes inside `f` must still be paired
    /// with their own pops.
    pub fn with_offset<F, R>(&mut self, offset: Offset, f: F) -> R
    where
        F: FnOnce(&mut Self) -> R,
    {
        self.inner.push_offset(offset);
        let guard = HitTestTransformGuard { context: self };
        f(&mut *guard.context)
    }

    // ════════════════════════════════════════════════════════════════════════
    // INNER ACCESS
    // ════════════════════════════════════════════════════════════════════════

    /// Gets the underlying context for advanced operations.
    pub fn inner(&self) -> &P::HitTestContext<'ctx, A, PD> {
        &self.inner
    }

    /// Gets mutable access to the underlying context.
    pub fn inner_mut(&mut self) -> &mut P::HitTestContext<'ctx, A, PD> {
        &mut self.inner
    }
}

// ============================================================================
// BOX-SPECIFIC EXTENSIONS
// ============================================================================

use crate::protocol::BoxProtocol;

impl<A: Arity, PD: ParentData> HitTestContext<'_, BoxProtocol, A, PD> {
    // ════════════════════════════════════════════════════════════════════════
    // BOX POSITION HELPERS
    // ════════════════════════════════════════════════════════════════════════

    /// Gets the X coordinate of the hit position.
    #[must_use]
    pub fn x(&self) -> f64 {
        self.inner.position().dx
    }

    /// Gets the Y coordinate of the hit position.
    #[must_use]
    pub fn y(&self) -> f64 {
        self.inner.position().dy
    }

    /// Gets the hit position as an Offset.
    #[must_use]
    pub fn offset(&self) -> Offset {
        *self.inner.position()
    }

    /// Returns position translated by the given offset.
    #[must_use]
    pub fn position_minus(&self, offset: Offset) -> Offset {
        *self.inner.position() - offset
    }

    // ════════════════════════════════════════════════════════════════════════
    // BOX HIT HELPERS
    // ════════════════════════════════════════════════════════════════════════

    /// Checks if position is within a rectangle at origin with given size.
    #[must_use]
    pub fn is_within_size(&self, width: f64, height: f64) -> bool {
        let pos = self.inner.position();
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
    /// node-wide [`RenderBox::pointer_target`](crate::traits::RenderBox::pointer_target).
    ///
    /// For a node whose parts answer a pointer differently: a paragraph
    /// routes a hit on a link to that link's target and a hit on plain text
    /// to none. It applies only when this node is hit — `hit_test` returns
    /// `true` or registers the node's entry.
    pub fn set_self_hit_pointer_target(&mut self, target: PointerTarget) {
        self.self_hit_pointer_target = Some(target);
    }

    /// Asks for `cursor` over this hit, in place of the node-wide
    /// [`RenderBox::mouse_cursor`](crate::traits::RenderBox::mouse_cursor),
    /// under the same condition as
    /// [`set_self_hit_pointer_target`](Self::set_self_hit_pointer_target).
    pub fn set_self_hit_cursor(&mut self, cursor: CursorRequest) {
        self.self_hit_cursor = Some(cursor);
    }

    /// Tests a child at the given offset.
    ///
    /// Automatically transforms position by subtracting the offset — and,
    /// mirroring what [`hit_test_child_at_layout_offset`](Self::hit_test_child_at_layout_offset)
    /// does for a `RenderState`-owned offset, records that same offset on
    /// the ctx-level transform stack
    /// (see the "Ctx-level pushes ARE forwarded to the driver" section on
    /// [`hit_test_child`](Self::hit_test_child)) so it reaches
    /// `HitTestEntry.transform`. The push happens unconditionally — this
    /// method always moves `position` into the child's frame (even when
    /// `offset` is `Offset::ZERO`, a no-op translation), so per the rule
    /// this API follows throughout (push the child offset iff the position
    /// handed to the child was moved into the child's frame), it must
    /// always push. A previous version of this method moved the position
    /// but never pushed, which silently dropped it from the recorded
    /// `HitTestEntry.transform` — see
    /// `crates/flui-interaction/docs/HIT_TESTING.md`.
    pub fn hit_test_child_at_offset(&mut self, index: usize, offset: Offset) -> bool {
        let local_position = self.position_minus(offset);
        // A zero offset is no frame change, so there is nothing to record —
        // and skipping it keeps the stack EMPTY, which is what lets
        // `local_transform_for_driver` return `None` and the driver avoid a
        // `with_paint_transform(IDENTITY)` (a determinant plus a full 4x4
        // inverse) per level. Most callers pass `Offset::ZERO`: the proxy
        // render objects (opacity, repaint boundary, listener, mouse region,
        // absorb/ignore pointer, ...) sit on the pointer hot path and stack
        // several deep in an ordinary tree.
        if offset == Offset::ZERO {
            return self.inner.hit_test_child(index, local_position);
        }
        self.with_offset(offset, |ctx| {
            ctx.inner.hit_test_child(index, local_position)
        })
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
        let position = *self.inner.position();
        let under = self
            .inner
            .child_rects()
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

use crate::protocol::SliverProtocol;

impl<A: Arity, PD: ParentData> HitTestContext<'_, SliverProtocol, A, PD> {
    // ════════════════════════════════════════════════════════════════════════
    // SLIVER POSITION HELPERS
    // ════════════════════════════════════════════════════════════════════════

    /// Gets the main axis position.
    #[must_use]
    pub fn main_axis(&self) -> f64 {
        self.inner.position().main_axis
    }

    /// Gets the cross axis position.
    #[must_use]
    pub fn cross_axis(&self) -> f64 {
        self.inner.position().cross_axis
    }

    /// Gets the position as MainAxisPosition.
    #[must_use]
    pub fn main_axis_position(&self) -> MainAxisPosition {
        *self.inner.position()
    }

    // ════════════════════════════════════════════════════════════════════════
    // SLIVER HIT HELPERS
    // ════════════════════════════════════════════════════════════════════════

    /// Checks if main axis position is within range.
    #[must_use]
    pub fn is_within_main_axis_range(&self, start: f64, end: f64) -> bool {
        let pos = self.main_axis();
        pos >= start && pos < end
    }
}
