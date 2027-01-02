//! Process-isolated allocator witness for edits of the render tree. For a batch of child-list
//! edits, what the parents it marks ask of the heap does not grow with the tree; a removal asks
//! for nothing once warm.

use flui_foundation::geometry::Size;
use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};
use flui_foundation::{Leaf, RenderId, Variable};
use flui_rendering::RenderResult;
use flui_rendering::context::BoxLayoutContext;
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_rendering::testing::raw_tree;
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

/// How each counted swap is made.
#[derive(Clone, Copy, Debug)]
enum Swap {
    /// Through [`PipelineOwner::edit_render_children`], which marks the
    /// holder once the batch ends.
    Batch,
    /// Through the raw tree, which makes the same edit and marks nothing.
    Unmarked,
}

/// What [`COUNTED_BATCHES`] batches ask of the heap once warm, each batch
/// swapping the two children of a holder added after `cells` other nodes, so
/// the holder's slot sits past theirs.
fn batch_heap(cells: usize) -> HeapCounts {
    swap_heap(cells, Swap::Batch)
}

/// What [`COUNTED_BATCHES`] swaps of the holder's two children ask of the
/// heap once warm, made as `how` says, past `cells` other nodes.
fn swap_heap(cells: usize, how: Swap) -> HeapCounts {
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
        let changed = match how {
            Swap::Batch => owner.edit_render_children(|edit| edit.set_children(holder, &reversed)),
            Swap::Unmarked => raw_tree::set_children(owner, holder, &reversed).changed,
        };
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

/// Once warm, a batch asks the heap for no more than the edit it makes: the
/// room it records its parents in is the room the batch before it left.
#[test]
fn a_warm_child_edit_batch_asks_the_heap_for_no_more_than_its_edit() {
    let batch = swap_heap(16, Swap::Batch);
    let unmarked = swap_heap(16, Swap::Unmarked);
    assert_eq!(
        (batch.allocations, batch.allocated_bytes),
        (unmarked.allocations, unmarked.allocated_bytes),
        "{COUNTED_BATCHES} batches against the same swaps made unmarked: (allocations, bytes)"
    );
}

/// Once warm, removing a subtree asks the heap for nothing, whether through
/// the owner or through the shared cell: the ids it collects and the nodes it
/// takes out go into the room the removal before it left, and so do the nodes that wait
/// to be freed.
#[test]
fn a_warm_subtree_removal_asks_the_heap_for_nothing() {
    let through_owner: fn(&PipelineCell, RenderId) -> usize =
        |pipeline, row| pipeline.with_mut(|owner| owner.remove_render_object(row));
    let through_cell: fn(&PipelineCell, RenderId) -> usize = |pipeline, row| {
        let removed = pipeline.remove_render_object(row);
        let freed = pipeline.free_retired(std::num::NonZeroUsize::MAX, &mut |_, _| {
            unreachable!("no destructor here panics")
        });
        assert_eq!(freed, removed);
        removed
    };
    for (name, remove) in [("owner", through_owner), ("cell", through_cell)] {
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let root = owner.set_root_render_object(Box::new(Holder));
        let mut rows: Vec<RenderId> = (0..WARM_BATCHES + COUNTED_BATCHES)
            .map(|_| {
                let row = owner
                    .insert_child_render_object(root, Box::new(Holder))
                    .expect("BUG: the root is live");
                for _ in 0..8 {
                    owner
                        .insert_child_render_object(row, Box::new(Cell))
                        .expect("BUG: the row is live");
                }
                row
            })
            .collect();
        let pipeline = PipelineCell::new(owner);

        for row in rows.split_off(COUNTED_BATCHES) {
            assert_eq!(remove(&pipeline, row), 9);
        }
        let (heap, ()) = HeapCounts::during(|| {
            for &row in &rows {
                assert_eq!(remove(&pipeline, row), 9);
            }
        });
        assert_eq!(
            (heap.allocations, heap.allocated_bytes),
            (0, 0),
            "{COUNTED_BATCHES} removals through the {name}: (allocations, bytes)"
        );
    }
}

/// Once warm, `set_children` asks the heap for nothing both for small inline
/// child lists (`<= 16`) and for larger sliding sliver windows (`> 16`): it
/// reuses the node's own `SmallVec` storage and the tree's membership scratch.
#[test]
fn a_warm_set_children_asks_the_heap_for_nothing() {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let root = owner.set_root_render_object(Box::new(Holder));
    let small_holder = owner
        .insert_child_render_object(root, Box::new(Holder))
        .expect("BUG: the root is live");
    let pair: [RenderId; 2] = std::array::from_fn(|_| {
        owner
            .insert_child_render_object(small_holder, Box::new(Cell))
            .expect("BUG: the holder is live")
    });
    let reversed = [pair[1], pair[0]];

    let large_holder = owner
        .insert_child_render_object(root, Box::new(Holder))
        .expect("BUG: the root is live");
    let pool: [RenderId; 28] = std::array::from_fn(|_| {
        owner
            .insert_child_render_object(large_holder, Box::new(Cell))
            .expect("BUG: the holder is live")
    });

    for step in 0..WARM_BATCHES {
        let s = if step % 2 == 0 { &reversed } else { &pair };
        let window = &pool[step % 4..step % 4 + 24];
        owner.edit_render_children(|edit| {
            let _ = edit.set_children(small_holder, s);
            let _ = edit.set_children(large_holder, window);
        });
    }

    let (heap, ()) = HeapCounts::during(|| {
        for step in 0..COUNTED_BATCHES {
            let s = if step % 2 == 0 { &reversed } else { &pair };
            let window = &pool[step % 4..step % 4 + 24];
            owner.edit_render_children(|edit| {
                assert!(edit.set_children(small_holder, s));
                assert!(edit.set_children(large_holder, window));
            });
        }
    });
    assert_eq!(
        (heap.allocations, heap.allocated_bytes),
        (0, 0),
        "{COUNTED_BATCHES} warm set_children batches (2-child + 24-child sliding window): (allocations, bytes)"
    );
}
