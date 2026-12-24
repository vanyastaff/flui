//! Cross-protocol child layout — Box parent lays out a leaf Sliver child.
//!
//! Verifies that a Box parent can call
//! `ctx.layout_sliver_child(index, constraints)` to drive a Sliver child
//! through the `layout_sliver_subtree_borrowed` pipeline path, and that
//! calling that method when the indexed child is a Box-protocol node returns
//! `SliverGeometry::ZERO` and keeps the parent marked dirty.
//!
//! Tests:
//!   1. **Positive** — Box parent + leaf Sliver child → non-zero
//!      [`SliverGeometry`] produced, parent `needs_layout` cleared.
//!   2. **Negative** — Box parent calls `layout_sliver_child` on a Box child
//!      (protocol mismatch) → `SliverGeometry::ZERO`, parent stays dirty.
//!
//! Refs:
//!   * `crates/flui-rendering/src/pipeline/owner/subtree_arena.rs` `layout_sliver_subtree_borrowed`
//!   * `crates/flui-rendering/src/protocol/box_protocol.rs` `ErasedBoxLayoutContext::layout_sliver_child`

use parking_lot::Mutex;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::geometry::Size;
use flui_foundation::{Leaf, Variable};
use flui_objects::{RenderColoredBox, RenderSliverToBoxAdapter};
use flui_rendering::constraints::AxisDirection;
use flui_rendering::{
    constraints::{BoxConstraints, GrowthDirection, SliverConstraints, SliverGeometry},
    context::{BoxLayoutContext, SliverLayoutContext},
    error::RenderError,
    parent_data::{BoxParentData, SliverParentData},
    protocol::BoxProtocol,
    traits::{RenderBox, RenderObject, RenderSliver},
    view::ScrollDirection,
};

use crate::common::fresh_layout_pipeline;

// ============================================================================
// Shared fixtures
// ============================================================================

/// A sliver constraints value representing a 600×300 vertical viewport
/// at scroll offset 0 with 400 px of remaining paint extent.
fn make_sliver_constraints() -> SliverConstraints {
    SliverConstraints {
        axis_direction: AxisDirection::TopToBottom,
        cross_axis_direction: AxisDirection::LeftToRight,
        growth_direction: GrowthDirection::Forward,
        user_scroll_direction: ScrollDirection::Idle,
        scroll_offset: 0.0,
        preceding_scroll_extent: 0.0,
        overlap: 0.0,
        remaining_paint_extent: 400.0,
        cross_axis_extent: 300.0,
        viewport_main_axis_extent: 600.0,
        remaining_cache_extent: 450.0,
        cache_origin: 0.0,
    }
}

// ============================================================================
// StubLeafSliver — minimal leaf Sliver render object
// ============================================================================

// ============================================================================
// BoxWithSliverChild — Box parent that drives a sliver child
// ============================================================================

/// `Variable`-arity Box render object that, during layout, calls
/// `ctx.layout_sliver_child(0, sliver_constraints)` and records the
/// returned [`SliverGeometry`] in a shared sink.
///
/// Completes with the biggest size allowed by the parent constraints so the
/// pipeline succeeds and dirty-flag state is observable.
struct BoxWithSliverChild {
    sliver_constraints: SliverConstraints,
    /// Records the `SliverGeometry` received from `layout_sliver_child`.
    captured: Arc<Mutex<Option<SliverGeometry>>>,
}

impl std::fmt::Debug for BoxWithSliverChild {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BoxWithSliverChild").finish_non_exhaustive()
    }
}

impl flui_foundation::inspect::Inspect for BoxWithSliverChild {
    fn kind(&self) -> &'static str {
        "BoxWithSliverChild"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for BoxWithSliverChild {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok({
            let geom = ctx.layout_sliver_child(0, self.sliver_constraints)?;
            *self.captured.lock() = Some(geom);
            ctx.constraints().biggest()
        })
    }
}

// ============================================================================
// Test 1 — Positive: Box parent lays out a leaf Sliver child
// ============================================================================

// ============================================================================
// Test 1b — Positive: Box parent lays out a non-leaf Sliver child
// ============================================================================

// ============================================================================
// Test 2 — Negative: layout_sliver_child on a Box child returns ZERO + poisons
// ============================================================================

/// Calling `ctx.layout_sliver_child(0, ...)` when child 0 is a Box-protocol
/// node triggers a `ProtocolMismatch` error in `layout_sliver_subtree_borrowed_impl`
/// (`as_sliver_mut()` returns `None`).  The sliver callback collapses the
/// error and returns `SliverGeometry::ZERO` to the parent's
/// `perform_layout`.  A protocol mismatch is a structural failure, so the
/// layout poison engages on the first occurrence: the failed child (and
/// its direct layout parent) have `NEEDS_LAYOUT` cleared and the child is
/// skipped in later walks, instead of the parent staying dirty for an
/// unbounded next-frame retry.
///
/// Assertions:
/// - `layout_dirty_root` returns `Ok` (parent's own geometry is produced).
/// - The captured geometry equals `SliverGeometry::ZERO`.
/// - Parent's `NEEDS_LAYOUT` is cleared (poison engaged — bounded retry).
pub(crate) fn cross_protocol_layout_sliver_child_on_box_child_returns_zero_and_poisons() {
    let sc = make_sliver_constraints();
    let captured: Arc<Mutex<Option<SliverGeometry>>> = Arc::new(Mutex::new(None));

    let parent_obj: Box<dyn RenderObject<BoxProtocol>> = Box::new(BoxWithSliverChild {
        sliver_constraints: sc,
        captured: Arc::clone(&captured),
    });
    // Deliberately insert a Box child, not a Sliver child.
    let box_child: Box<dyn RenderObject<BoxProtocol>> = Box::new(RenderColoredBox::red(40.0, 40.0));

    let mut pipeline = fresh_layout_pipeline();
    let parent_id = flui_rendering::testing::raw_tree::insert_box(&mut pipeline, parent_obj);
    flui_rendering::testing::raw_tree::insert_box_child(&mut pipeline, parent_id, box_child)
        .expect("tree must accept a Box child");

    let box_constraints = BoxConstraints::new(0.0, 800.0, 0.0, 600.0);

    // The parent's perform_layout returns Ok, so layout_dirty_root itself
    // returns Ok.  Only the descendant-error flag prevents NEEDS_LAYOUT
    // from being cleared.
    let result = pipeline
        .layout_pass()
        .layout_dirty_root(parent_id, box_constraints);
    assert!(
        result.is_ok(),
        "layout_dirty_root must return Ok even when a descendant ProtocolMismatch occurs: {result:?}"
    );

    let geom = captured
        .lock()
        .expect("perform_layout must have called layout_sliver_child");
    assert_eq!(
        geom,
        SliverGeometry::ZERO,
        "layout_sliver_child on a Box-protocol child must return SliverGeometry::ZERO"
    );

    let parent_node = pipeline
        .render_tree()
        .get(parent_id)
        .expect("parent must remain in the tree after layout");
    assert!(
        !parent_node.needs_layout(),
        "a structural descendant failure (ProtocolMismatch) engages the layout \
         poison on the first occurrence: the failed child is skipped in later \
         walks and the parent's NEEDS_LAYOUT is cleared — its geometry with \
         the child's ZERO stand-in is the same value any retry would produce",
    );
}

/// What a sliver child answers of its last layout.
type Settled = Option<(SliverConstraints, SliverGeometry)>;

/// Asks for its sliver child's last layout before it lays the child out, which it does unless the
/// answer is for the constraints it offers, and records both answers of each pass.
#[derive(Debug)]
struct AsksBeforeLayout {
    answers: Rc<RefCell<Vec<[Settled; 2]>>>,
    offered: Rc<Cell<SliverConstraints>>,
}

impl flui_foundation::inspect::Inspect for AsksBeforeLayout {
    fn kind(&self) -> &'static str {
        "AsksBeforeLayout"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for AsksBeforeLayout {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let before = ctx.settled_sliver_child(0);
        let offered = self.offered.get();
        if before.is_none_or(|(constraints, _)| constraints != offered) {
            ctx.layout_sliver_child(0, offered)?;
        }
        let after = ctx.settled_sliver_child(0);
        self.answers.borrow_mut().push([before, after]);
        Ok(ctx.constraints().biggest())
    }
}

/// A sliver child answers with its last layout from the pass that committed it on, and with
/// nothing while it owes a layout.
#[test]
fn a_sliver_child_answers_with_its_last_layout_until_it_owes_another() {
    let answers = Rc::default();
    let offered = Rc::new(Cell::new(make_sliver_constraints()));
    let mut owner = fresh_layout_pipeline();
    let root = owner.set_root_render_object(Box::new(AsksBeforeLayout {
        answers: Rc::clone(&answers),
        offered: Rc::clone(&offered),
    }));
    let sliver = owner
        .insert_child_render_object(root, Box::new(RenderSliverToBoxAdapter::new()))
        .expect("the sliver attaches");
    owner
        .insert_child_render_object(sliver, Box::new(RenderColoredBox::red(300.0, 50.0)))
        .expect("the box attaches");
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(300.0, 600.0))));

    let mut pass = |marked: &[flui_foundation::RenderId]| {
        for &id in marked {
            owner.mark_needs_layout(id);
        }
        owner.layout_pass().run_layout().expect("the tree lays out");
        answers.borrow_mut().pop().expect("the root laid out")
    };
    let [before, after] = pass(&[]);
    assert_eq!(before, None, "the child has no layout yet");
    let (constraints, geometry) = after.expect("the child has just laid out");
    assert_eq!(constraints, make_sliver_constraints());
    assert_eq!(geometry.scroll_extent, 50.0);

    assert_eq!(pass(&[root]), [after, after], "nothing changed below");
    assert_eq!(pass(&[root, sliver]), [None, after], "the child owed one");
}

/// A sliver 50 pixels long whose layout fails while `broken` says so.
#[derive(Debug)]
struct Breaks {
    broken: Rc<Cell<bool>>,
}

impl flui_foundation::inspect::Inspect for Breaks {
    fn kind(&self) -> &'static str {
        "Breaks"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderSliver for Breaks {
    type Arity = Leaf;
    type ParentData = SliverParentData;

    fn perform_layout(
        &mut self,
        _: &mut SliverLayoutContext<'_, Leaf, SliverParentData>,
    ) -> flui_rendering::RenderResult<SliverGeometry> {
        if self.broken.get() {
            return Err(RenderError::contract_violation("Breaks", "is broken"));
        }
        Ok(SliverGeometry::new(50.0, 50.0, 0.0))
    }
}

/// A clean child that fails under new constraints still holds its older layout, but does not answer
/// with it, not under the former constraints either: what is below it may have followed the failed
/// layout.
#[test]
fn a_sliver_child_whose_layout_failed_does_not_answer_with_an_older_one() {
    let answers = Rc::default();
    let offered = Rc::new(Cell::new(make_sliver_constraints()));
    let broken = Rc::new(Cell::new(false));
    let mut owner = fresh_layout_pipeline();
    let root = owner.set_root_render_object(Box::new(AsksBeforeLayout {
        answers: Rc::clone(&answers),
        offered: Rc::clone(&offered),
    }));
    owner
        .insert_child_render_object(
            root,
            Box::new(Breaks {
                broken: Rc::clone(&broken),
            }),
        )
        .expect("the sliver attaches");
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(300.0, 600.0))));

    let mut pass = |marked: &[flui_foundation::RenderId]| {
        for &id in marked {
            owner.mark_needs_layout(id);
        }
        owner.layout_pass().run_layout().expect("the root lays out");
        answers.borrow_mut().pop().expect("the root laid out")
    };
    let [_, healthy] = pass(&[]);
    assert!(healthy.is_some());

    broken.set(true);
    offered.set(SliverConstraints {
        cross_axis_extent: 200.0,
        ..make_sliver_constraints()
    });
    assert_eq!(pass(&[root]), [healthy, None], "the new layout failed");

    broken.set(false);
    offered.set(make_sliver_constraints());
    assert_eq!(pass(&[root]), [None, healthy], "the child lays out again");
}
