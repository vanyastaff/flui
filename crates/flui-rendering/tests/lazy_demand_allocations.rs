//! Process-isolated allocator witness for a lazy object's demand: once its buffers have reached
//! the size of its window, a layout pass that names keys, and the host's read of them, ask the
//! heap for nothing.

use flui_foundation::geometry::Size;
use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};
use flui_foundation::{Leaf, RenderId};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::context::BoxLayoutContext;
use flui_rendering::lazy::{IndexBand, LazyDemand};
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::pipeline::PipelineOwner;
use flui_rendering::traits::RenderBox;
use flui_rendering::{RenderResult, RenderUpdateImpact};

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

/// The keys one pass names.
const WINDOW: usize = 200;

/// Passes run before the counted ones, so every buffer has reached its size.
const WARM_PASSES: usize = 4;

/// The passes counted.
const COUNTED_PASSES: usize = 16;

/// Asks for the window at `first`, last key first, so that each pass sorts what it named.
#[derive(Debug)]
struct Window {
    demand: LazyDemand<usize>,
    first: usize,
}

impl flui_foundation::inspect::Inspect for Window {
    fn kind(&self) -> &'static str {
        "Window"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for Window {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        let window = self.first..self.first + WINDOW;
        let mut pass = ctx.demand_pass(&mut self.demand);
        for index in window.clone().rev() {
            let _asked = pass.want(index);
        }
        ctx.retain(pass, IndexBand::new(window));
        Ok(ctx.constraints().smallest())
    }
}

/// What [`COUNTED_PASSES`] passes of a window that moves by `step`, each read by the host, ask
/// of the heap; the host declines every tenth key of a window when `declines`.
fn heap_of_passes(step: usize, declines: bool) -> HeapCounts {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let root: RenderId = owner.set_root_render_object(Box::new(Window {
        demand: LazyDemand::new(),
        first: 0,
    }));
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(10.0, 10.0))));
    let mut wanted = Vec::new();
    let mut declined = Vec::new();
    let mut hosts = Vec::new();
    let mut pass = |owner: &mut PipelineOwner| {
        owner
            .layout_pass()
            .run_layout()
            .expect("BUG: the window lays out");
        owner.copy_pending_lazy_hosts(&mut hosts);
        assert_eq!(hosts, [root]);
        owner.settle_lazy_host(root);
        let _layout = owner
            .update_render_object::<Window>(root, |window| {
                let region = window.demand.take(&mut wanted);
                assert!(region.is_some() && !wanted.is_empty());
                if declines {
                    declined.clear();
                    declined.extend(wanted.iter().copied().filter(|key| key % 10 == 0));
                    window.demand.decline(&declined);
                }
                window.first += step;
                RenderUpdateImpact::LAYOUT
            })
            .expect("BUG: the window is live");
    };
    for _ in 0..WARM_PASSES {
        pass(&mut owner);
    }
    let (heap, ()) = HeapCounts::during(|| {
        for _ in 0..COUNTED_PASSES {
            pass(&mut owner);
        }
    });
    heap
}

#[test]
fn a_demand_pass_records_keys_without_the_heap() {
    for (step, declines) in [(0, false), (7, false), (0, true), (7, true)] {
        let heap = heap_of_passes(step, declines);
        assert_eq!(
            (heap.allocations, heap.reallocations),
            (0, 0),
            "a window moving by {step}, declining: {declines}"
        );
    }
}
