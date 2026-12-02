//! Virtualization core benchmark (ADR-0003, including the lazy-sliver consumer).
//!
//! The question: how long the `Virtualizer` takes to seek an offset to an index, an index to an
//! offset and a scroll window to its visible band over 1,000, 10,000 and 100,000 items, to grow by
//! inserts over 256, 1,024 and 4,096 items, and how long the lazy `RenderSliverList` takes to query
//! its band and to lay out a settled frame over 1,000, 10,000 and 100,000 items, each against a
//! naive flat-array baseline where one exists, to compare a change to either before and after it.
//!
//! ## Virtualizer core
//!
//! Demonstrates the asymptotic win of the augmented B+-tree-backed
//! [`Virtualizer`] over a naive flat-array baseline on the three operations the
//! ADR rejected Fenwick for:
//!
//! - **offset → index** (scroll seek): tree is `O(log n)`, the naive linear scan
//!   is `O(n)`.
//! - **index → offset** (prefix sum): tree is `O(log n)`, the naive sum is
//!   `O(n)`.
//! - **structural growth** (dynamic-list build): the tree grows by `O(log n)`
//!   front `splice`s (`O(n log n)` total); a Fenwick/BIT cannot insert mid-list at all —
//!   a structural edit shifts indices, forcing an `O(n)` rebuild of the
//!   cumulative structure (`O(n²)` total). This is the decisive reason the ADR
//!   rejected a Fenwick/BIT for a *dynamic* list, and what this bench isolates.
//!
//!   NB: the baseline here is the **Fenwick rebuild cost** (an `O(n)` arithmetic
//!   pass), *not* a plain `Vec::insert` shift. A `Vec::insert` is a single
//!   `memmove` of 4-byte floats — a SIMD/cache-optimal constant so small it
//!   *beats* the tree until ~5k items, which would understate the tree's win and
//!   measure the wrong alternative (a flat array is not the rejected Fenwick).
//!
//! ## Lazy sliver consumer
//!
//! The `lazy_sliver` group measures the two hot paths of the request-strategy
//! [`RenderSliverList`] at N = 1k / 10k / 100k items:
//!
//! - **`query_band`** — the `Virtualizer::query` call that selects the
//!   visible + cache band inside `perform_layout`: `O(log n)`, constant w.r.t.
//!   N because the band width (≈ K items) is fixed by the viewport.
//! - **`frame_settled`** — one `run_layout` pass on a pipeline whose settled
//!   visible+cache band residents are seeded directly (no `ChildManager` is
//!   wired to a bare pipeline, so nothing here is ever built on demand):
//!   steady-state per-frame cost, `O(K log N)` where K is band size.
//!
//! Run with:
//!   cargo bench -p flui-rendering --bench virtualizer

// Bench harness, not public API; `criterion_group!` generates the
// undocumentable entry fn.

use std::hint::black_box;

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use flui_foundation::geometry::Size;
use flui_foundation::{Leaf, Variable};
use flui_objects::RenderSliverList;
use flui_rendering::{
    PipelineOwner,
    constraints::{BoxConstraints, SliverConstraints},
    context::{BoxHitTestContext, BoxLayoutContext},
    parent_data::{BoxParentData, SliverMultiBoxAdaptorParentData},
    protocol::{BoxProtocol, SliverProtocol},
    testing::sliver as sliver_presets,
    traits::{RenderBox, RenderObject},
    virtualization::{ScrollWindow, Virtualizer},
};

/// Sizes spanning two orders of magnitude so the `log n` vs `n` gap is visible.
const SIZES: &[usize] = &[1_000, 10_000, 100_000];

/// Deterministic non-uniform extent for item `i` (so neither structure can
/// shortcut via uniform spacing).
#[inline]
fn extent_for(i: usize) -> f64 {
    (i % 17 + 1) as f64
}

/// Naive flat-array baseline: a `Vec` of extents. Seeks scan linearly; a
/// mid-list insert/remove shifts the tail. This is the `O(n)` structure the
/// tree beats (and the shape a Fenwick/BIT shares for structural edits).
struct NaiveExtents {
    extents: Vec<f64>,
}

impl NaiveExtents {
    fn new(count: usize) -> Self {
        Self {
            extents: (0..count).map(extent_for).collect(),
        }
    }

    /// `O(n)` prefix sum.
    fn offset_of(&self, index: usize) -> f64 {
        self.extents.iter().take(index).sum()
    }

    /// `O(n)` linear scan for the item containing `offset`.
    fn seek(&self, offset: f64) -> usize {
        let mut acc = 0.0;
        for (i, &e) in self.extents.iter().enumerate() {
            if acc + e > offset {
                return i;
            }
            acc += e;
        }
        self.extents.len().saturating_sub(1)
    }

    fn total(&self) -> f64 {
        self.extents.iter().sum()
    }
}

/// The ADR's rejected alternative: a Fenwick/BIT (modeled by a cumulative-sum
/// cache). It seeks in `O(log n)` — competitive with the tree — but **cannot
/// insert mid-list**: a structural edit shifts indices, so the cumulative
/// structure must be rebuilt in an `O(n)` arithmetic pass. That per-edit `O(n)`
/// (not the `O(log n)` of a tree rebalance) is exactly why a Fenwick is the
/// wrong tool for a *dynamic* list, and the cost this baseline isolates.
struct FenwickRebuildBaseline {
    extents: Vec<f64>,
    /// `cumulative[i] = sum(extents[0..=i])`; rebuilt `O(n)` after every edit.
    cumulative: Vec<f64>,
}

impl FenwickRebuildBaseline {
    fn new() -> Self {
        Self {
            extents: Vec::new(),
            cumulative: Vec::new(),
        }
    }

    /// Insert one item, then rebuild the cumulative array — an `O(n)` arithmetic
    /// pass, the structural-edit cost a Fenwick/BIT pays (it has no `O(log n)`
    /// insert; index shift invalidates the whole prefix structure).
    fn insert_and_rebuild(&mut self, index: usize, extent: f64) {
        self.extents.insert(index, extent);
        self.cumulative.clear();
        self.cumulative.reserve(self.extents.len());
        let mut acc = 0.0;
        for &e in &self.extents {
            acc += e;
            self.cumulative.push(acc);
        }
    }

    fn total(&self) -> f64 {
        self.cumulative.last().copied().unwrap_or(0.0)
    }
}

fn build_virtualizer(count: usize) -> Virtualizer {
    let mut v = Virtualizer::new(count, 1.0);
    for i in 0..count {
        v.set_measured(i, extent_for(i), (0, 0.0));
    }
    v
}

// ============================================================================
// offset -> index seek
// ============================================================================

fn bench_seek_offset_to_index(c: &mut Criterion) {
    let mut group = c.benchmark_group("virtualizer/seek_offset_to_index");
    for &n in SIZES {
        let v = build_virtualizer(n);
        let naive = NaiveExtents::new(n);
        let probe = naive.total() / 2.0; // mid-content offset

        group.bench_with_input(BenchmarkId::new("tree_log_n", n), &n, |b, _| {
            // `query` takes `&self` — the returned range is a pure function of
            // the window and current extents, so the captured `v` is reused
            // across iterations with no per-iter clone or mutation.
            b.iter(|| {
                let r = v.query(&ScrollWindow::new(black_box(probe), 1.0));
                black_box(r.first)
            });
        });
        group.bench_with_input(BenchmarkId::new("naive_linear", n), &n, |b, _| {
            b.iter(|| black_box(naive.seek(black_box(probe))));
        });
    }
    group.finish();
}

// ============================================================================
// Realistic windowed query (the production hot path: dual visible + cache band)
// ============================================================================
//
// The single-point seek above uses a 1px window, collapsing all four band edges
// to one point — the best case for the shared descent. This models a real
// viewport instead: an 800px visible band with a 250px cache buffer each side.
// The four edges (cache/visible start/end) still cluster within ~1300px, tiny
// against a 100k-item list, so `query`'s `seek_sorted` resolves them in one
// shared-prefix descent. The naive baseline must linear-scan once per edge.

/// Realistic viewport main-axis extent for the windowed-query bench.
const VIEWPORT: f64 = 800.0;
/// Realistic cache buffer kept on each side of the viewport.
const CACHE_SIDE: f64 = 250.0;

fn bench_query_window(c: &mut Criterion) {
    let mut group = c.benchmark_group("virtualizer/query_window");
    for &n in SIZES {
        let v = build_virtualizer(n);
        let naive = NaiveExtents::new(n);
        // Centre the viewport in the content (all SIZES have total >> VIEWPORT).
        let offset = (naive.total() - VIEWPORT) / 2.0;
        let window = ScrollWindow {
            offset,
            main_extent: VIEWPORT,
            cache_before: CACHE_SIDE,
            cache_after: CACHE_SIDE,
        };

        group.bench_with_input(BenchmarkId::new("tree_shared_descent", n), &n, |b, _| {
            b.iter(|| {
                let r = v.query(black_box(&window));
                black_box((r.first, r.last, r.cache_first, r.cache_last))
            });
        });
        group.bench_with_input(BenchmarkId::new("naive_linear_x4", n), &n, |b, _| {
            // A flat array has no shared descent: one O(n) scan per band edge.
            b.iter(|| {
                let e0 = naive.seek(black_box(offset - CACHE_SIDE));
                let e1 = naive.seek(black_box(offset));
                let e2 = naive.seek(black_box(offset + VIEWPORT));
                let e3 = naive.seek(black_box(offset + VIEWPORT + CACHE_SIDE));
                black_box((e0, e1, e2, e3))
            });
        });
    }
    group.finish();
}

// ============================================================================
// index -> offset seek
// ============================================================================

fn bench_seek_index_to_offset(c: &mut Criterion) {
    let mut group = c.benchmark_group("virtualizer/seek_index_to_offset");
    for &n in SIZES {
        let v = build_virtualizer(n);
        let naive = NaiveExtents::new(n);
        let probe = n / 2;

        group.bench_with_input(BenchmarkId::new("tree_log_n", n), &n, |b, _| {
            b.iter(|| black_box(v.offset_of(black_box(probe))));
        });
        group.bench_with_input(BenchmarkId::new("naive_linear", n), &n, |b, _| {
            b.iter(|| black_box(naive.offset_of(black_box(probe))));
        });
    }
    group.finish();
}

// ============================================================================
// Dynamic-list structural growth (the Fenwick-vs-SumTree decider)
// ============================================================================
//
// The decisive structural difference is not a single edit but *repeated*
// structural edits at a non-tail position — the dynamic-list workload (inserts,
// reorders, infinite feeds) the ADR rejected a Fenwick/BIT for. We build a list
// of `n` items by inserting one at a time at the *front*:
//
// - **tree**: each insert is an `O(log n)` `splice` at index 0 followed by an
//   `O(log n)` `set_measured` of the new item, so building the list is
//   `O(n log n)` — the backing tree never shifts, it splits and joins.
// - **Fenwick rebuild**: each insert shifts indices and forces an `O(n)`
//   arithmetic rebuild of the cumulative structure, so building the list is
//   `O(n²)` — the structural-edit cost that disqualified a Fenwick/BIT. (A plain
//   `Vec::insert` memmove would be the wrong baseline: its constant is so small
//   it beats the tree until ~5k items and it isn't the rejected alternative.)
//
// Sizes are kept modest because the Fenwick baseline is `O(n²)`; the asymptotic
// separation is visible from the smallest size up.

/// Sizes for the `O(n²)` Fenwick-rebuild structural bench (kept modest so the
/// quadratic baseline stays in a measurable range).
const GROWTH_SIZES: &[usize] = &[256, 1_024, 4_096];
fn bench_structural_growth(c: &mut Criterion) {
    let mut group = c.benchmark_group("virtualizer/structural_growth");
    for &n in GROWTH_SIZES {
        group.bench_with_input(BenchmarkId::new("tree_n_log_n", n), &n, |b, _| {
            b.iter(|| {
                // Grow 0 -> n by front insertion; each step is an O(log n)
                // splice and an O(log n) measurement (no element shift). The
                // extents vary so neighbouring items stay distinct runs.
                let mut v = Virtualizer::new(0, 1.0);
                for k in 0..n {
                    let spliced = v
                        .splice(black_box(0), 0, 1, v.anchor_item())
                        .expect("a splice at 0 is in range");
                    let _ = v.set_measured(0, extent_for(k), spliced.anchor);
                }
                black_box(v.len())
            });
        });
        group.bench_with_input(BenchmarkId::new("fenwick_rebuild", n), &n, |b, _| {
            b.iter(|| {
                // Build the same list by front-insertion; each step rebuilds the
                // cumulative array O(n), so the build is O(n^2) — the Fenwick
                // structural-edit cost.
                let mut fenwick = FenwickRebuildBaseline::new();
                for k in 0..n {
                    fenwick.insert_and_rebuild(0, black_box(extent_for(k)));
                }
                black_box(fenwick.total())
            });
        });
    }
    group.finish();
}

// ============================================================================
// Lazy sliver consumer
// ============================================================================
//
// Two benches at N = 1k / 10k / 100k:
//
// - `query_band`: the `Virtualizer::query` call inside `perform_layout`.
//   O(log N) — constant w.r.t. N because the band width K is fixed by the
//   viewport.  This is the *inner* hot path; the outer bench captures the
//   full pipeline.
//
// - `frame_settled`: one `run_layout` pass with a fully-settled pipeline
//   (band already built, no pending deferred inserts).  O(K · log N),
//   where K ≈ (viewport + 2×cache) / item_height is bounded by the viewport
//   and independent of N.

/// Minimal Box leaf for bench scaffolding.
#[derive(Debug, Clone)]
struct BenchBox {
    height: f64,
}

impl flui_foundation::inspect::Inspect for BenchBox {
    fn kind(&self) -> &'static str {
        "BenchBox"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for BenchBox {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, Self::ParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(Size::new(ctx.constraints().max_width, self.height))
    }

    fn hit_test(&self, _ctx: &mut BoxHitTestContext<'_, Leaf, Self::ParentData>) -> bool {
        false
    }
}

/// Box host that drives one Sliver child with fixed `SliverConstraints`.
#[derive(Debug, Clone)]
struct BenchSliverHost {
    constraints: SliverConstraints,
}

impl flui_foundation::inspect::Inspect for BenchSliverHost {
    fn kind(&self) -> &'static str {
        "BenchSliverHost"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for BenchSliverHost {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, Self::ParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok({
            if ctx.child_count() > 0 {
                let _ = ctx.layout_sliver_child(0, self.constraints)?;
            }
            ctx.constraints().biggest()
        })
    }

    fn hit_test(&self, _ctx: &mut BoxHitTestContext<'_, Variable, Self::ParentData>) -> bool {
        false
    }
}

const BENCH_ITEM_HEIGHT: f64 = 50.0;
const BENCH_VIEWPORT: f64 = 300.0;

/// Resident count that covers the settled visible+cache band at
/// [`BENCH_VIEWPORT`]/[`BENCH_ITEM_HEIGHT`] with headroom: window ≈
/// `viewport(300) + cache_before(50) + cache_after(100)` = 450 px ⇒ 9 items;
/// rounded up with margin so the band is fully resident, never partial.
const BENCH_RESIDENT_COUNT: usize = 12;

fn bench_constraints(scroll_offset: f64) -> SliverConstraints {
    sliver_presets::vertical()
        .scroll_offset(scroll_offset)
        .remaining_paint_extent(BENCH_VIEWPORT)
        .cross_axis_extent(300.0)
        .viewport_main_axis_extent(BENCH_VIEWPORT)
        .remaining_cache_extent(BENCH_VIEWPORT + 100.0)
        .cache_origin(-50.0)
        .build()
}

/// Build a request-strategy `RenderSliverList` pipeline at `n_items`, with
/// the settled visible+cache band's residents seeded directly.
///
/// `RenderSliverList` never builds a child itself — construction is the
/// element tree's `ChildManager`'s job, which this bare-pipeline bench has
/// none of. Seeding `BENCH_RESIDENT_COUNT` residents up front (each carrying
/// the `SliverMultiBoxAdaptorParentData` the band-reconciliation walk keys
/// off) reproduces the steady state a real `ChildManager` converges to,
/// without needing one: no deferred inserts are ever pending, so one
/// `run_layout` call is enough to settle.
///
/// Returns the settled `(owner, root_id, sliver_id)`.
fn build_settled_list(
    n_items: usize,
) -> (
    PipelineOwner,
    flui_foundation::RenderId,
    flui_foundation::RenderId,
) {
    let constraints = bench_constraints(0.0);
    let list = RenderSliverList::new(n_items, BENCH_ITEM_HEIGHT);

    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let root_id = owner
        .insert(Box::new(BenchSliverHost { constraints }) as Box<dyn RenderObject<BoxProtocol>>);
    let sliver_id = owner
        .insert_sliver_child_render_object(
            root_id,
            Box::new(list) as Box<dyn RenderObject<SliverProtocol>>,
        )
        .expect("sliver node must insert under root host");

    for logical_index in 0..BENCH_RESIDENT_COUNT {
        let child_id = owner
            .insert_child_render_object(
                sliver_id,
                Box::new(BenchBox {
                    height: BENCH_ITEM_HEIGHT,
                }) as Box<dyn RenderObject<BoxProtocol>>,
            )
            .expect("sliver node must accept a resident Box child");
        let _ = owner.update_parent_data(child_id, |parent_data| {
            parent_data.set(Box::new(SliverMultiBoxAdaptorParentData::new(
                logical_index,
            )));
            flui_rendering::RenderUpdateImpact::NONE
        });
    }

    owner.set_root_id(Some(root_id));
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(
        300.0,
        BENCH_VIEWPORT,
    ))));

    owner
        .layout_pass()
        .run_layout()
        .expect("layout must not fail during bench setup");
    (owner, root_id, sliver_id)
}

fn bench_lazy_sliver_query_band(c: &mut Criterion) {
    let mut group = c.benchmark_group("lazy_sliver/query_band");
    // `query_band` is the O(log N) Virtualizer::query call. N controls tree
    // depth; band width K ≈ (viewport+cache)/item_height is fixed. Expected
    // result: nearly flat across N (log factor ~10/13/17 for 1k/10k/100k).
    for &n in SIZES {
        let v = build_virtualizer(n);
        let window = ScrollWindow {
            offset: 0.0,
            main_extent: BENCH_VIEWPORT,
            cache_before: 50.0,
            cache_after: 100.0,
        };
        group.bench_with_input(BenchmarkId::new("tree_log_n", n), &n, |b, _| {
            b.iter(|| {
                let r = v.query(black_box(&window));
                black_box((r.first, r.last, r.cache_first, r.cache_last))
            });
        });
    }
    group.finish();
}

fn bench_lazy_sliver_frame_settled(c: &mut Criterion) {
    let mut group = c.benchmark_group("lazy_sliver/frame_settled");
    // `frame_settled`: one `run_layout` pass over an already-settled resident
    // band — no pending child requests. O(K · log N) where K is bounded by
    // the viewport. Expected result: grows very slowly with N (log factor
    // only).
    for &n in SIZES {
        let (mut owner, root_id, _sliver_id) = build_settled_list(n);
        group.bench_with_input(BenchmarkId::new("settled_frame", n), &n, |b, _| {
            b.iter(|| {
                owner.mark_needs_layout(black_box(root_id));
                owner
                    .layout_pass()
                    .run_layout()
                    .expect("layout must not fail during bench");
            });
        });
    }
    group.finish();
}

criterion_group!(
    benches,
    bench_seek_offset_to_index,
    bench_query_window,
    bench_seek_index_to_offset,
    bench_structural_growth,
    bench_lazy_sliver_query_band,
    bench_lazy_sliver_frame_settled,
);
criterion_main!(benches);
