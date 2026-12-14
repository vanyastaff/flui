//! Process-isolated allocator witness for the parents a batch of child-list
//! edits marks: what a batch asks of the heap does not grow with the tree.

use flui_foundation::geometry::Size;
use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};
use flui_foundation::{Leaf, RenderId, Variable};
use flui_rendering::RenderResult;
use flui_rendering::context::BoxLayoutContext;
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::pipeline::PipelineOwner;
use flui_rendering::traits::RenderBox;

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

/// Batches run before the counted ones, so every table a batch reuses has
/// reached its size.
const WARM_BATCHES: usize = 4;

/// The batches counted.
const COUNTED_BATCHES: usize = 16;

/// Holds any number of children; never laid out here.
#[derive(Debug)]
struct Holder;

impl flui_foundation::inspect::Inspect for Holder {
    fn kind(&self) -> &'static str {
        "Holder"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for Holder {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> RenderResult<Size> {
        Ok(ctx.constraints().biggest())
    }
}

/// A leaf; never laid out here.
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
}

/// What [`COUNTED_BATCHES`] batches ask of the heap once warm, each batch
/// swapping the two children of a holder added after `cells` other nodes, so
/// the holder's slot sits past theirs.
fn batch_heap(cells: usize) -> HeapCounts {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let root = owner.set_root_render_object(Box::new(Holder));
    for _ in 0..cells {
        owner
            .insert_child_render_object(root, Box::new(Cell))
            .expect("BUG: the root is live");
    }
    let holder = owner
        .insert_child_render_object(root, Box::new(Holder))
        .expect("BUG: the root is live");
    let pair: [RenderId; 2] = std::array::from_fn(|_| {
        owner
            .insert_child_render_object(holder, Box::new(Cell))
            .expect("BUG: the holder is live")
    });
    let swap = |owner: &mut PipelineOwner| {
        let order = owner.render_tree().children(holder).to_vec();
        let reversed = [order[1], order[0]];
        let changed = owner.edit_render_children(|edit| edit.set_children(holder, &reversed));
        assert!(
            changed,
            "swapping the holder's two children changes its list"
        );
    };
    assert_eq!(owner.render_tree().children(holder), pair);
    for _ in 0..WARM_BATCHES {
        swap(&mut owner);
    }
    let (heap, ()) = HeapCounts::during(|| {
        for _ in 0..COUNTED_BATCHES {
            swap(&mut owner);
        }
    });
    heap
}

/// A warm batch that changes one parent's child list asks the heap for the
/// same whether a few nodes or many came before that parent: what the batch
/// marks is the parents it changed, not a table as long as the tree.
#[test]
fn a_warm_child_edit_batch_asks_the_heap_for_no_more_on_a_larger_tree() {
    assert!(
        CountingAllocator::is_installed(),
        "this target counts through its own global allocator"
    );
    let small = batch_heap(16);
    let large = batch_heap(16_384);
    assert_eq!(
        large.allocated_bytes, small.allocated_bytes,
        "{COUNTED_BATCHES} batches past 16,384 nodes ask the heap for {} bytes, past 16 for {}",
        large.allocated_bytes, small.allocated_bytes
    );
    assert_eq!(
        large.allocations, small.allocations,
        "{COUNTED_BATCHES} batches allocate {} times past 16,384 nodes and {} times past 16",
        large.allocations, small.allocations
    );
}
