//! A pass is one statement: once the context retains it with its region, it takes no key.
use flui_foundation::Leaf;
use flui_rendering::context::BoxLayoutContext;
use flui_rendering::lazy::{IndexBand, LazyDemand};
use flui_rendering::parent_data::BoxParentData;

fn lay_out(ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>, demand: &mut LazyDemand<usize>) {
    let mut pass = ctx.demand_pass(demand);
    ctx.retain(pass, IndexBand::new(0..1));
    pass.want(0);
}

fn main() {}
