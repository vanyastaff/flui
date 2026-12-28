//! Layout pipeline benchmark.
//!
//! The question: how long `PipelineOwner::run_layout` takes over a flat tree (a `RenderFlex` root
//! with N leaves), a deep single-child chain and a wide tree, each at 10, 100 and 1,000 nodes, and
//! how long `layout_dirty_root` takes over the flat tree, to compare a change to layout before and
//! after it.
//!
//! Each benchmark builds a fresh tree in `setup` (not counted) then times only the work that
//! happens on every frame.
//!
//! Run with:
//!   cargo bench -p flui-rendering --bench layout

// Bench harness, not public API; `criterion_group!` generates the
// undocumentable entry fn.

mod helpers;

use std::hint::black_box;

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use flui_foundation::geometry::Size;
use flui_rendering::constraints::BoxConstraints;

// ============================================================================
// Flat: 1 RenderFlex root + N leaves
// ============================================================================

/// Inputs a batch keeps alive at once: each holds a render owner, and a process holds at most
/// 4 095 (ADR-0548 §3), where `BatchSize::SmallInput` keeps a tenth of a round.
const OWNER_BATCH: u64 = 1024;

fn bench_flat_run_layout(c: &mut Criterion) {
    let mut group = c.benchmark_group("layout/flat");
    for &n in &[10_usize, 100, 1_000] {
        group.bench_with_input(BenchmarkId::from_parameter(n), &n, |b, &n| {
            b.iter_batched(
                || helpers::build_flat(n),
                |mut owner| {
                    owner
                        .layout_pass()
                        .run_layout()
                        .expect("run_layout must succeed on a valid flat tree");
                    // Prevent the optimizer from discarding the owner.
                    black_box(owner)
                },
                criterion::BatchSize::NumIterations(OWNER_BATCH),
            );
        });
    }
    group.finish();
}

// ============================================================================
// Deep: single-child chains of 10, 100 and 1 000 nodes
// ============================================================================

fn bench_deep_run_layout(c: &mut Criterion) {
    let mut group = c.benchmark_group("layout/deep");
    for &depth in &[10_usize, 100, 1_000] {
        group.bench_with_input(BenchmarkId::from_parameter(depth), &depth, |b, &depth| {
            b.iter_batched(
                || helpers::build_deep(depth),
                |mut owner| {
                    owner
                        .layout_pass()
                        .run_layout()
                        .expect("run_layout must succeed on a valid deep chain");
                    black_box(owner)
                },
                criterion::BatchSize::NumIterations(OWNER_BATCH),
            );
        });
    }
    group.finish();
}

// ============================================================================
// Wide: RenderFlex + N children (distinct name for intent clarity)
// ============================================================================

fn bench_wide_run_layout(c: &mut Criterion) {
    let mut group = c.benchmark_group("layout/wide");
    for &n in &[10_usize, 100, 1_000] {
        group.bench_with_input(BenchmarkId::from_parameter(n), &n, |b, &n| {
            b.iter_batched(
                || helpers::build_wide(n),
                |mut owner| {
                    owner
                        .layout_pass()
                        .run_layout()
                        .expect("run_layout must succeed on a valid wide tree");
                    black_box(owner)
                },
                criterion::BatchSize::NumIterations(OWNER_BATCH),
            );
        });
    }
    group.finish();
}

// ============================================================================
// layout_dirty_root in isolation (measures the single-root layout entry point)
// ============================================================================

fn bench_layout_dirty_root(c: &mut Criterion) {
    let mut group = c.benchmark_group("layout/dirty_root");
    for &n in &[10_usize, 100, 1_000] {
        group.bench_with_input(BenchmarkId::from_parameter(n), &n, |b, &n| {
            let constraints = BoxConstraints::tight(Size::new(200.0, 200.0));
            b.iter_batched(
                || helpers::build_flat(n),
                |mut owner| {
                    let root_id = owner.root_id().expect(
                        "root must be set: build_flat always sets root_id before returning",
                    );
                    let size = owner
                        .layout_pass()
                        .layout_dirty_root(root_id, black_box(constraints))
                        .expect("layout_dirty_root must succeed on a freshly built valid tree");
                    black_box(size)
                },
                criterion::BatchSize::NumIterations(OWNER_BATCH),
            );
        });
    }
    group.finish();
}

criterion_group!(
    benches,
    bench_flat_run_layout,
    bench_deep_run_layout,
    bench_wide_run_layout,
    bench_layout_dirty_root,
);
criterion_main!(benches);
