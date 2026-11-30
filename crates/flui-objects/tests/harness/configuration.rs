//! Rows of the configuration a render object describes itself by: what its `inspect` writes
//! is set by the element that configured it, and a layout changes none of it. What a layout
//! computes beyond the geometry is a fact of the node, written by `inspect_layout`, so a
//! record of the frame's `Configuration` does not blame a layout change on the configuration
//! (ADR-0406 §1).
//!
//! Each row mounts one tree twice, under constraints that differ in every bound, and compares
//! the `Configuration` record of the two frames. A row's tree holds the row's type and what it
//! needs to lay out: a sliver stands in a viewport, a list holds more children than the
//! smaller viewport shows, a parent-data view stands over a parent that reads it.

use flui_foundation::geometry::Size;
use flui_objects::*;
use flui_rendering::constraints::{AxisDirection, BoxConstraints};
use flui_rendering::delegates::SliverGridDelegateWithFixedCrossAxisCount;
use flui_rendering::testing::seam;
use flui_rendering::testing::{RenderTester, TreeNode, box_node, sliver_node};

use super::RENDER_OBJECT_TYPES;

/// The two constraints a row's tree is laid out under: a loose window and a small tight one,
/// so a size, a count of children shown and an overflow can each come out otherwise.
fn constraints() -> [BoxConstraints; 2] {
    [
        BoxConstraints::loose(Size::new(400.0, 300.0)),
        BoxConstraints::tight(Size::new(60.0, 45.0)),
    ]
}

/// A box of a fixed size, for a row that needs a child.
fn leaf() -> TreeNode {
    box_node(RenderColoredBox::red(50.0, 40.0))
}

/// `sliver` as the only sliver of a viewport.
fn in_viewport(sliver: TreeNode) -> TreeNode {
    box_node(RenderViewport::new(AxisDirection::TopToBottom)).child(sliver)
}

/// Each type of `RENDER_OBJECT_TYPES`, with the tree that holds it.
const ROWS: &[(&str, fn() -> TreeNode)] = &[
    ("RenderSizedBox", || box_node(RenderSizedBox::fixed(50.0, 40.0))),
    ("RenderColoredBox", leaf),
    ("RenderPadding", || {
        box_node(RenderPadding::new(flui_foundation::geometry::EdgeInsets::all(4.0))).child(leaf())
    }),
    ("RenderFlex", || {
        box_node(RenderFlex::row()).child(leaf()).child(leaf()).child(leaf())
    }),
    ("RenderSliverGrid", || {
        let count = 12;
        let mut grid = sliver_node(RenderSliverGrid::new(
            SliverGridDelegateWithFixedCrossAxisCount::new(2),
            count,
        ));
        for index in 0..count {
            grid = grid.child(leaf().with_parent_data_seed(
                flui_rendering::testing::ParentDataSeed::SliverMultiBoxAdaptor(
                    flui_rendering::parent_data::SliverMultiBoxAdaptorParentData::new(index),
                ),
            ));
        }
        in_viewport(grid)
    }),
];

/// The `Configuration` records of `tree` mounted and not laid out, laid out under the first
/// constraints, then laid out again under the second.
fn configurations(tree: fn() -> TreeNode) -> [String; 3] {
    let [first, second] = constraints();
    let mut run = RenderTester::mount(tree())
        .with_constraints(first)
        .run_mount();
    let mounted = seam::configuration(run.owner());
    run.relayout();
    let laid_out = seam::configuration(run.owner());
    run.owner_mut().set_root_constraints(Some(second));
    run.relayout();
    [mounted, laid_out, seam::configuration(run.owner())]
}

/// Every render object prints one `Configuration` record before its first layout, after it,
/// and after a layout under other constraints: a value its layout writes is a fact of the node,
/// not a field of its description.
///
/// Fails if a type's `inspect` writes a value its layout computed (a count of children laid
/// out, an overflow, a pending correction), or if a type has no row.
#[test]
fn a_layout_leaves_the_configuration_as_it_was() {
    let mut types = RENDER_OBJECT_TYPES.to_vec();
    types.sort_unstable();
    let mut rows = ROWS.iter().map(|(name, _)| *name).collect::<Vec<&str>>();
    rows.sort_unstable();
    let differing = ROWS
        .iter()
        .filter_map(|(name, tree)| {
            let [mounted, laid_out, relaid] = configurations(*tree);
            (mounted != laid_out || laid_out != relaid)
                .then(|| format!("{name}:\n{mounted}---\n{laid_out}---\n{relaid}"))
        })
        .collect::<Vec<String>>();
    assert!(
        differing.is_empty(),
        "a layout changed what these types describe themselves by:\n{}",
        differing.join("\n")
    );
    assert_eq!(rows, types, "a row for each render object type, and one only");
}
