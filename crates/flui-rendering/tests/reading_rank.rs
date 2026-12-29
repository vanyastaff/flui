//! The reading order of siblings (ADR-0575): their ranks, then their declaration, the same in the
//! published tree and in [`PipelineOwner::reading_place`].

use flui_foundation::ReadingPlace;
use flui_foundation::geometry::{Point, Rect, Size};
use flui_rendering::testing::{
    FrameRun, Probe, RenderTester, TreeNode, box_node, edit_render_object,
};
use flui_semantics::{SemanticsConfiguration, SemanticsRegion, SemanticsRegionKey};

use crate::kept_semantics::{edit_container, labels, leaf, mark, page, walked};
use crate::regions_among_children::{Host, mount_ranked, read};
use crate::semantics_assembly::{SemanticsContainer, SemanticsLeaf, constraints, labelled};

fn ranked(label: &'static str, rank: i32) -> TreeNode {
    box_node(SemanticsLeaf {
        reading_rank: rank,
        ..SemanticsLeaf::new(10.0).with_boundary().with_label(label)
    })
    .label(label)
}

/// A node that says nothing of itself, over `children`.
fn wrapper(children: impl IntoIterator<Item = TreeNode>) -> TreeNode {
    children
        .into_iter()
        .fold(box_node(SemanticsContainer::default()), TreeNode::child)
}

fn set_rank(run: &mut FrameRun, name: &'static str, rank: i32) {
    let id = run.id(name);
    edit_render_object::<SemanticsLeaf, _>(run.owner_mut(), id, |leaf| leaf.reading_rank = rank);
    run.owner_mut().mark_needs_semantics(id);
    run.pump();
}

/// Fails against a walk that publishes siblings as they are declared, and against one that lets a
/// rank reach past the parent.
#[test]
fn siblings_are_read_by_rank_and_then_as_declared() {
    let run = page([
        leaf("a"),
        ranked("last", 1),
        leaf("b"),
        wrapper([leaf("c"), ranked("first in its wrapper", -7)]),
        ranked("first", -1),
        ranked("also last", 1),
    ]);
    assert_eq!(
        labels(&run),
        [
            "first",
            "a",
            "b",
            "first in its wrapper",
            "c",
            "last",
            "also last"
        ]
    );
}

/// The merged label of a node follows the order its parts are read in.
#[test]
fn parts_a_node_absorbs_are_read_by_rank() {
    let part = |label, rank| {
        box_node(SemanticsLeaf {
            reading_rank: rank,
            ..SemanticsLeaf::new(10.0).with_label(label)
        })
    };
    let merged = box_node(SemanticsContainer {
        merging_descendants: true,
        boundary: true,
        ..Default::default()
    })
    .child(part("second", 0))
    .child(part("first", -1));
    let run = page([merged]);
    let [read] = labels(&run).try_into().expect("one merged node");
    let place = |word| read.find(word).expect("both parts are merged");
    assert!(place("first") < place("second"), "{read}");
}

/// The parent's own regions stay after its children, whatever rank these have, and a node that
/// blocks what is before it still blocks it by the order of presentation.
#[test]
fn ranks_leave_regions_and_barriers_where_they_are() {
    let region = SemanticsRegion::new(
        SemanticsRegionKey(1),
        Rect::from_origin_size(Point::ZERO, Size::new(8.0, 6.0)),
        labelled("foreground"),
    );
    let run = page([box_node(SemanticsContainer {
        regions: vec![region],
        ..Default::default()
    })
    .child(leaf("child"))
    .child(ranked("late", 9))
    .child(ranked("early", -1))]);
    assert_eq!(labels(&run), ["early", "child", "late", "foreground"]);

    let mut barrier = SemanticsConfiguration::new();
    barrier.set_label("dialog");
    barrier.set_blocks_previous_siblings(true);
    let run = page([
        ranked("covered", -1),
        ranked("covered too", 1),
        box_node(SemanticsLeaf {
            configuration: Some(barrier),
            ..SemanticsLeaf::new(10.0).with_boundary()
        }),
        leaf("after"),
        ranked("early", -1),
    ]);
    assert_eq!(labels(&run), ["early", "dialog", "after"]);
}

/// A rank is no reason to walk a child again, and a change of it is one to walk its parent.
///
/// Fails against a record of a subtree that does not hold its rank: the change publishes nothing.
#[test]
fn a_ranked_child_is_kept_until_its_rank_changes() {
    let mut run = page([
        box_node(SemanticsContainer::default().with_boundary())
            .label("holder")
            .child(leaf("a"))
            .child(ranked("b", -1)),
        leaf("beside"),
    ]);
    assert_eq!(labels(&run), ["b", "a", "beside"]);
    mark(&mut run, "holder");
    run.pump();
    assert_eq!(
        walked(&run),
        (2, 2),
        "the holder is walked, its children kept"
    );
    assert_eq!(labels(&run), ["b", "a", "beside"]);

    set_rank(&mut run, "b", 1);
    assert_eq!(labels(&run), ["a", "b", "beside"]);
    set_rank(&mut run, "b", -1);
    assert_eq!(labels(&run), ["b", "a", "beside"]);
    edit_container(&mut run, "holder", |holder| holder.boundary = false);
    run.pump();
    assert_eq!(labels(&run), ["b", "a", "beside"]);
}

/// `reading_place` puts the nodes in the order the published tree has them, and it does with
/// semantics off, when there is no such tree.
///
/// Fails against a place that leaves a rank out, or that counts it above the parent.
#[test]
fn a_place_orders_the_nodes_as_the_published_tree_does() {
    let tree = || {
        [
            leaf("a"),
            ranked("late", 2),
            wrapper([wrapper([leaf("b"), ranked("c", -3)]), leaf("d")]),
            box_node(SemanticsContainer {
                configuration: Some(labelled("holder")),
                boundary: true,
                ..Default::default()
            })
            .label("holder")
            .child(leaf("e"))
            .child(ranked("f", -1)),
            ranked("early", -1),
        ]
    };
    let names = ["a", "late", "b", "c", "d", "holder", "e", "f", "early"];
    let placed = |run: &FrameRun| {
        let mut placed: Vec<(ReadingPlace, &str)> = names
            .iter()
            .map(|&name| {
                let place = run.owner().reading_place(run.id(name));
                (place.expect("it hangs from the root"), name)
            })
            .collect();
        placed.sort();
        placed.into_iter().map(|(_, name)| name).collect::<Vec<_>>()
    };
    let published = page(tree());
    assert_eq!(placed(&published), labels(&published));

    let root = box_node(SemanticsContainer::default().with_boundary());
    let silent = RenderTester::mount(tree().into_iter().fold(root, TreeNode::child))
        .with_constraints(constraints())
        .run_frame();
    assert!(
        silent.owner().semantics_owner().is_none(),
        "semantics are off"
    );
    assert_eq!(placed(&silent), placed(&published));
}

/// What a host draws among its children has rank 0 at the place it names, after the last child too,
/// and one that blocks what is before it takes the ranks of what it blocks with it.
///
/// Fails against content that stands with the rank of the child before it, and against starts of
/// ranks that outlive the list they point into.
#[test]
fn content_among_ranked_children_is_read_where_it_stands() {
    type Case = (
        [i32; 3],
        Vec<(usize, &'static str)>,
        Option<&'static str>,
        Vec<&'static str>,
    );
    let cases: [Case; 4] = [
        (
            [1, 0, 0],
            vec![(1, "x")],
            None,
            vec!["before", "x", "c1", "c2", "c0", "after"],
        ),
        (
            [0, 0, 1],
            vec![(3, "end")],
            None,
            vec!["before", "c0", "c1", "end", "c2", "after"],
        ),
        (
            [1, 0, -1],
            vec![(1, "bar")],
            Some("bar"),
            vec!["c2", "bar", "c1", "after"],
        ),
        (
            [1, 1, 1],
            vec![(3, "bar")],
            Some("bar"),
            vec!["bar", "after"],
        ),
    ];
    for (ranks, among, bar, expected) in cases {
        let host = Host {
            among,
            bar,
            ..Host::default()
        };
        assert_eq!(read(&mount_ranked(host, ranks)), expected, "{ranks:?}");
    }
}
