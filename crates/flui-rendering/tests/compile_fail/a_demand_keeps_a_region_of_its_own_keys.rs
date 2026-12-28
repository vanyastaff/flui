//! A demand of indices keeps a band of indices, not a region of cells.
use flui_foundation::Leaf;
use flui_rendering::context::BoxLayoutContext;
use flui_rendering::lazy::{CellRegion, LazyDemand};
use flui_rendering::parent_data::BoxParentData;

fn lay_out(ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>, demand: &mut LazyDemand<usize>) {
    let pass = ctx.demand_pass(demand);
    ctx.retain(pass, CellRegion::default());
}

fn main() {}
