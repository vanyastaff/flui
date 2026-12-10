//! Process-isolated allocator witness for the baseline reads a layout walk
//! records across relayout boundaries (ADR-0433 §2).

use flui_foundation::geometry::{Offset, Size};
use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};
use flui_foundation::{Leaf, Variable};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::context::BoxLayoutContext;
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::pipeline::PipelineOwner;
use flui_rendering::traits::{RenderBox, TextBaseline};
use flui_rendering::{RenderResult, RenderUpdateImpact};

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

/// The side of each cell.
const SIDE: f64 = 20.0;

/// Where each cell reports its alphabetic baseline, from its top.
const LINE: f64 = 15.0;

/// The cells a row holds: past the inline and first growth steps of any list
/// a walk could collect its reads into.
const CELLS: usize = 256;

/// Relayouts run before the counted ones, so every table the walk reuses has
/// reached its size.
const WARM_RELAYOUTS: usize = 4;

/// The relayouts counted.
const COUNTED_RELAYOUTS: usize = 8;

/// Lays out its cells side by side, each tight at `SIDE`, so each cell is a
/// relayout boundary, and with `reads` reads each cell's baseline across it.
#[derive(Debug)]
struct CellRow {
    reads: bool,
}

impl flui_foundation::inspect::Inspect for CellRow {
    fn kind(&self) -> &'static str {
        "CellRow"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for CellRow {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> RenderResult<Size> {
        let cell = BoxConstraints::tight(Size::new(SIDE, SIDE));
        let mut left = 0.0;
        for index in 0..ctx.child_count() {
            ctx.layout_child(index, cell)?;
            let top = if self.reads {
                let line = ctx
                    .child_distance_to_actual_baseline(index, TextBaseline::Alphabetic)?
                    .unwrap_or(SIDE);
                LINE - line
            } else {
                0.0
            };
            ctx.position_child(index, Offset::new(left, top));
            left += SIDE;
        }
        Ok(ctx.constraints().biggest())
    }
}

/// A cell that fills its constraints and reports its baseline at `LINE`.
#[derive(Debug)]
struct Cell;

impl flui_foundation::inspect::Inspect for Cell {
    fn kind(&self) -> &'static str {
        "Cell"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for Cell {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        Ok(ctx.constraints().biggest())
    }

    fn compute_distance_to_actual_baseline(
        &self,
        baseline: TextBaseline,
    ) -> RenderResult<Option<f64>> {
        Ok((baseline == TextBaseline::Alphabetic).then_some(LINE))
    }
}

/// What [`COUNTED_RELAYOUTS`] relayouts of a row of [`CELLS`] cells ask of
/// the heap once warm, the row reading each cell's baseline when `reads`
/// says.
fn relayout_heap(reads: bool) -> HeapCounts {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let row = owner.set_root_render_object(Box::new(CellRow { reads }));
    for _ in 0..CELLS {
        owner
            .insert_child_render_object(row, Box::new(Cell))
            .expect("BUG: the row is live");
    }
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(
        SIDE * CELLS as f64,
        SIDE,
    ))));
    let relayout = |owner: &mut PipelineOwner| {
        let applied = owner.update_render_object::<CellRow>(row, |_| RenderUpdateImpact::LAYOUT);
        assert!(applied.is_some(), "BUG: the row is live");
        owner
            .layout_pass()
            .run_layout()
            .expect("BUG: the row lays out");
    };
    owner
        .layout_pass()
        .run_layout()
        .expect("BUG: the row lays out");
    for _ in 0..WARM_RELAYOUTS {
        relayout(&mut owner);
    }
    let (heap, ()) = HeapCounts::during(|| {
        for _ in 0..COUNTED_RELAYOUTS {
            relayout(&mut owner);
        }
    });
    heap
}

/// A warm relayout of a row that reads the baseline of each of its cells,
/// relayout boundaries all, asks the heap for no more than the same relayout
/// of a row that reads none: each read updates the record its cell already
/// holds, and the walk collects no list of its reads.
#[test]
fn a_warm_relayout_records_its_baseline_reads_without_allocating() {
    let without_reads = relayout_heap(false);
    let with_reads = relayout_heap(true);
    assert_eq!(
        with_reads.allocations, without_reads.allocations,
        "{COUNTED_RELAYOUTS} relayouts reading {CELLS} baselines across relayout boundaries \
         allocate {} times, a row that reads none {} times",
        with_reads.allocations, without_reads.allocations
    );
    assert_eq!(
        with_reads.allocated_bytes, without_reads.allocated_bytes,
        "the reads of {COUNTED_RELAYOUTS} relayouts ask the heap for bytes"
    );
}
