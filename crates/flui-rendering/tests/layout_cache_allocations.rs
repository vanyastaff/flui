//! Process-isolated allocator witness for a layout walk that meets a clean
//! node under the constraints it was laid out with: what the walk asks of
//! the heap for that node does not grow with the node's children.

use flui_foundation::geometry::{Offset, Size};
use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};
use flui_foundation::{Leaf, RenderId, Variable};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::context::BoxLayoutContext;
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::pipeline::PipelineOwner;
use flui_rendering::traits::RenderBox;
use flui_rendering::{RenderResult, RenderUpdateImpact};

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

/// The side of the window and of each cell.
const SIDE: f64 = 400.0;

/// Relayouts run before the counted ones, so every table the walk reuses has
/// reached its size.
const WARM_RELAYOUTS: usize = 4;

/// The relayouts counted.
const COUNTED_RELAYOUTS: usize = 8;

/// Lays its children out one under the other, each under loose constraints,
/// so none is a relayout boundary and a mark on one climbs to this node.
#[derive(Debug)]
struct Pile;

impl flui_foundation::inspect::Inspect for Pile {
    fn kind(&self) -> &'static str {
        "Pile"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for Pile {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> RenderResult<Size> {
        let loose = ctx.constraints().loosen();
        let mut top = 0.0;
        for index in 0..ctx.child_count() {
            let size = ctx.layout_child(index, loose)?;
            ctx.position_child(index, Offset::new(0.0, top));
            top += size.height;
        }
        Ok(ctx.constraints().constrain(Size::new(SIDE, top)))
    }
}

/// A leaf of a fixed size.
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
        Ok(ctx.constraints().constrain(Size::new(SIDE, 1.0)))
    }
}

/// What [`COUNTED_RELAYOUTS`] relayouts ask of the heap once warm. The root
/// holds a cell marked for layout before each relayout and a pile of `cells`
/// clean cells, which each relayout meets under the constraints it was laid
/// out with.
fn relayout_heap(cells: usize) -> HeapCounts {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let root = owner.set_root_render_object(Box::new(Pile));
    let marked: RenderId = owner
        .insert_child_render_object(root, Box::new(Cell))
        .expect("BUG: the root is live");
    let pile = owner
        .insert_child_render_object(root, Box::new(Pile))
        .expect("BUG: the root is live");
    for _ in 0..cells {
        owner
            .insert_child_render_object(pile, Box::new(Cell))
            .expect("BUG: the pile is live");
    }
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(SIDE, SIDE))));
    owner
        .layout_pass()
        .run_layout()
        .expect("BUG: the tree lays out");
    let relayout = |owner: &mut PipelineOwner| {
        let applied = owner.update_render_object::<Cell>(marked, |_| RenderUpdateImpact::LAYOUT);
        assert!(applied.is_some(), "BUG: the marked cell is live");
        owner
            .layout_pass()
            .run_layout()
            .expect("BUG: the tree lays out");
    };
    for _ in 0..WARM_RELAYOUTS {
        relayout(&mut owner);
    }
    let pile_node = owner
        .render_tree()
        .get(pile)
        .expect("BUG: the pile is live");
    assert!(
        !pile_node.needs_layout(),
        "the pile is clean, so each relayout meets it as a cache hit"
    );
    let (heap, ()) = HeapCounts::during(|| {
        for _ in 0..COUNTED_RELAYOUTS {
            relayout(&mut owner);
        }
    });
    heap
}

/// A relayout that meets a clean node under its own constraints serves the
/// node's size and asks the heap for no more however many children it has:
/// the walk does not copy a child list it will not lay out.
#[test]
fn a_layout_cache_hit_asks_the_heap_for_no_more_with_more_children() {
    assert!(
        CountingAllocator::is_installed(),
        "this target counts through its own global allocator"
    );
    let few = relayout_heap(16);
    let many = relayout_heap(4_096);
    assert_eq!(
        (many.allocations, many.allocated_bytes),
        (few.allocations, few.allocated_bytes),
        "{COUNTED_RELAYOUTS} relayouts meeting a clean pile of 4 096 cells against one of 16: \
         (allocations, bytes)"
    );
}
