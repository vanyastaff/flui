//! What a semantics assembly pass costs, as a function of render-tree size.
//!
//! The question: how long `run_semantics` takes end to end (the walk, the arena update and the
//! flush it drives) when one leaf is marked, over pages of 7, 113 and 560 labeled branches of
//! eight leaves each, and when the root is marked, which has every subtree looked up and none walked.
//!
//! The companion to flui-semantics' `publish_cost` bench, one layer up: that one measures the
//! owner's flush (translate, diff, publish).
//!
//! # Scenarios
//!
//! - **one_mark**: a single leaf marked, the shape of a checkbox toggling. Its branch is
//!   described again.
//! - **root_mark**: the root marked. Its other branches are kept, so this is what keeping one costs.

// Bench binary: criterion's generated main has no docs (house precedent:
// the flui-view and flui-testing benches carry the same allow).

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use flui_foundation::geometry::{Offset, Size};
use flui_foundation::{RenderId, Variable};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::{
    BoxLayoutContext, PipelineOwner, RenderResult, parent_data::BoxParentData, traits::RenderBox,
};
use flui_semantics::SemanticsConfiguration;

const LEAVES: usize = 8;
const LEAF_HEIGHT: f64 = 10.0;

/// A labeled strip over a column of others.
#[derive(Debug)]
struct Labeled {
    label: &'static str,
    boundary: bool,
    height: f64,
}

impl flui_foundation::inspect::Inspect for Labeled {
    fn kind(&self) -> &'static str {
        "Labeled"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for Labeled {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> RenderResult<Size> {
        let width = ctx.constraints().max_width;
        let mut top = 0.0;
        for index in 0..ctx.child_count() {
            let child = ctx.layout_child(index, BoxConstraints::tight_for(Some(width), None))?;
            ctx.position_child(index, Offset::new(0.0, top));
            top += child.height;
        }
        Ok(ctx.constraints().constrain(Size::new(width, self.height)))
    }

    fn describe_semantics_configuration(&self, config: &mut SemanticsConfiguration) {
        config.set_semantics_boundary(self.boundary);
        config.set_label(self.label);
    }
}

/// A page of `branches` labeled branches, laid out, with semantics collected once, and one of its
/// leaves.
fn settled_owner(branches: usize) -> (PipelineOwner, RenderId) {
    let branch_height = LEAF_HEIGHT * LEAVES as f64;
    let height = branch_height * branches as f64;
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let root = owner.set_root_render_object(Box::new(Labeled {
        label: "root",
        boundary: false,
        height,
    }));
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(100.0, height))));
    let mut a_leaf = None;
    for _ in 0..branches {
        let branch = owner
            .insert_child_render_object(
                root,
                Box::new(Labeled {
                    label: "branch",
                    boundary: true,
                    height: branch_height,
                }),
            )
            .expect("branch inserted");
        for _ in 0..LEAVES {
            let leaf = owner
                .insert_child_render_object(
                    branch,
                    Box::new(Labeled {
                        label: "leaf",
                        boundary: true,
                        height: LEAF_HEIGHT,
                    }),
                )
                .expect("leaf inserted");
            a_leaf = Some(leaf);
        }
    }
    owner.set_semantics_enabled(true);
    owner.layout_pass().run_layout().expect("the page lays out");
    pass(&mut owner);
    let nodes = owner
        .semantics_owner()
        .expect("semantics is on")
        .tree()
        .len();
    assert_eq!(
        nodes,
        1 + branches * (1 + LEAVES),
        "BUG: the bench measures a page none of whose nodes is missing"
    );
    (owner, a_leaf.expect("at least one branch"))
}

/// Drives one full semantics pass.
fn pass(owner: &mut PipelineOwner) {
    owner
        .layout_pass()
        .into_compositing()
        .into_paint()
        .into_semantics()
        .run_semantics()
        .expect("semantics pass");
}

fn assembly_cost(c: &mut Criterion) {
    let mut group = c.benchmark_group("semantics_assembly");
    for branches in [7_usize, 113, 560] {
        let (mut owner, leaf) = settled_owner(branches);
        let root = owner.root_id().expect("tree is rooted");
        for (scenario, marked) in [("one_mark", leaf), ("root_mark", root)] {
            group.bench_function(BenchmarkId::new(scenario, branches), |b| {
                b.iter(|| {
                    owner.mark_needs_semantics(marked);
                    pass(&mut owner);
                });
            });
        }
    }
    group.finish();
}

criterion_group!(benches, assembly_cost);
criterion_main!(benches);
