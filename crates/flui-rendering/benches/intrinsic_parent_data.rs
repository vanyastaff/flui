//! Borrowed intrinsic path parent-data benchmark (flui-rendering ARCHITECTURE.md, parent-data
//! accessor).
//!
//! The question: how long `run_layout` takes when a parent's `perform_layout` asks a flex row of 1,
//! 8 or 64 children for its maximum intrinsic width, so that `box_intrinsic_query_borrowed` builds
//! its parent-data slices on a cold intrinsic cache, to compare a change to that path before and
//! after it.
//!
//! Every `box_intrinsic_query_borrowed` call for a non-leaf node builds three
//! child buffers on a cache miss:
//!   1. `child_ids` checked out from `arena.buffers.child_ids` (`BufferPool<RenderId>`).
//!   2. `child_parent_data_owned: SmallVec<[Option<Box<dyn ParentData>>; 8]>`: N
//!      `CloneParentData::clone_box` parent-data clones (inline container up to 8 children).
//!   3. `child_parent_data_refs: SmallVec<[Option<&dyn ParentData>; 8]>`: N fat-pointer
//!      refs that borrow from (2) (inline up to 8 children).
//!
//! These slices are built on cold intrinsic calls before the results are
//! memoized (`N = 64` spills `SmallVec` to the heap while `N <= 8` allocates
//! only the per-child `Box<dyn ParentData>` clones).
//!
//! ## Driver tree
//!
//! ```
//! IntrinsicQueryingDriver (Arity=Single)
//!   └─ RenderFlex::row() (N flex-bearing children)
//!        └─ N × RenderColoredBox (leaf, FlexParentData::inflexible())
//! ```
//!
//! The driver's `perform_layout` calls `ctx.child_max_intrinsic_width(0, ∞)`
//! before laying out the child.  That query routes through
//! `box_intrinsic_query_borrowed` on the `RenderFlex`, which calls
//! `build_intrinsic_child_parent_data` on its N children and builds all three
//! collections.  The `FlexParentData::inflexible()` seed on each leaf is what
//! `build_intrinsic_child_parent_data` clones, faithfully reproducing the full
//! allocation cost even without an element tree.
//!
//! N is parameterized over {1, 8, 64}.  Each criterion iteration receives a
//! freshly-built tree (setup is excluded from measurement), so the intrinsic
//! cache is empty and the full slice-build fires on every sample.
//!
//! Run:
//! ```sh
//! env -u CARGO_TARGET_DIR cargo bench -p flui-rendering --bench intrinsic_parent_data
//! ```

// Bench harness, not public API; `criterion_group!` generates the
// undocumentable entry fn.

mod helpers;

use flui_rendering::layout::Mounted;
use std::hint::black_box;

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use flui_foundation::Single;
use flui_foundation::geometry::Size;
use flui_objects::{RenderColoredBox, RenderFlex};
use flui_rendering::{
    constraints::BoxConstraints,
    context::{BoxHitTestContext, BoxLayoutContext},
    parent_data::{BoxParentData, FlexParentData},
    pipeline::PipelineOwner,
    testing::{box_node, tree},
    traits::RenderBox,
};

// ============================================================================
// Driver widget
// ============================================================================

/// A render box whose `perform_layout` queries child 0's max-intrinsic-width
/// BEFORE laying it out.
///
/// Querying a child's intrinsic from inside `perform_layout` routes through
/// `box_intrinsic_query_borrowed` (the borrowed-arena path wired by
/// `layout_dirty_root`).  That function calls `build_intrinsic_child_parent_data`
/// on the queried node's children, exercising the parent-data slice build we are
/// measuring.  Placing a multi-child `RenderFlex` at index 0 ensures the slice
/// is N elements wide.
#[derive(Debug, Default)]
struct IntrinsicQueryingDriver;

impl flui_foundation::inspect::Inspect for IntrinsicQueryingDriver {
    fn kind(&self) -> &'static str {
        "IntrinsicQueryingDriver"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for IntrinsicQueryingDriver {
    type Arity = Single;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok({
            // Triggers box_intrinsic_query_borrowed on child 0 (the RenderFlex),
            // which calls build_intrinsic_child_parent_data for its N children.
            // black_box prevents the compiler from eliding the query or sinking it
            // past the layout call.
            let _max_width = black_box(ctx.child_max_intrinsic_width(0, black_box(f64::INFINITY))?);
            let constraints = *ctx.constraints();
            ctx.layout_child(0, constraints)?;
            constraints.smallest()
        })
    }

    fn hit_test(&self, _ctx: &mut BoxHitTestContext<'_, Single, BoxParentData>) -> bool {
        false
    }
}

// ============================================================================
// Tree builder
// ============================================================================

/// Tight 500 × 100 constraints used by this bench (wide row, shallow height).
/// Inputs a batch keeps alive at once: each holds a render owner, and a process holds at most
/// 4 095 (ADR-0565 §3), where `BatchSize::SmallInput` keeps a tenth of a round.
const OWNER_BATCH: u64 = 1024;

fn bench_constraints() -> BoxConstraints {
    BoxConstraints::tight(Size::new(500.0, 100.0))
}

/// Build: `IntrinsicQueryingDriver` -> `RenderFlex::row()` -> `child_count`
/// `RenderColoredBox` leaves, each seeded with `FlexParentData::inflexible()`.
///
/// The seeds are installed on the children at mount, so `build_intrinsic_child_parent_data`
/// clones each child's own parent data on every intrinsic call, as with a view tree: the
/// N-alloc cost without requiring a full element tree.
fn build_intrinsic_bench_tree(child_count: usize) -> PipelineOwner {
    let flex_children = (0..child_count).map(|_| {
        box_node(RenderColoredBox::red(10.0, 10.0))
            .with_flex_parent_data(FlexParentData::inflexible())
    });

    let spec = box_node(IntrinsicQueryingDriver)
        .child(box_node(Mounted::new(RenderFlex::row())).children(flex_children));

    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let (root_id, _) = tree::mount(&mut owner, spec);
    owner.set_root_id(Some(root_id));
    owner.set_root_constraints(Some(bench_constraints()));
    owner
}

// ============================================================================
// Benchmark
// ============================================================================

/// Measures `run_layout` on a tree whose root queries a child's intrinsic
/// during `perform_layout`, exercising the `build_intrinsic_child_parent_data`
/// slice-build path for N = {1, 8, 64} flex children.
///
/// Each iteration receives a freshly-built, cache-empty tree via `iter_batched`
/// so the full borrowed-intrinsic walk (including slice construction) fires on
/// every sample.
fn bench_borrowed_intrinsic_parent_data(c: &mut Criterion) {
    let mut group = c.benchmark_group("intrinsic/borrowed_parent_data_slice");
    for &n in &[1_usize, 8, 64] {
        group.bench_with_input(BenchmarkId::from_parameter(n), &n, |b, &n| {
            b.iter_batched(
                || build_intrinsic_bench_tree(n),
                |mut owner| {
                    owner
                        .layout_pass()
                        .run_layout()
                        .expect("run_layout must succeed on a valid intrinsic-query tree");
                    // Prevent the optimizer from discarding the owner.
                    black_box(owner)
                },
                criterion::BatchSize::NumIterations(OWNER_BATCH),
            );
        });
    }
    group.finish();
}

criterion_group!(benches, bench_borrowed_intrinsic_parent_data);
criterion_main!(benches);
