//! Whether a part of the render tree presents a node of it to assistive technology
//! (`PipelineOwner::presents_to_semantics`).

use std::cell::Cell;
use std::rc::Rc;

use flui_objects::{RenderColoredBox, RenderIndexedStack, RenderOffstage, RenderPadding};
use flui_rendering::layout::Mounted;
use flui_rendering::testing::{Probe, RenderTester, TreeNode, box_node};

use crate::regions_among_children::{Host, mount, read};

/// `child` in a node of its own at `label`.
fn around(label: &'static str, child: TreeNode) -> TreeNode {
    box_node(Mounted::new(RenderPadding::all(1.0)))
        .label(label)
        .child(child)
}

fn leaf(label: &'static str) -> TreeNode {
    box_node(RenderColoredBox::red(10.0, 10.0)).label(label)
}

/// A node is presented where nothing up to the one it is asked within leaves its subtree out and
/// each shows the child it is under; what is above that one is not asked, and what the node says of
/// its own subtree is of its children. The answer is the same
/// with semantics on and off.
#[test]
fn a_node_is_presented_by_what_stands_between_it_and_the_one_it_is_asked_within() {
    let tree = || {
        around(
            "page",
            box_node(Mounted::new(RenderOffstage::hidden()))
                .label("offstage")
                .child(around(
                    "content",
                    box_node(Mounted::new(RenderIndexedStack::new().with_index(Some(1))))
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
        ("offstage", "offstage", true),
        ("offstage", "page", true),
        ("content", "offstage", false),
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

/// A node that leaves its subtree out, and one whose paint panicked, keep the walk from their
/// children alone: the node is presented as it is read, with its own regions, and its children are
/// not.
#[test]
fn a_node_that_presents_no_child_is_presented_itself() {
    let host = |excludes_subtree, paint_panics| Host {
        among: vec![(1, "among")],
        excludes_subtree,
        paint_panics,
        ..Host::default()
    };
    let check = |run: &flui_rendering::testing::FrameRun, name: &str, shows_children: bool| {
        let presents = |id, within| {
            run.owner()
                .presents_to_semantics(run.id(id), run.id(within))
        };
        let labels = read(run);
        let is_read = |label: &str| labels.iter().any(|read| read == label);
        assert!(is_read("among"), "{name}: the walk reads the host");
        assert!(presents("host", "host"), "{name}: the host");
        assert_eq!(is_read("c0"), shows_children, "{name}: premise");
        assert_eq!(presents("c0", "host"), shows_children, "{name}: its child");
        assert!(presents("c0", "c0"), "{name}: the child within itself");
    };
    check(
        &mount(host(true, Rc::default())),
        "a subtree left out",
        false,
    );

    let paint_panics = Rc::new(Cell::new(false));
    let mut run = mount(host(false, Rc::clone(&paint_panics)));
    check(&run, "painted", true);
    paint_panics.set(true);
    let id = run.id("host");
    run.owner_mut().mark_needs_paint(id);
    run.try_pump()
        .expect("a paint panic is contained in its node");
    check(&run, "a poisoned paint", false);
}
