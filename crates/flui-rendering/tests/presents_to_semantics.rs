//! Whether a part of the render tree presents a node of it to assistive technology
//! (`PipelineOwner::presents_to_semantics`).

use flui_objects::{RenderColoredBox, RenderIndexedStack, RenderOffstage, RenderPadding};
use flui_rendering::testing::{Probe, RenderTester, TreeNode, box_node};

/// `child` in a node of its own at `label`.
fn around(label: &'static str, child: TreeNode) -> TreeNode {
    box_node(RenderPadding::all(1.0)).label(label).child(child)
}

fn leaf(label: &'static str) -> TreeNode {
    box_node(RenderColoredBox::red(10.0, 10.0)).label(label)
}

/// A node is presented where nothing up to the one it is asked within leaves its subtree out and
/// each shows the child it is under; what is above that one is not asked. The answer is the same
/// with semantics on and off.
#[test]
fn a_node_is_presented_by_what_stands_between_it_and_the_one_it_is_asked_within() {
    let tree = || {
        around(
            "page",
            box_node(RenderOffstage::hidden())
                .label("offstage")
                .child(around(
                    "content",
                    box_node(RenderIndexedStack::new().with_index(Some(1)))
                        .label("stack")
                        .child(around("other tab", leaf("hidden")))
                        .child(around("tab", leaf("shown"))),
                )),
        )
    };
    let rows = [
        ("shown", "content", true),
        ("shown", "shown", true),
        ("hidden", "other tab", true),
        ("hidden", "stack", false),
        ("hidden", "content", false),
        ("shown", "offstage", false),
        ("shown", "page", false),
        ("content", "shown", false),
        ("shown", "other tab", false),
    ];
    let check = |run: &flui_rendering::testing::FrameRun, name: &str| {
        for (id, within, expected) in rows {
            assert_eq!(
                run.owner()
                    .presents_to_semantics(run.id(id), run.id(within)),
                expected,
                "{name}: {id} within {within}"
            );
        }
    };
    check(&RenderTester::mount(tree()).run_frame(), "off");
    let observed = RenderTester::mount(tree())
        .with_semantics_enabled()
        .run_frame();
    check(&observed, "on");
}
