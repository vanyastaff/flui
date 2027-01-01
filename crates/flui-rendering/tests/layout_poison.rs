//! Layout-poison (bounded layout retry) integration tests.
//!
//! A render object whose `perform_layout` keeps failing must not be retried
//! forever: any per-frame invalidation source (an animation tick, a stream,
//! a timer) re-dirties its ancestors every frame, and without a retry bound
//! the failing node's `perform_layout` re-runs inside every ancestor walk —
//! perpetual full-frame layout+paint work with the error re-logged each
//! frame. These tests pin the bounded-retry contract:
//!
//! - structural failures poison immediately and the node is skipped inside
//!   later walks until freshly invalidated;
//! - retriable failures poison only after a budget of consecutive attempts;
//! - a fresh invalidation (`mark_needs_layout`) lifts the poison, a reassemble lifts every
//!   node's, and a success fully clears the failure record;
//! - a poisoned node's stand-in geometry is its LAST COMMITTED size when it
//!   once succeeded, and exactly `Size::ZERO` when it never did — never a
//!   value the node would produce if re-attempted right now. The retention
//!   half is pinned near the end of this file.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

use flui_foundation::geometry::{Matrix4, Offset, Size};
use flui_foundation::sync::CrossThreadMutex;
use flui_foundation::{Leaf, RenderId, Single, Variable};
use flui_objects::{
    RenderConstrainedBox, RenderFlex, RenderPadding, RenderStack, RenderViewport, StackFit,
};
use flui_rendering::layout::Mounted;
use flui_rendering::{
    RenderResult,
    constraints::{AxisDirection, BoxConstraints, SliverGeometry},
    context::{
        BoxDryBaselineContext, BoxDryLayoutContext, BoxIntrinsicsContext, BoxLayoutContext,
        SliverLayoutContext,
    },
    error::RenderError,
    parent_data::{BoxParentData, SliverPhysicalParentData},
    protocol::BoxProtocol,
    storage::RenderNode,
    testing::{BoxQueryRun, FrameRun, Probe, RenderTester, box_node, sliver_node},
    traits::{HitTestOutcome, RenderBox, RenderObject, RenderSliver, TextBaseline},
    view::ScrollPosition,
};

// ============================================================================
// FlakyLeaf — a leaf render object that fails layout on demand
// ============================================================================

/// Which error class [`FlakyLeaf`] produces while `fail` is set.
#[derive(Debug, Clone, Copy)]
enum FailMode {
    /// `ContractViolation` — permanent for the current tree state; poisons
    /// on the first failure.
    Structural,
    /// `InvalidConstraints` — could plausibly self-heal; retried up to the
    /// poison budget.
    Retriable,
}

/// A box-protocol leaf whose `perform_layout` either returns a fixed
/// 40×40 size or fails, counting every attempt so tests can assert how
/// many times the pipeline actually ran layout for it.
#[derive(Debug)]
struct FlakyLeaf {
    attempts: Arc<AtomicUsize>,
    fail: bool,
    mode: FailMode,
    /// Whether the reload hook panics once it has replaced the failing code.
    reload_hook_panics: bool,
}

impl flui_foundation::inspect::Inspect for FlakyLeaf {
    fn kind(&self) -> &'static str {
        "FlakyLeaf"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderObject<BoxProtocol> for FlakyLeaf {
    fn perform_layout_raw(
        &mut self,
        _ctx: &mut <BoxProtocol as flui_rendering::protocol::Protocol>::ErasedLayoutContext<'_>,
    ) -> flui_rendering::error::RenderResult<Size> {
        self.attempts.fetch_add(1, Ordering::Relaxed);
        if self.fail {
            return Err(match self.mode {
                FailMode::Structural => {
                    RenderError::contract_violation("FlakyLeaf", "permanent structural failure")
                }
                FailMode::Retriable => {
                    RenderError::invalid_constraints("FlakyLeaf", "transient failure")
                }
            });
        }
        Ok(Size::new(40.0, 40.0))
    }

    fn paint_raw(
        &self,
        _recorder: &mut flui_rendering::context::FragmentRecorder,
        _text: flui_rendering::TextSource<'_>,
        _child_count: usize,
        _size: Size,
    ) {
    }

    fn hit_test_raw(
        &self,
        _position: Offset,
        _child_count: usize,
        _size: Size,
        _hit_child: &mut dyn FnMut(usize, Option<Offset>, Option<Matrix4>) -> bool,
    ) -> HitTestOutcome {
        HitTestOutcome::miss()
    }

    /// Stands for a reload that replaced the failing code: after it the leaf lays out.
    fn reassemble(&mut self) {
        self.fail = false;
        assert!(
            !self.reload_hook_panics,
            "FlakyLeaf: the reload hook failed"
        );
    }
}

/// Mounts `RenderPadding(5) → FlakyLeaf(fail = true)` and runs the first
/// frame, which attempts (and fails) the leaf's layout once.
///
/// Root constraints are LOOSE (0..200): the leaf's recovered 40×40 size
/// must be constraint-valid or its "recovery" layout would fail output
/// validation instead of committing.
fn mount_failing(mode: FailMode) -> (FrameRun, RenderId, RenderId, Arc<AtomicUsize>) {
    mount_failing_with(mode, false)
}

/// [`mount_failing`], with a leaf whose reload hook panics when `reload_hook_panics`.
fn mount_failing_with(
    mode: FailMode,
    reload_hook_panics: bool,
) -> (FrameRun, RenderId, RenderId, Arc<AtomicUsize>) {
    let attempts = Arc::new(AtomicUsize::new(0));
    let run = RenderTester::mount(
        box_node(Mounted::new(RenderPadding::all(5.0))).child(
            box_node(FlakyLeaf {
                attempts: Arc::clone(&attempts),
                fail: true,
                reload_hook_panics,
                mode,
            })
            .label("leaf"),
        ),
    )
    .with_constraints(flui_rendering::constraints::BoxConstraints::new(
        0.0, 200.0, 0.0, 200.0,
    ))
    .run_frame();
    let leaf = run.id("leaf");
    let root = run.root();
    (run, root, leaf, attempts)
}

// ============================================================================
// (a) Permanent structural failure poisons and bounds the retry
// ============================================================================

/// A permanently-failing structural error must be retried only a bounded
/// number of times: after the first failure the leaf is layout-poisoned
/// and skipped inside every later ancestor walk, even when a per-frame
/// invalidation source keeps re-dirtying its parent. Without the poison
/// mechanism the leaf is re-attempted on every re-marked frame — this
/// assertion fails without the fix.
#[test]
pub(crate) fn permanent_structural_failure_is_poisoned_after_bounded_retries() {
    let (mut run, root, _leaf, attempts) = mount_failing(FailMode::Structural);
    assert_eq!(
        attempts.load(Ordering::Relaxed),
        1,
        "frame 1 attempts the failing leaf exactly once",
    );

    // Simulate a per-frame invalidation source (animation tick, stream):
    // re-dirty the root every frame and pump. The failing leaf must NOT be
    // re-laid-out — it is poisoned and the walk skips it.
    for _ in 0..5 {
        run.owner_mut().mark_needs_layout(root);
        run.pump();
    }
    assert_eq!(
        attempts.load(Ordering::Relaxed),
        1,
        "a poisoned node must not be re-attempted inside ancestor walks; \
         without a retry bound this count grows by one per frame",
    );

    // After the storm the pipeline settles completely: no layout/paint
    // work remains on idle frames.
    run.pump_idle_frames(2);
}

// ============================================================================
// (b) Fresh invalidation lifts the poison; a fixed node recovers
// ============================================================================

/// The poison must not make a legitimately-fixed tree stuck forever:
/// re-invalidating the failing node itself (a real property change, via
/// the harness `update` → `mark_needs_layout` flow) lifts the poison, and
/// the next layout succeeds and clears the failure record.
#[test]
pub(crate) fn fresh_invalidation_lifts_poison_and_layout_recovers() {
    let (mut run, root, leaf, attempts) = mount_failing(FailMode::Structural);
    assert_eq!(attempts.load(Ordering::Relaxed), 1);
    for id in [leaf, root] {
        assert!(run.owner().layout_failed_within(id), "{id:?}");
    }
    let another = RenderId::fixture(99, flui_foundation::generation::Count::FIRST);
    assert!(!run.owner().layout_failed_within(another));

    // Prove the node is poisoned: re-dirtying the parent does not
    // re-attempt it.
    run.owner_mut().mark_needs_layout(root);
    run.pump();
    assert_eq!(
        attempts.load(Ordering::Relaxed),
        1,
        "poisoned leaf must be skipped while its own inputs are unchanged",
    );

    // Fix the error condition AND re-invalidate the node itself.
    run.update::<FlakyLeaf>(leaf, |leaf| leaf.fail = false);
    run.pump();
    assert_eq!(
        attempts.load(Ordering::Relaxed),
        2,
        "a fresh invalidation of the node lifts the poison and retries layout",
    );
    assert_eq!(
        run.box_geometry(leaf),
        Size::new(40.0, 40.0),
        "the recovered leaf lays out at its real size",
    );
    assert_eq!(
        run.box_geometry(root),
        Size::new(50.0, 50.0),
        "the parent reflows around the recovered child (40 + 2×5 padding)",
    );

    // The failure record was cleared by the success: normal operation.
    assert!(!run.owner().layout_failed_within(root));
    run.pump_idle_frames(2);
}

// ============================================================================
// A reassemble lifts the poison; the reloaded code is tried
// ============================================================================

/// A hot reload is the usual cure for a layout that fails, and its reassemble sets the layout
/// flag of every node past the invalidation walk that lifts poison. It lifts the poison itself:
/// a node left poisoned would be skipped by the pass the reassemble asks for and keep its
/// stand-in under the code that now lays out.
#[test]
pub(crate) fn a_reassemble_lifts_poison_and_layout_recovers() {
    let (mut run, root, leaf, attempts) = mount_failing(FailMode::Structural);
    assert_eq!(attempts.load(Ordering::Relaxed), 1);

    run.owner_mut().mark_needs_layout(root);
    run.pump();
    assert_eq!(
        attempts.load(Ordering::Relaxed),
        1,
        "precondition: the leaf is poisoned, a relayout of its parent does not try it",
    );

    // `FlakyLeaf::reassemble` is the reload: the leaf's layout no longer fails.
    run.owner_mut().reassemble();
    run.pump();
    assert_eq!(
        attempts.load(Ordering::Relaxed),
        2,
        "the reassemble lifted the poison and the pass it asked for tried the leaf",
    );
    assert_eq!(run.box_geometry(leaf), Size::new(40.0, 40.0));
    assert_eq!(
        run.box_geometry(root),
        Size::new(50.0, 50.0),
        "the parent is laid out around the recovered child (40 + 2×5 padding)",
    );

    run.pump_idle_frames(2);
}

/// A child that enters under a poisoned node changes what that node lays out, so the insertion
/// lifts the poison and the next frame tries the node again.
#[test]
pub(crate) fn a_child_inserted_under_a_poisoned_node_lifts_its_poison() {
    let (mut run, root, leaf, attempts) = mount_failing(FailMode::Structural);
    run.owner_mut().mark_needs_layout(root);
    run.pump();
    assert_eq!(
        attempts.load(Ordering::Relaxed),
        1,
        "precondition: the node is poisoned, a relayout of its parent does not try it",
    );

    let child = run.owner_mut().insert_child_render_object::<BoxProtocol>(
        leaf,
        Box::new(Mounted::new(RenderPadding::all(1.0))),
    );
    assert!(child.is_some(), "the poisoned node is live");
    run.pump();
    assert_eq!(
        attempts.load(Ordering::Relaxed),
        2,
        "the insertion lifted the poison, so the frame tried the node",
    );
}

/// What a reassemble runs that the owner does not own is contained, so the reload reaches every
/// node whichever of it panics: the host's wake, which the first mark of the root delivers
/// before the leaf is reached, or the leaf's own hook. The poisoned leaf is tried by the next
/// frame in both cases, and the panic is the one the reassemble raises.
#[test]
pub(crate) fn a_reassemble_reaches_every_node_when_a_wake_or_a_hook_panics() {
    for (case, wake_panics, hook_panics, raised) in [
        ("wake", true, false, "the host's wake failed"),
        ("hook", false, true, "FlakyLeaf: the reload hook failed"),
        ("wake and hook", true, true, "the host's wake failed"),
    ] {
        let (mut run, root, leaf, attempts) = mount_failing_with(FailMode::Structural, hook_panics);
        run.owner_mut().mark_needs_layout(root);
        run.pump();
        assert_eq!(
            attempts.load(Ordering::Relaxed),
            1,
            "{case}: precondition, the leaf is poisoned",
        );

        if wake_panics {
            run.owner_mut()
                .set_on_need_visual_update(|| panic!("the host's wake failed"));
        }
        let payload = flui_foundation::panic::catch(|| {
            run.owner_mut().reassemble();
        })
        .expect_err("the first panic is raised once everything has run");
        assert_eq!(
            payload.text(),
            Some(raised),
            "{case}: the first of the panics is the one raised",
        );
        run.owner_mut().set_on_need_visual_update(|| {});

        run.pump();
        assert_eq!(
            attempts.load(Ordering::Relaxed),
            2,
            "{case}: the leaf was marked and its poison lifted, so the frame tried it",
        );
        assert_eq!(run.box_geometry(leaf), Size::new(40.0, 40.0), "{case}");
        assert_eq!(run.box_geometry(root), Size::new(50.0, 50.0), "{case}");
        run.pump_idle_frames(2);
    }
}

// ============================================================================
// (c) A single transient failure does NOT poison
// ============================================================================

/// A retriable-class error that fails once and then succeeds must never
/// engage the poison: the node is retried on the next invalidation and
/// recovers. (Guard test — passes with and without the fix.)
#[test]
pub(crate) fn single_transient_failure_does_not_poison() {
    let (mut run, root, leaf, attempts) = mount_failing(FailMode::Retriable);
    assert_eq!(attempts.load(Ordering::Relaxed), 1);

    // Re-dirty the parent WITHOUT fixing: the leaf is attempted again,
    // proving the first transient failure did not poison it.
    run.owner_mut().mark_needs_layout(root);
    run.pump();
    assert_eq!(
        attempts.load(Ordering::Relaxed),
        2,
        "a single transient failure must not poison the node",
    );

    // Now fix the condition; normal operation resumes.
    run.update::<FlakyLeaf>(leaf, |leaf| leaf.fail = false);
    run.pump();
    assert_eq!(attempts.load(Ordering::Relaxed), 3);
    assert_eq!(run.box_geometry(leaf), Size::new(40.0, 40.0));
    run.pump_idle_frames(2);
}

// ============================================================================
// Retriable failures poison only at the budget
// ============================================================================

// ============================================================================
// Failure at the dirty root itself
// ============================================================================

/// A dirty root that fails layout ends its pass, and the relayout roots queued
/// after it in the same batch stay queued: the failed frame's retry lays them
/// out. A structural failure poisons the root at once, so the retry skips it;
/// a retriable one is attempted again on each retry until the budget (three
/// consecutive failures) poisons it, and the healthy root is laid out on the
/// frame after that.
///
/// Fails without the fix: the pass dropped the rest of its batch with the
/// error, so the healthy root kept `NEEDS_LAYOUT` with nothing queued, no retry
/// laid it out, and a retriable root was never attempted again either.
#[test]
pub(crate) fn a_failed_dirty_root_keeps_the_rest_of_its_batch() {
    for (mode, failed_frames) in [(FailMode::Structural, 1), (FailMode::Retriable, 3)] {
        let bad_attempts = Arc::new(AtomicUsize::new(0));
        let good_attempts = Arc::new(AtomicUsize::new(0));
        let leaf = |attempts: &Arc<AtomicUsize>| FlakyLeaf {
            attempts: Arc::clone(attempts),
            fail: false,
            reload_hook_panics: false,
            mode,
        };
        // Each leaf sits under a tight 40×40 box, so each is its own relayout
        // root; the healthy one is one level deeper, so the batch, sorted
        // shallow-first, reaches the failing root first.
        let tight = || {
            Mounted::new(RenderConstrainedBox::new(BoxConstraints::tight(Size::new(
                40.0, 40.0,
            ))))
        };
        let mut run =
            RenderTester::mount(
                box_node(Mounted::new(RenderFlex::column()))
                    .child(box_node(tight()).child(box_node(leaf(&bad_attempts)).label("bad")))
                    .child(box_node(Mounted::new(RenderPadding::all(0.0))).child(
                        box_node(tight()).child(box_node(leaf(&good_attempts)).label("good")),
                    )),
            )
            .with_constraints(BoxConstraints::new(0.0, 200.0, 0.0, 200.0))
            .run_frame();
        let (bad, good) = (run.id("bad"), run.id("good"));

        run.update::<FlakyLeaf>(bad, |leaf| leaf.fail = true);
        run.update::<FlakyLeaf>(good, |_| {});
        let queued: Vec<RenderId> = run.owner().queued_for_layout();
        assert!(
            queued.len() == 2 && queued.contains(&bad) && queued.contains(&good),
            "{mode:?}: precondition: each leaf is its own relayout root, got {queued:?}",
        );
        let (bad_before, good_before) = (
            bad_attempts.load(Ordering::Relaxed),
            good_attempts.load(Ordering::Relaxed),
        );

        let mut failed = 0;
        while run.try_pump().is_err() {
            failed += 1;
            assert!(
                failed <= failed_frames,
                "{mode:?}: the failing root stops failing frames"
            );
        }

        assert_eq!(
            failed, failed_frames,
            "{mode:?}: frames the failing root failed"
        );
        assert_eq!(
            bad_attempts.load(Ordering::Relaxed) - bad_before,
            failed_frames,
            "{mode:?}: the failing root is attempted once per failed frame, then skipped",
        );
        assert!(
            run.owner().is_layout_poisoned(bad),
            "{mode:?}: the failing root is poisoned"
        );
        assert_eq!(
            good_attempts.load(Ordering::Relaxed) - good_before,
            1,
            "{mode:?}: the healthy root queued after the failing one is laid out",
        );
        assert!(
            !node(&run, good).needs_layout(),
            "{mode:?}: the healthy root is laid out, not left dirty",
        );
        run.pump_idle_frames(2);
    }
}

// ============================================================================
// Intrinsic-measurement poison — fixtures
// ============================================================================

// ============================================================================
// (a) Permanently-failing intrinsic probe poisons after the bound
// ============================================================================

// ============================================================================
// (b) Un-poison: fix the object + re-invalidate → intrinsic succeeds again
// ============================================================================

// ============================================================================
// (c) Transient intrinsic failure does not poison
// ============================================================================

// ============================================================================
// Public probe path (PipelineOwner::box_intrinsic_dimension)
// ============================================================================

// ============================================================================
// (d) A constraints change grants a poisoned node one fresh attempt
// ============================================================================

// ============================================================================
// Retention: a poisoned node's stand-in is its last committed size, not a
// fake recovery to zero
// ============================================================================

/// A leaf whose layout panics on demand, driven entirely through shared
/// handles rather than the harness [`FrameRun::update`] flow: `update` calls
/// `mark_needs_layout` on the edited node, which would lift the very poison
/// these tests exist to observe before the pass under test even runs.
///
/// Counts every attempt (`calls`) and, while `panic` is unset, returns
/// `size_on_success` constrained by the incoming constraints — letting a
/// test flip the leaf from failing to succeeding (or back) without ever
/// touching the tree itself.
#[derive(Debug)]
struct RetainingLeaf {
    calls: Arc<AtomicUsize>,
    panic: Arc<AtomicBool>,
    size_on_success: Rc<Cell<Size>>,
}

impl flui_foundation::inspect::Inspect for RetainingLeaf {
    fn kind(&self) -> &'static str {
        "RetainingLeaf"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderObject<BoxProtocol> for RetainingLeaf {
    fn perform_layout_raw(
        &mut self,
        ctx: &mut <BoxProtocol as flui_rendering::protocol::Protocol>::ErasedLayoutContext<'_>,
    ) -> flui_rendering::error::RenderResult<Size> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        assert!(
            !self.panic.load(Ordering::Relaxed),
            "RetainingLeaf: deliberate layout panic",
        );
        let size = self.size_on_success.get();
        Ok(ctx.constraints().constrain(size))
    }

    fn paint_raw(
        &self,
        _recorder: &mut flui_rendering::context::FragmentRecorder,
        _text: flui_rendering::TextSource<'_>,
        _child_count: usize,
        _size: Size,
    ) {
    }

    fn hit_test_raw(
        &self,
        _position: Offset,
        _child_count: usize,
        _size: Size,
        _hit_child: &mut dyn FnMut(usize, Option<Offset>, Option<Matrix4>) -> bool,
    ) -> HitTestOutcome {
        HitTestOutcome::miss()
    }
}

/// The [`RenderNode`] backing `id` in `run`'s owner.
///
/// `Probe::box_geometry` panics instead of returning `None` on a node that
/// never committed, and has no `geometry_degraded` counterpart — both are
/// exactly what the retention test below needs to read, so they go
/// through the node directly instead.
fn node(run: &FrameRun, id: RenderId) -> &RenderNode {
    run.owner()
        .render_tree()
        .get(id)
        .expect("render id must be live")
}

/// A poisoned leaf's stand-in geometry is its own LAST COMMITTED size, not a
/// fresh recomputation and not a collapse to zero — the retention half of
/// the contract.
///
/// Tree: `RenderPadding(5) → RenderPadding(5) → RetainingLeaf`, root
/// constraints LOOSE (0..200 × 0..200) so the leaf's size is never derivable
/// from its constraints alone (a collapse to `Size::ZERO` would otherwise be
/// invisible), and the leaf sits two levels below the root so it is never
/// itself the dirty root (whose size is constraint-derived by construction).
///
/// Two discriminators prove this test measures retention specifically:
///
/// - **Flip pass 2's `panic` back to `false`** (so the re-armed leaf would
///   now succeed at S2 = 50×60 instead of failing) and this test goes RED on
///   the geometry assertions: pass 3 would read the leaf at S2 and the
///   parent at 60×70 instead of the retained S1 / 40×50. `calls` alone
///   stays at 2 in that variant too — the unchanged-constraints cache
///   serves the leaf in pass 3 without another `perform_layout_raw` call
///   either way, so the call count cannot tell these two apart on its own.
/// - **Delete pass 2 entirely** (go straight from pass 1 to pass 3) and this
///   test goes RED on the call count: nothing ever poisons the leaf, so
///   marking the parent in pass 3 re-attempts it — `calls` reads 2 for a
///   completely different reason (a second real attempt, not a skip).
#[test]
pub(crate) fn a_poisoned_leaf_stands_in_with_its_last_committed_size_not_zero() {
    let s1 = Size::new(30.0, 40.0);
    let s2 = Size::new(50.0, 60.0);

    let calls = Arc::new(AtomicUsize::new(0));
    let panic = Arc::new(AtomicBool::new(false));
    let size_on_success = Rc::new(Cell::new(s1));

    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderPadding::all(5.0)))
            .label("root")
            .child(
                box_node(Mounted::new(RenderPadding::all(5.0)))
                    .label("parent")
                    .child(
                        box_node(RetainingLeaf {
                            calls: Arc::clone(&calls),
                            panic: Arc::clone(&panic),
                            size_on_success: Rc::clone(&size_on_success),
                        })
                        .label("leaf"),
                    ),
            ),
    )
    .with_constraints(BoxConstraints::new(0.0, 200.0, 0.0, 200.0))
    .run_frame();
    let parent = run.id("parent");
    let leaf = run.id("leaf");

    // Pass 1: the leaf lays out cleanly and commits S1.
    assert_eq!(node(&run, leaf).geometry_box(), Some(s1));
    assert_eq!(run.box_geometry(parent), Size::new(40.0, 50.0));
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert!(!node(&run, parent).geometry_degraded());

    // Pass 2: re-arm the leaf specifically (it must be re-armed before the
    // failing pass, or nothing below even runs) and fail it. The frame as a
    // whole still completes `Ok`: a descendant failure is swallowed by the
    // parent's child-layout callback, which hands the parent `Size::ZERO`
    // and records the failure against the leaf's retry budget.
    panic.store(true, Ordering::Relaxed);
    size_on_success.set(s2);
    run.owner_mut().mark_needs_layout(leaf);
    run.pump();
    assert_eq!(
        node(&run, leaf).geometry_box(),
        Some(s1),
        "a failed layout attempt must not touch the last committed geometry",
    );
    assert!(run.owner().is_layout_poisoned(leaf));
    // Tried alone first (ADR-0643), then in the layout of its parent, where it counts.
    assert_eq!(calls.load(Ordering::Relaxed), 3);
    assert!(node(&run, parent).geometry_degraded());
    assert_eq!(run.box_geometry(parent), Size::new(10.0, 10.0));

    // Pass 3: fix the condition (the leaf would now succeed at S2 if
    // re-attempted) but re-invalidate only the PARENT — not the leaf (that
    // would lift its poison) and not the root (whose cached geometry under
    // unchanged constraints would short-circuit before the parent's
    // `perform_layout` ever re-runs, per `layout_dirty_root`). The leaf
    // must stay skipped, and what stands in for it is its own last
    // COMMITTED size, not the fresh S2 it would now produce and not zero.
    panic.store(false, Ordering::Relaxed);
    run.owner_mut().mark_needs_layout(parent);
    run.pump();
    assert_eq!(
        calls.load(Ordering::Relaxed),
        3,
        "the poisoned leaf must not be re-attempted",
    );
    assert_eq!(
        node(&run, leaf).geometry_box(),
        Some(s1),
        "the poisoned leaf's stand-in is its last committed size, not the \
         value it would produce now if re-attempted",
    );
    assert_eq!(run.box_geometry(parent), Size::new(40.0, 50.0));
    assert!(node(&run, parent).geometry_degraded());
    assert!(run.owner().is_layout_poisoned(leaf));
}

// ============================================================================
// Recovery: the nodes a degraded pass left above a stand-in are laid out again
// ============================================================================

/// Shared handles of a [`RetainingLeaf`] mounted by a recovery test.
struct LeafHandles {
    calls: Arc<AtomicUsize>,
    panic: Arc<AtomicBool>,
}

/// A [`RetainingLeaf`] that lays out 40×40 until its `panic` is set.
fn retaining_leaf() -> (RetainingLeaf, LeafHandles) {
    let calls = Arc::new(AtomicUsize::new(0));
    let panic = Arc::new(AtomicBool::new(false));
    let leaf = RetainingLeaf {
        calls: Arc::clone(&calls),
        panic: Arc::clone(&panic),
        size_on_success: Rc::new(Cell::new(Size::new(40.0, 40.0))),
    };
    (leaf, LeafHandles { calls, panic })
}

/// A leaf that fails inside its ancestors' pass leaves them degraded; when the leaf and the nodes
/// above it are relayout boundaries, each recovery is a walk of its own that does not reach the
/// node above, and the pipeline lays out the degraded nodes above it in the same frame, boundary
/// after boundary, so they all commit healthy geometry.
///
/// Tree: `RenderPadding(5)` → `RenderConstrainedBox(tight 50×50)` → `RenderPadding(5)` →
/// `RenderConstrainedBox(tight 40×40)` → [`RetainingLeaf`]. The inner padding, the inner box and
/// the leaf each lay out under tight constraints, so each is a relayout boundary.
///
/// Fails if a recovery below a relayout boundary leaves the nodes above it degraded.
#[test]
pub(crate) fn a_recovery_below_a_relayout_boundary_lays_out_the_degraded_nodes_above_it() {
    let (leaf_object, handles) = retaining_leaf();
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderPadding::all(5.0)))
            .label("root")
            .child(
                box_node(Mounted::new(RenderConstrainedBox::new(
                    BoxConstraints::tight(Size::new(50.0, 50.0)),
                )))
                .label("outer")
                .child(
                    box_node(Mounted::new(RenderPadding::all(5.0)))
                        .label("parent")
                        .child(
                            box_node(Mounted::new(RenderConstrainedBox::new(
                                BoxConstraints::tight(Size::new(40.0, 40.0)),
                            )))
                            .label("sized")
                            .child(box_node(leaf_object).label("leaf")),
                        ),
                ),
            ),
    )
    .with_constraints(BoxConstraints::new(0.0, 200.0, 0.0, 200.0))
    .run_frame();
    let above = [
        run.id("sized"),
        run.id("parent"),
        run.id("outer"),
        run.id("root"),
    ];
    let leaf = run.id("leaf");
    for id in [leaf, above[0], above[1]] {
        assert!(
            node(&run, id).is_relayout_boundary(),
            "precondition: {id:?}, under tight constraints, is a relayout boundary"
        );
    }

    // The leaf fails inside the pass of every node above it: each boundary's mark stops at
    // itself, so each is marked, and the walk from the root lays them all out.
    handles.panic.store(true, Ordering::Relaxed);
    run.owner_mut().mark_needs_layout(leaf);
    for id in above {
        run.owner_mut().mark_needs_layout(id);
    }
    run.pump();
    assert!(run.owner().is_layout_poisoned(leaf));
    for id in above {
        assert!(
            node(&run, id).geometry_degraded(),
            "{id:?} laid out against the failed leaf's stand-in"
        );
    }

    // The cause is fixed and the leaf alone is marked: its walk stops at itself.
    handles.panic.store(false, Ordering::Relaxed);
    run.owner_mut().mark_needs_layout(leaf);
    run.pump();
    assert_eq!(handles.calls.load(Ordering::Relaxed), 3);
    assert!(!run.owner().is_layout_poisoned(leaf));
    for id in above {
        assert!(
            !node(&run, id).geometry_degraded(),
            "{id:?} is laid out again in the frame the leaf recovered"
        );
    }
    run.pump_idle_frames(2);
}

/// A recovery below a boundary lays its degraded parent out once; when the parent's pass still
/// reads another child's stand-in, the parent stays degraded and nothing above it is marked, so
/// the frame ends and the next frames are idle.
///
/// Tree: `RenderFlex::column` over two children, `RenderConstrainedBox(tight 40×40)` →
/// [`RetainingLeaf`] "mended" (a relayout boundary), and [`RetainingLeaf`] "broken".
///
/// Fails if the parent of the mended leaf is not laid out again, or if the broken leaf is retried.
#[test]
pub(crate) fn a_recovery_beside_a_child_that_still_fails_settles() {
    let (mended_object, mended) = retaining_leaf();
    let (broken_object, broken) = retaining_leaf();
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderFlex::column()))
            .label("column")
            .child(
                box_node(Mounted::new(RenderConstrainedBox::new(
                    BoxConstraints::tight(Size::new(40.0, 40.0)),
                )))
                .label("sized")
                .child(box_node(mended_object).label("mended")),
            )
            .child(box_node(broken_object).label("broken")),
    )
    .with_constraints(BoxConstraints::new(0.0, 200.0, 0.0, 200.0))
    .run_frame();
    let (column, sized, mended_id, broken_id) = (
        run.id("column"),
        run.id("sized"),
        run.id("mended"),
        run.id("broken"),
    );
    assert!(node(&run, mended_id).is_relayout_boundary());

    mended.panic.store(true, Ordering::Relaxed);
    broken.panic.store(true, Ordering::Relaxed);
    for id in [mended_id, broken_id, sized] {
        run.owner_mut().mark_needs_layout(id);
    }
    run.pump();
    assert!(run.owner().is_layout_poisoned(mended_id));
    assert!(run.owner().is_layout_poisoned(broken_id));
    assert!(node(&run, sized).geometry_degraded());
    assert!(node(&run, column).geometry_degraded());
    let broken_calls = broken.calls.load(Ordering::Relaxed);

    mended.panic.store(false, Ordering::Relaxed);
    run.owner_mut().mark_needs_layout(mended_id);
    run.pump();
    assert!(
        !node(&run, sized).geometry_degraded(),
        "the mended leaf's parent is laid out again"
    );
    assert!(
        node(&run, column).geometry_degraded(),
        "the column still reads the broken leaf's stand-in"
    );
    assert!(run.owner().is_layout_poisoned(broken_id));
    assert_eq!(
        broken.calls.load(Ordering::Relaxed),
        broken_calls,
        "the poisoned sibling is not retried"
    );
    run.pump_idle_frames(2);
}

/// A relayout root under a parent that another child keeps degraded marks that parent only when
/// its walk recovers a failure: a walk with nothing to recover, a walk that still reads a
/// stand-in and a walk whose root fails each lay out their root alone, and a failure runs once.
///
/// Tree: `RenderStack(StackFit::Expand)` → a [`RetainingLeaf`] that fails throughout, a second
/// [`RetainingLeaf`], and `RenderPadding(5)` → a third [`RetainingLeaf`]. The stack hands its
/// children tight constraints, so each is a relayout boundary.
///
/// Fails if a walk that recovers nothing, a degraded walk or a failed walk below a degraded
/// parent marks that parent.
#[test]
pub(crate) fn a_walk_that_recovers_nothing_marks_nothing_above_its_root() {
    let (broken_object, broken) = retaining_leaf();
    let (sibling_object, sibling) = retaining_leaf();
    let (inner_object, inner) = retaining_leaf();
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderStack::new().with_fit(StackFit::Expand)))
            .label("stack")
            .child(box_node(broken_object).label("broken"))
            .child(box_node(sibling_object).label("sibling"))
            .child(
                box_node(Mounted::new(RenderPadding::all(5.0)))
                    .label("padding")
                    .child(box_node(inner_object).label("inner")),
            ),
    )
    .with_constraints(BoxConstraints::tight(Size::new(100.0, 100.0)))
    .run_frame();
    let (stack, broken_id, sibling_id, padding, inner_id) = (
        run.id("stack"),
        run.id("broken"),
        run.id("sibling"),
        run.id("padding"),
        run.id("inner"),
    );
    for id in [broken_id, sibling_id, padding, inner_id] {
        assert!(
            node(&run, id).is_relayout_boundary(),
            "{id:?} is a boundary"
        );
    }

    // The broken leaf and the inner leaf fail inside the passes of the stack and the padding.
    broken.panic.store(true, Ordering::Relaxed);
    inner.panic.store(true, Ordering::Relaxed);
    for id in [broken_id, inner_id, padding, stack] {
        run.owner_mut().mark_needs_layout(id);
    }
    // What the frame answers for the failures is not what this test holds.
    drop(run.try_pump());
    assert!(node(&run, stack).geometry_degraded());
    assert!(node(&run, padding).geometry_degraded());
    let broken_calls = broken.calls.load(Ordering::Relaxed);
    let laid_out_alone = |run: &mut FrameRun, root: RenderId| {
        let before = run.owner().counters();
        run.owner_mut().mark_needs_layout(root);
        drop(run.try_pump());
        run.owner().counters().since(before).nodes_laid_out
    };

    // A healthy sibling with nothing to recover relays out alone, frame after frame.
    for _ in 0..3 {
        assert_eq!(
            laid_out_alone(&mut run, sibling_id),
            1,
            "a walk that recovers nothing lays out its root alone"
        );
    }

    // The padding relays out while its leaf still fails: its walk reads the leaf's stand-in.
    assert_eq!(
        laid_out_alone(&mut run, padding),
        1,
        "a walk that still reads a stand-in lays out its root alone"
    );
    assert!(node(&run, padding).geometry_degraded());

    // The sibling fails as a dirty root of its own, twice: the second time it has a failure on
    // record, and neither failure lays the stack out or runs the leaf twice.
    sibling.panic.store(true, Ordering::Relaxed);
    for _ in 0..2 {
        let calls = sibling.calls.load(Ordering::Relaxed);
        let laid_out = laid_out_alone(&mut run, sibling_id);
        assert_eq!(laid_out, 1, "a failed walk lays out its root alone");
        assert_eq!(
            sibling.calls.load(Ordering::Relaxed),
            calls + 1,
            "a failed walk marks nothing above its root, so the failure runs once"
        );
    }
    assert_eq!(
        broken.calls.load(Ordering::Relaxed),
        broken_calls,
        "the stack's poisoned child is not retried"
    );
    run.pump_idle_frames(2);
}

/// A degraded node that loses the children its pass read lays out as a leaf, which reads no
/// stand-in: the node is healthy, and a parent that serves it from its cache stays healthy.
///
/// Tree: `RenderPadding(5)` → `RenderPadding(5)` → `RenderConstrainedBox(loose)` →
/// [`RetainingLeaf`].
///
/// Fails if the leaf layout path leaves the flag a degraded pass set.
#[test]
pub(crate) fn a_degraded_node_that_loses_its_children_is_healthy_again() {
    let (leaf_object, handles) = retaining_leaf();
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderPadding::all(5.0)))
            .label("root")
            .child(
                box_node(Mounted::new(RenderPadding::all(5.0)))
                    .label("parent")
                    .child(
                        box_node(Mounted::new(RenderConstrainedBox::new(
                            BoxConstraints::new(0.0, 500.0, 0.0, 500.0),
                        )))
                        .label("node")
                        .child(box_node(leaf_object).label("leaf")),
                    ),
            ),
    )
    .with_constraints(BoxConstraints::new(0.0, 200.0, 0.0, 200.0))
    .run_frame();
    let (parent, degraded, leaf) = (run.id("parent"), run.id("node"), run.id("leaf"));

    handles.panic.store(true, Ordering::Relaxed);
    run.owner_mut().mark_needs_layout(leaf);
    run.pump();
    assert!(node(&run, degraded).geometry_degraded());

    assert_eq!(run.owner_mut().remove_render_object(leaf), 1);
    run.pump();
    assert!(
        !node(&run, degraded).geometry_degraded(),
        "a childless layout read no stand-in"
    );

    // A pass of the parent alone serves the node from its cache.
    run.owner_mut().mark_needs_layout(parent);
    run.pump();
    assert!(
        !node(&run, parent).geometry_degraded(),
        "the node's cached geometry is healthy"
    );
}

/// A 40×40 leaf that takes hits inside its size and publishes a semantics label.
#[derive(Debug)]
struct HealthyTarget {
    label: &'static str,
}

impl flui_foundation::inspect::Inspect for HealthyTarget {
    fn kind(&self) -> &'static str {
        "HealthyTarget"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl flui_rendering::traits::RenderBox for HealthyTarget {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<
            '_,
            flui_foundation::Leaf,
            flui_rendering::parent_data::BoxParentData,
        >,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(ctx.constraints().constrain(Size::new(40.0, 40.0)))
    }

    fn describe_semantics_configuration(
        &self,
        config: &mut flui_semantics::SemanticsConfiguration,
    ) {
        config.set_semantics_boundary(true);
        config.set_label(self.label);
    }
}

fn has_semantics_label(run: &FrameRun, expected: &str) -> bool {
    fn walk(
        owner: &flui_semantics::SemanticsOwner,
        id: flui_foundation::SemanticsId,
        expected: &str,
    ) -> bool {
        let Some(node) = owner.get(id) else {
            return false;
        };
        if node.label() == Some(expected) {
            return true;
        }
        node.children()
            .iter()
            .any(|&child| walk(owner, child, expected))
    }
    let owner = run.owner().semantics_owner().expect("semantics enabled");
    owner.root().is_some_and(|root| walk(owner, root, expected))
}

/// While a parent's layout pass left `NEEDS_LAYOUT` set because a direct child failed with a
/// retriable error (and even when another sibling under the same parent poisoned in that pass),
/// paint skips the parent, and hit-testing, `PipelineOwner::shows`, and semantics skip it too.
/// Marking a settled parent `mark_needs_layout` between frames keeps it hit-testable until the
/// next layout runs (ADR-0424 §3), and once the failing child poisons or recovers, paint,
/// hit-testing, and semantics all reach the parent again.
#[test]
pub(crate) fn an_unsettled_parent_is_neither_hit_nor_published_until_it_settles() {
    let retriable_attempts = Arc::new(AtomicUsize::new(0));
    let structural_attempts = Arc::new(AtomicUsize::new(0));
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderPadding::all(0.0)))
            .label("root")
            .child(
                box_node(Mounted::new(RenderStack::new().with_fit(StackFit::Loose)))
                    .label("parent")
                    .child(box_node(HealthyTarget { label: "healthy" }).label("healthy"))
                    .child(
                        box_node(FlakyLeaf {
                            attempts: Arc::clone(&structural_attempts),
                            fail: false,
                            mode: FailMode::Structural,
                            reload_hook_panics: false,
                        })
                        .label("structural"),
                    )
                    .child(
                        box_node(FlakyLeaf {
                            attempts: Arc::clone(&retriable_attempts),
                            fail: false,
                            mode: FailMode::Retriable,
                            reload_hook_panics: false,
                        })
                        .label("retriable"),
                    ),
            ),
    )
    .with_constraints(BoxConstraints::new(0.0, 200.0, 0.0, 200.0))
    .with_semantics_enabled()
    .run_frame();

    let parent = run.id("parent");
    let healthy = run.id("healthy");
    let structural = run.id("structural");
    let retriable = run.id("retriable");

    assert!(run.owner().shows(healthy), "settled frame shows healthy");
    assert!(
        run.hit(10.0, 10.0).contains(&healthy),
        "settled frame hits healthy"
    );
    assert!(
        has_semantics_label(&run, "healthy"),
        "settled frame publishes healthy"
    );

    // Inter-frame mark: the last frame settled and painted `parent`, so hit-testing and `shows`
    // keep reaching `healthy` before the next frame runs (ADR-0424 §3).
    run.owner_mut().mark_needs_layout(parent);
    assert!(
        run.owner().shows(healthy) && run.hit(10.0, 10.0).contains(&healthy),
        "a settled parent marked for layout between frames stays hit-testable"
    );

    // Competing failures in one pass: `structural` poisons immediately while `retriable` accrues
    // failure 1 of 3, so `parent` stays unsettled and unpainted.
    run.update::<FlakyLeaf>(structural, |leaf| leaf.fail = true);
    run.update::<FlakyLeaf>(retriable, |leaf| leaf.fail = true);
    run.pump();
    assert!(
        node(&run, parent).needs_layout(),
        "an open retriable sibling keeps the parent needing layout even when another sibling poisoned"
    );
    assert!(
        !run.owner()
            .presented_nodes(flui_layer::TrackTime::REST)
            .iter()
            .any(|n| n.id == healthy),
        "precondition: paint skipped the unsettled parent"
    );
    assert!(
        !run.owner().shows(healthy) && !run.hit(10.0, 10.0).contains(&healthy),
        "unsettled parent is not hit while paint skipped it"
    );
    assert!(
        !has_semantics_label(&run, "healthy"),
        "unsettled parent is not published to semantics while paint skipped it"
    );

    // Attempt 2 of 3 for `retriable`: still unsettled.
    run.owner_mut().mark_needs_layout(parent);
    run.pump();
    assert!(
        !run.owner().shows(healthy)
            && !run.hit(10.0, 10.0).contains(&healthy)
            && !has_semantics_label(&run, "healthy"),
        "attempt 2 of 3 keeps the parent unsettled across hit-testing and semantics"
    );

    // Attempt 3 of 3 poisons `retriable`: `parent` clears `NEEDS_LAYOUT`, paints `healthy`, and
    // becomes hit-testable and published again.
    run.owner_mut().mark_needs_layout(parent);
    run.pump();
    assert!(
        !node(&run, parent).needs_layout(),
        "once every failing child is poisoned, parent settles"
    );
    assert!(
        run.owner().shows(healthy)
            && run.hit(10.0, 10.0).contains(&healthy)
            && has_semantics_label(&run, "healthy"),
        "once settled and painted, healthy is hit and published again"
    );
}

/// A 40×40 leaf with its first line 8 px down, whose layout fails while `fail` is set and whose
/// answers to queries never do.
#[derive(Debug)]
struct MeasuredLeaf {
    layouts: Arc<AtomicUsize>,
    fail: bool,
}

impl MeasuredLeaf {
    const SIZE: Size = Size::new(40.0, 40.0);
}

impl flui_foundation::inspect::Inspect for MeasuredLeaf {
    fn kind(&self) -> &'static str {
        "MeasuredLeaf"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for MeasuredLeaf {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        self.layouts.fetch_add(1, Ordering::Relaxed);
        if self.fail {
            return Err(RenderError::contract_violation("MeasuredLeaf", "fails"));
        }
        Ok(ctx.constraints().constrain(Self::SIZE))
    }

    fn compute_min_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Ok(Self::SIZE.width)
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        _ctx: &mut BoxDryLayoutContext<'_>,
    ) -> RenderResult<Size> {
        Ok(constraints.constrain(Self::SIZE))
    }

    fn compute_dry_baseline(
        &self,
        _constraints: BoxConstraints,
        _baseline: TextBaseline,
        _ctx: &mut BoxDryBaselineContext<'_>,
    ) -> RenderResult<Option<f64>> {
        Ok(Some(8.0))
    }
}

/// Lays its child out at its own size and answers every query from the child's least width alone.
#[derive(Debug)]
struct AsksForWidth;

impl flui_foundation::inspect::Inspect for AsksForWidth {
    fn kind(&self) -> &'static str {
        "AsksForWidth"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for AsksForWidth {
    type Arity = Single;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> RenderResult<Size> {
        let size = ctx.constraints().biggest();
        ctx.layout_child(0, BoxConstraints::tight(size))
    }

    fn compute_min_intrinsic_width(
        &self,
        height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        ctx.child_min_intrinsic_width(0, height)
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        ctx: &mut BoxDryLayoutContext<'_>,
    ) -> RenderResult<Size> {
        let width = ctx.child_min_intrinsic_width(0, f64::INFINITY)?;
        Ok(constraints.constrain(Size::new(width, 10.0)))
    }

    fn compute_dry_baseline(
        &self,
        _constraints: BoxConstraints,
        _baseline: TextBaseline,
        ctx: &mut BoxDryBaselineContext<'_>,
    ) -> RenderResult<Option<f64>> {
        ctx.child_min_intrinsic_width(0, f64::INFINITY).map(Some)
    }
}

/// What a parent answers over a poisoned child is not kept. The child stands behind a relayout
/// boundary of its own and kept no answer that would lead its repair up to the parent, so a kept
/// answer would outlive the stand-in it was made of.
#[test]
pub(crate) fn an_answer_over_a_stand_in_is_asked_again_once_the_child_is_repaired() {
    let mut run = RenderTester::mount(
        box_node(AsksForWidth).child(
            box_node(MeasuredLeaf {
                layouts: Arc::new(AtomicUsize::new(0)),
                fail: false,
            })
            .label("leaf"),
        ),
    )
    .with_size(Size::new(100.0, 100.0))
    .run_frame();
    let root = run.root();
    let leaf = run.id("leaf");
    run.update::<MeasuredLeaf>(leaf, |leaf| leaf.fail = true);
    assert!(run.try_pump().is_err(), "precondition: the leaf fails");
    let loose = BoxConstraints::new(0.0, 200.0, 0.0, 200.0);
    let ask = |run: &mut FrameRun| {
        (
            run.min_intrinsic_width(root, f64::INFINITY),
            run.dry_layout(root, loose).width,
            run.dry_baseline(root, loose, TextBaseline::Alphabetic),
        )
    };

    assert_eq!(
        ask(&mut run),
        (0.0, 0.0, Some(0.0)),
        "precondition: the leaf is poisoned and answers with a stand-in"
    );

    run.update::<MeasuredLeaf>(leaf, |leaf| leaf.fail = false);
    assert_eq!(ask(&mut run), (40.0, 40.0, Some(40.0)));
}

/// Hands its first child `first` and its second loose constraints.
#[derive(Debug)]
struct Misconstrains {
    first: BoxConstraints,
}

impl flui_foundation::inspect::Inspect for Misconstrains {
    fn kind(&self) -> &'static str {
        "Misconstrains"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for Misconstrains {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> RenderResult<Size> {
        ctx.layout_child(0, self.first)?;
        ctx.layout_child(1, ctx.constraints().loosen())?;
        Ok(ctx.constraints().biggest())
    }
}

impl RenderSliver for Misconstrains {
    type Arity = Variable;
    type ParentData = SliverPhysicalParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Variable, SliverPhysicalParentData>,
    ) -> RenderResult<SliverGeometry> {
        ctx.layout_box_child(0, self.first)?;
        ctx.layout_box_child(1, BoxConstraints::new(0.0, 100.0, 0.0, 100.0))?;
        Ok(SliverGeometry::new(50.0, 50.0, 0.0))
    }
}

/// Keeps the fields of every error event.
#[derive(Clone, Default)]
struct ErrorLog(Arc<CrossThreadMutex<String>>);

impl tracing::Subscriber for ErrorLog {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        *metadata.level() == tracing::Level::ERROR
    }

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        struct Fields<'a>(&'a mut String);
        impl tracing::field::Visit for Fields<'_> {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                let _ = std::fmt::Write::write_fmt(self.0, format_args!("{field}={value:?} "));
            }
        }
        event.record(&mut Fields(&mut self.0.lock()));
    }

    fn enter(&self, _: &tracing::span::Id) {}

    fn exit(&self, _: &tracing::span::Id) {}
}

/// Constraints no size satisfies are the parent's defect: the child is not laid out under them,
/// the report names the parent, and the rest of the parent's children lay out. The child is laid
/// out as soon as the parent asks it properly.
#[test]
pub(crate) fn constraints_no_size_satisfies_are_refused_in_the_parents_name() {
    let unordered = BoxConstraints::new(50.0, 10.0, 0.0, 100.0);
    let negative = BoxConstraints::new(-1.0, 10.0, 0.0, 100.0);
    let not_a_number = BoxConstraints::new(0.0, f64::NAN, 0.0, 100.0);
    for in_sliver in [false, true] {
        for first in [unordered, negative, not_a_number] {
            let case = format!("{first:?}, in a sliver: {in_sliver}");
            let layouts = [Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0))];
            let count = |index: usize| layouts[index].load(Ordering::Relaxed);
            let leaf = |index: usize| {
                box_node(MeasuredLeaf {
                    layouts: Arc::clone(&layouts[index]),
                    fail: false,
                })
            };
            let root = if in_sliver {
                box_node(RenderViewport::with_offset(
                    AxisDirection::TopToBottom,
                    AxisDirection::LeftToRight,
                    ScrollPosition::fixed(0.0),
                ))
                .child(
                    sliver_node(Misconstrains { first })
                        .label("parent")
                        .child(leaf(0).label("first"))
                        .child(leaf(1).label("second")),
                )
            } else {
                box_node(Misconstrains { first })
                    .label("parent")
                    .child(leaf(0).label("first"))
                    .child(leaf(1).label("second"))
            };
            let log = ErrorLog::default();
            let mut run = tracing::subscriber::with_default(log.clone(), || {
                RenderTester::mount(root)
                    .with_size(Size::new(100.0, 100.0))
                    .run_frame()
            });
            assert_eq!(count(0), 0, "{case}: the child is not laid out");
            assert!(count(1) > 0, "{case}: its sibling is");
            assert_eq!(run.box_geometry(run.id("second")), MeasuredLeaf::SIZE);
            let log = log.0.lock().clone();
            assert!(
                log.contains("ContractViolation { render_object: \"Misconstrains\""),
                "{case}: the report names the parent, not the child: {log}"
            );

            // The refusal is a failure like another: once it is on record the child's stand-in
            // serves, and the parent is neither laid out nor reported again.
            let parent = run.id("parent");
            let second = run.id("second");
            let again = ErrorLog::default();
            tracing::subscriber::with_default(again.clone(), || {
                for _ in 0..3 {
                    run.owner_mut().mark_needs_layout(second);
                    run.pump();
                    run.owner_mut().mark_needs_layout(parent);
                    run.pump();
                }
            });
            assert!(
                !node(&run, parent).needs_layout(),
                "{case}: the parent settles on the stand-in"
            );
            assert_eq!(count(0), 0, "{case}: the child is still not laid out");
            let again = again.0.lock().clone();
            assert!(again.is_empty(), "{case}: said once, not again: {again}");

            run.update::<Misconstrains>(parent, |parent| {
                parent.first = BoxConstraints::new(0.0, 100.0, 0.0, 100.0);
            });
            run.pump();
            assert_eq!(
                run.box_geometry(run.id("first")),
                MeasuredLeaf::SIZE,
                "{case}: asked properly, the child lays out"
            );
        }
    }
}

// ============================================================================
// A layout that did not commit leaves nothing to serve
// ============================================================================

/// Lays its child out at the width its handle holds.
#[derive(Debug)]
struct Offers(Arc<AtomicUsize>);

impl flui_foundation::inspect::Inspect for Offers {
    fn kind(&self) -> &'static str {
        "Offers"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for Offers {
    type Arity = Single;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> RenderResult<Size> {
        let width = self.0.load(Ordering::Relaxed) as f64;
        ctx.layout_child(0, BoxConstraints::tight(Size::new(width, 10.0)))?;
        Ok(ctx.constraints().biggest())
    }
}

/// Lays its child out under its own constraints, then fails while its handle holds an error.
#[derive(Debug)]
struct FailsAfterItsChild(Rc<Cell<Option<FailMode>>>);

impl flui_foundation::inspect::Inspect for FailsAfterItsChild {
    fn kind(&self) -> &'static str {
        "FailsAfterItsChild"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for FailsAfterItsChild {
    type Arity = Single;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> RenderResult<Size> {
        let size = ctx.layout_child(0, *ctx.constraints())?;
        let mode = self.0.get();
        match mode {
            None => Ok(size),
            Some(FailMode::Structural) => Err(RenderError::contract_violation(
                "FailsAfterItsChild",
                "is broken",
            )),
            Some(FailMode::Retriable) => Err(RenderError::invalid_constraints(
                "FailsAfterItsChild",
                "are refused",
            )),
        }
    }
}

/// A clean node that failed under changed constraints lays out again when the former ones come
/// back: its child has the size of the failed layout, so the geometry it still holds from the
/// older one describes nothing.
///
/// Fails if a node whose last layout did not commit is served from its cache.
#[test]
pub(crate) fn a_failed_layout_is_not_served_from_the_one_before_it() {
    for mode in [FailMode::Retriable, FailMode::Structural] {
        let width = Arc::new(AtomicUsize::new(30));
        let failing = Rc::new(Cell::new(None));
        let mut run = RenderTester::mount(
            box_node(Offers(Arc::clone(&width))).label("root").child(
                box_node(FailsAfterItsChild(Rc::clone(&failing)))
                    .child(box_node(Mounted::new(RenderPadding::all(1.0))).label("leaf")),
            ),
        )
        .with_constraints(BoxConstraints::tight(Size::new(200.0, 200.0)))
        .run_frame();
        let (root, leaf) = (run.id("root"), run.id("leaf"));
        assert_eq!(run.box_geometry(leaf), Size::new(30.0, 10.0));

        failing.set(Some(mode));
        width.store(20, Ordering::Relaxed);
        run.owner_mut().mark_needs_layout(root);
        run.pump();
        assert_eq!(run.box_geometry(leaf), Size::new(20.0, 10.0), "{mode:?}");

        failing.set(None);
        width.store(30, Ordering::Relaxed);
        run.owner_mut().mark_needs_layout(root);
        run.pump();
        assert_eq!(run.box_geometry(leaf), Size::new(30.0, 10.0), "{mode:?}");
        run.pump_idle_frames(2);
    }
}
