//! Intrinsics / dry-layout cache: memoization, invalidation, and the
//! boundary-crossing escalation.
//!
//! Scenarios:
//! 1. a walk memoizes EVERY level — re-querying the root or the child
//!    costs zero recomputation, and the extent is part of the key;
//! 2. `mark_needs_layout` clears the caches along the walk and the
//!    next query recomputes; a reassemble clears every level;
//! 3. THE control pair: with no cached intrinsics a leaf invalidation
//!    stops at a relayout boundary; with cached intrinsics it
//!    escalates past the boundary to the ancestor that consumed them;
//! 4. dry layout flows child-aware through real objects and memoizes.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use flui_foundation::geometry::Size;
use flui_foundation::{Leaf, Variable};
use flui_objects::RenderConstrainedBox;
use flui_rendering::layout::Mounted;
use flui_rendering::{
    constraints::BoxConstraints,
    context::{BoxDryLayoutContext, BoxHitTestContext, BoxIntrinsicsContext, BoxLayoutContext},
    error::RenderError,
    pipeline::PipelineOwner,
    storage::IntrinsicDimension,
    testing::{FrameRun, Probe, RenderTester, box_node},
    traits::{RenderBox, TextBaseline},
};

use crate::common::BoxedRenderObject;

// ============================================================================
// Counting test objects
// ============================================================================

/// Leaf reporting a fixed 40×40 intrinsic footprint; every compute_*
/// call bumps a shared counter so cache hits are observable.
#[derive(Debug)]
struct CountingLeaf {
    intrinsic_runs: Arc<AtomicUsize>,
    dry_runs: Arc<AtomicUsize>,
    reassembles: Arc<AtomicUsize>,
    reassemble_panics: Arc<AtomicBool>,
}

impl CountingLeaf {
    fn new(
        intrinsic_runs: Arc<AtomicUsize>,
        dry_runs: Arc<AtomicUsize>,
        reassembles: Arc<AtomicUsize>,
        reassemble_panics: Arc<AtomicBool>,
    ) -> Self {
        Self {
            intrinsic_runs,
            dry_runs,
            reassembles,
            reassemble_panics,
        }
    }
}

impl flui_foundation::inspect::Inspect for CountingLeaf {
    fn kind(&self) -> &'static str {
        "CountingLeaf"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for CountingLeaf {
    type Arity = Leaf;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, Self::ParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(ctx.constraints().constrain(Size::new(40.0, 40.0)))
    }

    fn hit_test(&self, _ctx: &mut BoxHitTestContext<'_, Leaf, Self::ParentData>) -> bool {
        false
    }

    fn compute_min_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok({
            self.intrinsic_runs.fetch_add(1, Ordering::Relaxed);
            40.0
        })
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        _ctx: &mut BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok({
            self.dry_runs.fetch_add(1, Ordering::Relaxed);
            constraints.constrain(Size::new(40.0, 40.0))
        })
    }

    fn reassemble(&mut self) {
        self.reassembles.fetch_add(1, Ordering::Relaxed);
        assert!(
            !self.reassemble_panics.load(Ordering::Relaxed),
            "CountingLeaf: the reassemble hook failed"
        );
    }
}

/// Variable-arity container that folds children's min intrinsic widths
/// (max-of-children, the canonical container shape) and counts its
/// perform_layout calls so dirty-walk escalation is observable.
#[derive(Debug)]
struct CountingRoot {
    layout_runs: Arc<AtomicUsize>,
    reassemble_panics: Arc<AtomicBool>,
}

impl CountingRoot {
    fn new(layout_runs: Arc<AtomicUsize>, reassemble_panics: Arc<AtomicBool>) -> Self {
        Self {
            layout_runs,
            reassemble_panics,
        }
    }
}

impl flui_foundation::inspect::Inspect for CountingRoot {
    fn kind(&self) -> &'static str {
        "CountingRoot"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for CountingRoot {
    type Arity = Variable;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, Self::ParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok({
            self.layout_runs.fetch_add(1, Ordering::Relaxed);
            let constraints = *ctx.constraints();
            for i in 0..ctx.child_count() {
                ctx.layout_child(i, constraints.loosen())?;
            }
            constraints.biggest()
        })
    }

    fn hit_test(&self, _ctx: &mut BoxHitTestContext<'_, Variable, Self::ParentData>) -> bool {
        false
    }

    fn compute_min_intrinsic_width(
        &self,
        height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok({
            let mut max = 0.0_f64;
            for i in 0..ctx.child_count() {
                max = max.max(ctx.child_min_intrinsic_width(i, height)?);
            }
            max
        })
    }

    fn reassemble(&mut self) {
        assert!(
            !self.reassemble_panics.load(Ordering::Relaxed),
            "CountingRoot: the reassemble hook failed"
        );
    }
}

// ============================================================================
// Fixtures
// ============================================================================

struct Fixture {
    owner: PipelineOwner,
    root: flui_foundation::RenderId,
    leaf: flui_foundation::RenderId,
    intrinsic_runs: Arc<AtomicUsize>,
    leaf_reassembles: Arc<AtomicUsize>,
    reassemble_hooks_panic: Arc<AtomicBool>,
}

/// root (CountingRoot) → mid (RenderConstrainedBox, loose) → leaf
/// (CountingLeaf). The mid is a REAL object whose intrinsics forward to
/// the child constrained by its additional bounds.
fn fixture() -> Fixture {
    let intrinsic_runs = Arc::new(AtomicUsize::new(0));
    let dry_runs = Arc::new(AtomicUsize::new(0));
    let layout_runs = Arc::new(AtomicUsize::new(0));
    let leaf_reassembles = Arc::new(AtomicUsize::new(0));
    let reassemble_hooks_panic = Arc::new(AtomicBool::new(false));

    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let root = owner.insert(Box::new(CountingRoot::new(
        Arc::clone(&layout_runs),
        Arc::clone(&reassemble_hooks_panic),
    )) as BoxedRenderObject);
    let mid = owner
        .insert_child_render_object(
            root,
            Box::new(Mounted::new(RenderConstrainedBox::new(
                BoxConstraints::new(0.0, 500.0, 0.0, 500.0),
            ))),
        )
        .expect("mid insert");
    let leaf = owner
        .insert_child_render_object(
            mid,
            Box::new(CountingLeaf::new(
                Arc::clone(&intrinsic_runs),
                Arc::clone(&dry_runs),
                Arc::clone(&leaf_reassembles),
                Arc::clone(&reassemble_hooks_panic),
            )),
        )
        .expect("leaf insert");
    owner.set_root_id(Some(root));
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(300.0, 300.0))));

    Fixture {
        owner,
        root,
        leaf,
        intrinsic_runs,
        leaf_reassembles,
        reassemble_hooks_panic,
    }
}

// ============================================================================
// 1. Memoization per level + extent keying
// ============================================================================

pub(crate) fn intrinsic_walk_memoizes_every_level() {
    let mut f = fixture();

    let v = f
        .owner
        .box_intrinsic_dimension(f.root, IntrinsicDimension::MinWidth, 100.0)
        .expect("intrinsic query");
    assert_eq!(v, 40.0, "root folds mid's forward of the leaf's 40");
    assert_eq!(f.intrinsic_runs.load(Ordering::Relaxed), 1);

    // Same query again: the ROOT's cache answers — zero recomputation.
    let v = f
        .owner
        .box_intrinsic_dimension(f.root, IntrinsicDimension::MinWidth, 100.0)
        .expect("intrinsic re-query");
    assert_eq!(v, 40.0);
    assert_eq!(
        f.intrinsic_runs.load(Ordering::Relaxed),
        1,
        "root cache hit"
    );

    // Probing the LEAF directly also hits — the walk memoized every
    // level on the way down, not just the queried root.
    let v = f
        .owner
        .box_intrinsic_dimension(f.leaf, IntrinsicDimension::MinWidth, 100.0)
        .expect("leaf query");
    assert_eq!(v, 40.0);
    assert_eq!(
        f.intrinsic_runs.load(Ordering::Relaxed),
        1,
        "leaf cache hit"
    );

    // A different extent is a different key.
    f.owner
        .box_intrinsic_dimension(f.root, IntrinsicDimension::MinWidth, 50.0)
        .expect("new-extent query");
    assert_eq!(
        f.intrinsic_runs.load(Ordering::Relaxed),
        2,
        "the extent is part of the cache key"
    );
}

// ============================================================================
// 2. Invalidation clears the chain
// ============================================================================

/// A hot reload can change the code a memoized answer came from, so the reassemble that follows
/// it discards the cache at every level: the root's, the forwarding box's and the leaf's.
pub(crate) fn a_reassemble_forgets_a_memoized_intrinsic() {
    let mut f = fixture();

    f.owner
        .box_intrinsic_dimension(f.root, IntrinsicDimension::MinWidth, 100.0)
        .expect("intrinsic query");
    assert_eq!(
        f.intrinsic_runs.load(Ordering::Relaxed),
        1,
        "precondition: the walk computed the leaf once and memoized every level"
    );

    f.owner.reassemble();

    let v = f
        .owner
        .box_intrinsic_dimension(f.root, IntrinsicDimension::MinWidth, 100.0)
        .expect("intrinsic query after the reassemble");
    assert_eq!(v, 40.0);
    assert_eq!(
        f.intrinsic_runs.load(Ordering::Relaxed),
        2,
        "no level answered from the cache it held before the reassemble"
    );
}

/// A subscriber that panics on the event a reassemble emits, counting the events it saw.
struct PanicsOnTheReassembleEvent(Arc<AtomicUsize>);

impl tracing::Subscriber for PanicsOnTheReassembleEvent {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.is_event()
            && metadata.module_path() == Some("flui_rendering::pipeline::owner::reassemble")
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, _: &tracing::Event<'_>) {
        self.0.fetch_add(1, Ordering::Relaxed);
        panic!("the subscriber failed");
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// A render object's reassemble hook is user code, and so is the subscriber of the event a
/// reassemble emits. Here the root's hook, the leaf's and the subscriber all panic, and the
/// root's runs first: the leaf's still runs, no node is left with the cache the reload
/// outdated, and the panic the reassemble raises is the first one, the root's.
pub(crate) fn a_panicking_reassemble_hook_leaves_every_node_reassembled() {
    let mut f = fixture();
    f.owner
        .box_intrinsic_dimension(f.root, IntrinsicDimension::MinWidth, 100.0)
        .expect("intrinsic query");
    assert_eq!(f.intrinsic_runs.load(Ordering::Relaxed), 1);

    f.reassemble_hooks_panic.store(true, Ordering::Relaxed);
    let events = Arc::new(AtomicUsize::new(0));
    // A second dispatcher keeps the callsite's interest from being cached against another
    // thread's empty default.
    let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let raised =
        tracing::subscriber::with_default(PanicsOnTheReassembleEvent(Arc::clone(&events)), || {
            tracing::callsite::rebuild_interest_cache();
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f.owner.reassemble()))
        })
        .expect_err("a hook's panic is raised once every hook has run");
    tracing::callsite::rebuild_interest_cache();
    assert_eq!(
        flui_foundation::panic::payload_text(&*raised),
        Some("CountingRoot: the reassemble hook failed"),
        "of the three panics, the first is the one raised"
    );
    assert_eq!(
        f.leaf_reassembles.load(Ordering::Relaxed),
        1,
        "the leaf's hook ran after the root's panicked"
    );
    assert_eq!(
        events.load(Ordering::Relaxed),
        1,
        "the event was emitted, and its subscriber's panic did not replace the hook's"
    );

    f.owner
        .box_intrinsic_dimension(f.root, IntrinsicDimension::MinWidth, 100.0)
        .expect("intrinsic query after the reassemble");
    assert_eq!(
        f.intrinsic_runs.load(Ordering::Relaxed),
        2,
        "every level's cache was discarded before the first hook ran"
    );
}

/// With semantics on, a node's semantics mark wakes the host too. Enabling them queued the
/// root, so the first such wake is the mid node's: a wake that panics there keeps the leaf
/// below it from nothing, neither its cleared cache nor its hook, and is the panic raised.
pub(crate) fn a_reassemble_with_semantics_on_reaches_every_node_when_its_wake_panics() {
    let mut f = fixture();
    f.owner.set_semantics_enabled(true);
    f.owner
        .box_intrinsic_dimension(f.root, IntrinsicDimension::MinWidth, 100.0)
        .expect("intrinsic query");
    assert_eq!(f.intrinsic_runs.load(Ordering::Relaxed), 1);

    f.owner
        .set_on_need_visual_update(|| panic!("the host's wake failed"));
    let raised = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f.owner.reassemble()))
        .expect_err("the wake's panic is raised once everything has run");
    assert_eq!(
        flui_foundation::panic::payload_text(&*raised),
        Some("the host's wake failed"),
    );
    f.owner.set_on_need_visual_update(|| {});

    assert_eq!(
        f.leaf_reassembles.load(Ordering::Relaxed),
        1,
        "the leaf's hook ran"
    );
    f.owner
        .box_intrinsic_dimension(f.root, IntrinsicDimension::MinWidth, 100.0)
        .expect("intrinsic query after the reassemble");
    assert_eq!(
        f.intrinsic_runs.load(Ordering::Relaxed),
        2,
        "the leaf's cache was discarded"
    );
}

// ============================================================================
// 3. Control pair: boundary stops the walk ⇔ cached intrinsics escalate
// ============================================================================

// ============================================================================
// 4. Dry layout: child-aware through a real object + memoized
// ============================================================================

// ============================================================================
// 5. Dry baseline: child-aware through real objects + memoized
// ============================================================================

// ============================================================================
// 6. Passthrough proxy: intrinsics + dry layout forward unchanged
// ============================================================================

/// A height that depends on a child's dry size and baseline, as a text's does on its inline
/// children: `width` is what the child may take.
#[derive(Debug)]
struct HeightOfADryChild;

impl flui_foundation::inspect::Inspect for HeightOfADryChild {
    fn kind(&self) -> &'static str {
        "HeightOfADryChild"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for HeightOfADryChild {
    type Arity = Variable;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, Self::ParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let constraints = *ctx.constraints();
        ctx.layout_child(0, constraints)
    }

    fn paint(&self, ctx: &mut flui_rendering::context::PaintContext<'_, Variable>) {
        ctx.paint_children();
    }

    fn compute_max_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        let constraints = BoxConstraints::new(0.0, width, 0.0, f64::INFINITY);
        let size = ctx.child_dry_layout(0, constraints)?;
        let baseline = ctx.child_dry_baseline(0, constraints, TextBaseline::Alphabetic)?;
        Ok(size.height + baseline.unwrap_or(1.0))
    }
}

/// An intrinsic computation measures a child dry, alone and inside a layout that asks for the
/// intrinsic, and both keep the child's answer in its cache.
#[test]
fn an_intrinsic_height_measures_a_child_dry_in_a_query_and_in_a_layout() {
    let mount = || {
        let dry_runs = Arc::new(AtomicUsize::new(0));
        let leaf = CountingLeaf::new(
            Arc::new(AtomicUsize::new(0)),
            Arc::clone(&dry_runs),
            Arc::new(AtomicUsize::new(0)),
            Arc::new(AtomicBool::new(false)),
        );
        let measured = box_node(HeightOfADryChild).child(box_node(leaf));
        (measured, dry_runs)
    };

    let (measured, dry_runs) = mount();
    let mut run = RenderTester::mount(measured.label("measured")).run_layout();
    let id = run.id("measured");
    for _ in 0..2 {
        let height = run
            .owner_mut()
            .box_intrinsic_dimension(id, IntrinsicDimension::MaxHeight, 30.0)
            .expect("the child is measured");
        assert_eq!(height, 41.0, "the child's 40 and one for no baseline");
    }
    assert_eq!(dry_runs.load(Ordering::Relaxed), 1);

    let (measured, dry_runs) = mount();
    let run = RenderTester::mount(
        box_node(Mounted::new(flui_objects::RenderIntrinsicHeight::default()))
            .label("asks")
            .child(measured),
    )
    .with_constraints(BoxConstraints::new(0.0, 30.0, 0.0, 500.0))
    .run_layout();
    assert_eq!(run.box_geometry(run.id("asks")).height, 41.0);
    assert_eq!(dry_runs.load(Ordering::Relaxed), 1);
}

/// Asks its child's tallest height in its layout while it `asks`, and gives it one tight size
/// whatever it hears.
#[derive(Debug)]
struct AsksInItsLayout {
    asks: bool,
}

impl flui_foundation::inspect::Inspect for AsksInItsLayout {
    fn kind(&self) -> &'static str {
        "AsksInItsLayout"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for AsksInItsLayout {
    type Arity = Variable;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, Self::ParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        if self.asks {
            let _heard = ctx.child_intrinsic(0, IntrinsicDimension::MaxHeight, 30.0);
        }
        ctx.layout_child(0, BoxConstraints::tight(Size::new(30.0, 40.0)))
    }
}

/// Its dry size is as wide and as high as its child is wide at least.
#[derive(Debug)]
struct DryByWidth;

impl flui_foundation::inspect::Inspect for DryByWidth {
    fn kind(&self) -> &'static str {
        "DryByWidth"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for DryByWidth {
    type Arity = Variable;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, Self::ParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let constraints = *ctx.constraints();
        ctx.layout_child(0, constraints)
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        ctx: &mut BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        let width = ctx.child_min_intrinsic_width(0, f64::INFINITY)?;
        Ok(constraints.constrain(Size::new(width, width)))
    }
}

/// 20 by 20, in its layout and in every answer, but for the one it is set to fail.
#[derive(Debug)]
struct FailingLeaf {
    fails_layout: bool,
    fails_width: bool,
}

impl flui_foundation::inspect::Inspect for FailingLeaf {
    fn kind(&self) -> &'static str {
        "FailingLeaf"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for FailingLeaf {
    type Arity = Leaf;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, Self::ParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        if self.fails_layout {
            return Err(RenderError::contract_violation("FailingLeaf", "its layout"));
        }
        Ok(ctx.constraints().constrain(Size::new(20.0, 20.0)))
    }

    fn compute_min_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        if self.fails_width {
            return Err(RenderError::contract_violation("FailingLeaf", "its width"));
        }
        Ok(20.0)
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        _ctx: &mut BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(constraints.constrain(Size::new(20.0, 20.0)))
    }
}

/// A height a layout asks for that rests on a dry answer a poisoned child stands in for is not
/// kept: asked again once the child is repaired, it is the child's own.
#[test]
fn a_height_a_layout_takes_from_a_stand_in_is_asked_again() {
    let leaf = FailingLeaf {
        fails_layout: false,
        fails_width: false,
    };
    let dry = box_node(DryByWidth).child(box_node(leaf).label("leaf"));
    let measured = box_node(HeightOfADryChild).child(dry).label("measured");
    let mut run = RenderTester::mount(box_node(AsksInItsLayout { asks: false }).child(measured))
        .with_constraints(BoxConstraints::new(0.0, 100.0, 0.0, 100.0))
        .run_frame();
    let (asks, measured, leaf) = (run.root(), run.id("measured"), run.id("leaf"));
    let height = |run: &mut FrameRun| {
        run.owner_mut()
            .box_intrinsic_dimension(measured, IntrinsicDimension::MaxHeight, 30.0)
            .expect("the child is measured")
    };

    // Poisoned before anything asked it, so it has no answer of its own to stand in.
    run.update::<FailingLeaf>(leaf, |leaf| leaf.fails_layout = true);
    let _: Result<_, RenderError> = run.try_pump();
    assert!(run.owner().is_layout_poisoned(leaf), "premise");
    run.update::<AsksInItsLayout>(asks, |asks| asks.asks = true);
    let _: Result<_, RenderError> = run.try_pump();
    assert_eq!(height(&mut run), 1.0, "premise: a stand-in");

    run.update::<FailingLeaf>(leaf, |leaf| leaf.fails_layout = false);
    assert_eq!(height(&mut run), 21.0);
}

/// A child that fails its parent's width beneath a dry question is recorded as it is for one asked
/// alone: it is not asked again until it is marked.
#[test]
fn a_child_that_fails_beneath_a_dry_question_of_a_layout_is_poisoned() {
    let leaf = FailingLeaf {
        fails_layout: false,
        fails_width: true,
    };
    let loose = BoxConstraints::new(0.0, 100.0, 0.0, 100.0);
    let asked = box_node(Mounted::new(RenderConstrainedBox::new(loose)))
        .child(box_node(leaf).label("leaf"));
    let measured = box_node(HeightOfADryChild).child(box_node(DryByWidth).child(asked));
    let mut run = RenderTester::mount(box_node(AsksInItsLayout { asks: true }).child(measured))
        .with_constraints(loose)
        .run_frame();
    let leaf = run.id("leaf");
    assert!(run.owner().is_layout_poisoned(leaf));

    run.update::<FailingLeaf>(leaf, |leaf| leaf.fails_width = false);
    run.pump();
    assert!(!run.owner().is_layout_poisoned(leaf), "it is repaired");
}
