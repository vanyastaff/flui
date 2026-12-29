//! What a semantics pass keeps of the last tree without walking it, and what makes it walk
//! (ADR-0483 §2): a case for each condition.
//!
//! Every pass here that keeps a subtree is also compared with a walk of the whole tree, which
//! the testing build does after each one, so a subtree kept against its condition panics the
//! pass even where no assertion names what would be stale.

use std::cell::{Cell, RefCell};
use std::num::NonZeroUsize;
use std::rc::Rc;

use flui_foundation::geometry::{Matrix4, Offset, Point, Rect, Size};
use flui_foundation::{RenderId, Variable};
use flui_objects::RenderTransform;
use flui_rendering::{
    RenderUpdateImpact,
    constraints::BoxConstraints,
    context::BoxLayoutContext,
    lazy::CellIndex,
    lazy::LazySlot,
    parent_data::{SliverMultiBoxAdaptorParentData, SliverSlot},
    testing::{
        FrameRun, Probe, RenderTester, TreeNode, box_node, edit_render_object, update_render_object,
    },
    traits::RenderBox,
};
use flui_semantics::{
    CellPosition, SemanticsAction, SemanticsConfiguration, SemanticsNode, SemanticsOwner,
    SemanticsRegion, SemanticsRegionKey, SemanticsRole, SemanticsSortKey, SetSize, TableShape,
    TreeUpdate,
};

use crate::semantics_assembly::{SemanticsContainer, SemanticsLeaf, constraints, labelled};

/// A leaf with a node of its own.
pub(crate) fn leaf(label: &'static str) -> TreeNode {
    box_node(SemanticsLeaf::new(10.0).with_boundary().with_label(label)).label(label)
}

/// A container with a node of its own over two leaves: three render nodes.
fn group(name: &'static str, leaves: [&'static str; 2]) -> TreeNode {
    box_node(
        SemanticsContainer::default()
            .with_boundary()
            .with_side(40.0),
    )
    .label(name)
    .child(leaf(leaves[0]))
    .child(leaf(leaves[1]))
}

/// A root with a node of its own over `children`.
pub(crate) fn page(children: impl IntoIterator<Item = TreeNode>) -> FrameRun {
    let root = box_node(SemanticsContainer::default().with_boundary()).label("root");
    RenderTester::mount(children.into_iter().fold(root, TreeNode::child))
        .with_constraints(constraints())
        .with_semantics_enabled()
        .run_frame()
}

/// The render nodes the last pass described, and the subtrees it kept.
#[track_caller]
pub(crate) fn walked(run: &FrameRun) -> (usize, usize) {
    let assembly = run
        .owner()
        .last_semantics_assembly()
        .expect("the frame ran a semantics pass");
    (assembly.described, assembly.kept)
}

pub(crate) fn mark(run: &mut FrameRun, name: &'static str) {
    let id = run.id(name);
    run.owner_mut().mark_needs_semantics(id);
}

pub(crate) fn edit_container(
    run: &mut FrameRun,
    name: &'static str,
    edit: impl FnOnce(&mut SemanticsContainer),
) {
    let id = run.id(name);
    edit_render_object::<SemanticsContainer, _>(run.owner_mut(), id, edit);
    run.owner_mut().mark_needs_semantics(id);
}

pub(crate) fn relabel(run: &mut FrameRun, name: &'static str, label: &'static str) {
    let id = run.id(name);
    edit_render_object::<SemanticsLeaf, _>(run.owner_mut(), id, |leaf| leaf.label = Some(label));
    run.owner_mut().mark_needs_semantics(id);
}

pub(crate) fn move_to(run: &mut FrameRun, name: &'static str, transform: Matrix4) {
    let id = run.id(name);
    update_render_object::<RenderTransform>(run.owner_mut(), id, |node| {
        node.set_transform(transform)
    });
}

pub(crate) fn semantics(run: &FrameRun) -> &SemanticsOwner {
    run.owner().semantics_owner().expect("semantics is enabled")
}

/// The node of `name`'s render object, and its rect in the window.
#[track_caller]
pub(crate) fn published<'a>(
    run: &'a FrameRun,
    name: &'static str,
) -> (&'a SemanticsNode, Rect<f64>) {
    let tree = semantics(run).tree();
    let id = tree
        .find_by_accessibility_id(run.id(name).into())
        .unwrap_or_else(|| panic!("{name} has a semantics node"));
    (
        tree.get(id).expect("a found node is live"),
        tree.window_rect(id).expect("a found node is live"),
    )
}

/// The labels of the tree in the order a reader takes them.
pub(crate) fn labels(run: &FrameRun) -> Vec<String> {
    let tree = semantics(run).tree();
    let mut read = Vec::new();
    let mut pending: Vec<_> = tree.root().into_iter().collect();
    while let Some(id) = pending.pop() {
        let node = tree.get(id).expect("a child of a live node is live");
        read.extend(node.label().map(str::to_owned));
        pending.extend(node.children().iter().rev());
    }
    read
}

#[test]
fn a_mark_is_described_with_what_is_above_it_and_the_rest_stands() {
    let mut run = page([
        group("a", ["a1", "a2"]),
        group("b", ["b1", "b2"]),
        group("c", ["c1", "c2"]),
    ]);
    assert_eq!(walked(&run), (10, 0), "the first pass describes every node");

    relabel(&mut run, "a1", "edited");
    run.pump();
    assert_eq!(
        walked(&run),
        (3, 0),
        "the root, the group and the leaf: beside them nothing is looked at"
    );
    assert_eq!(labels(&run), ["edited", "a2", "b1", "b2", "c1", "c2"]);

    // The pass before replaced the records of what it walked and left the others.
    relabel(&mut run, "b2", "edited too");
    run.pump();
    assert_eq!(walked(&run), (3, 0));

    // The group reaches farther now, so the root reads all it holds again.
    let leaf = run.id("a1");
    edit_render_object::<SemanticsLeaf, _>(run.owner_mut(), leaf, |leaf| leaf.side = 30.0);
    run.owner_mut().mark_needs_layout(leaf);
    run.pump();
    assert_eq!(published(&run, "a1").1.width(), 30.0);

    mark(&mut run, "root");
    run.pump();
    assert_eq!(
        walked(&run),
        (1, 3),
        "a mark on the root is no mark on the groups"
    );
    assert_eq!(
        labels(&run),
        ["edited", "a2", "b1", "edited too", "c1", "c2"]
    );
}

#[test]
fn a_child_laid_out_again_is_described_again() {
    let mut run = page([
        box_node(SemanticsLeaf::new(150.0).with_boundary().with_label("wide")).label("wide"),
        group("a", ["a1", "a2"]),
    ]);
    assert_eq!(published(&run, "wide").1.width(), 150.0);

    run.owner_mut()
        .set_root_constraints(Some(BoxConstraints::new(0.0, 100.0, 0.0, 100.0)));
    run.pump();
    assert_eq!(
        published(&run, "wide").1.width(),
        100.0,
        "a leaf that only laid out is described at its new size"
    );
}

/// A lazy host: it stamps `first` and what follows as its children's places in its set.
#[derive(Debug)]
struct LazyHost {
    first: usize,
}

impl flui_foundation::inspect::Inspect for LazyHost {
    fn kind(&self) -> &'static str {
        "LazyHost"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for LazyHost {
    type Arity = Variable;
    type ParentData = SliverMultiBoxAdaptorParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, SliverMultiBoxAdaptorParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let constraints = *ctx.constraints();
        for slot in 0..ctx.child_count() {
            ctx.layout_child(slot, constraints.loosen())?;
            ctx.position_child(slot, Offset::ZERO);
            ctx.child_parent_data_mut(slot)
                .expect("a laid-out child has parent data")
                .semantic_index = Some(self.first + slot);
        }
        Ok(constraints.biggest())
    }

    fn describe_semantics_configuration(&self, config: &mut SemanticsConfiguration) {
        config.set_semantics_boundary(true);
        config.set_explicit_child_nodes(true);
    }
}

fn restamp(run: &mut FrameRun, host: &'static str, first: usize) {
    let host = run.id(host);
    edit_render_object::<LazyHost, _>(run.owner_mut(), host, |host| host.first = first);
    run.owner_mut().mark_needs_layout(host);
}

#[test]
fn a_lazy_row_whose_place_changed_is_described_again() {
    let mut run = page([
        box_node(LazyHost { first: 0 })
            .label("list")
            .child(group("row", ["a", "b"]))
            // A row with no node of its own hands its place to the first node below it.
            .child(
                box_node(SemanticsContainer::default())
                    .label("padding")
                    .child(leaf("first"))
                    .child(leaf("second")),
            ),
        leaf("beside"),
    ]);
    let place = |run: &FrameRun, name| published(run, name).0.config().position_in_set();
    assert_eq!(place(&run, "row"), Some(0));
    assert_eq!(place(&run, "first"), Some(1));

    restamp(&mut run, "list", 7);
    run.pump();
    assert_eq!(place(&run, "row"), Some(7));
    assert_eq!(place(&run, "first"), Some(8));
    assert_eq!(place(&run, "second"), None, "one row is one member");
    assert_eq!(
        walked(&run),
        (6, 3),
        "the root, the list, the row, the padding and the two nodes it may hand its place to; \
         the row's leaves and the leaf beside the list are kept"
    );

    // Unmarked under the same host at the same place, the padding is kept with them.
    mark(&mut run, "list");
    run.pump();
    assert_eq!(walked(&run), (2, 2));
}

/// One row is one member: where something in it says its own place, the host's stamp is not
/// added, whether that was described in this pass or kept from the last.
#[test]
fn a_lazy_row_with_a_place_of_its_own_is_not_given_the_hosts() {
    let placed = |name: &'static str, place| {
        let mut config = labelled(name);
        config.set_position_in_set(place);
        box_node(SemanticsLeaf {
            configuration: Some(config),
            ..SemanticsLeaf::new(10.0).with_boundary()
        })
        .label(name)
    };
    let mut button = labelled("Go");
    button.set_role(SemanticsRole::Button);
    let holder = || {
        SemanticsContainer::default()
            .with_boundary()
            .with_side(40.0)
    };
    let mut run = page([
        box_node(LazyHost { first: 0 })
            .label("list")
            .child(
                box_node(holder())
                    .label("row")
                    .child(box_node(holder()).label("cell").child(placed("own", 3)))
                    .child(leaf("a")),
            )
            // With no node of its own, it has what stands first in it to hand its place to.
            .child(
                box_node(SemanticsContainer::default())
                    .label("padding")
                    .child(leaf("first"))
                    .child(placed("second", 5)),
            )
            .child(group("plain", ["b", "c"]))
            // The row is an annotation, and the control it names is its node.
            .child(
                box_node(SemanticsContainer::default().with_configuration(labelled("Send"))).child(
                    box_node(SemanticsContainer {
                        boundary: true,
                        configuration: Some(button),
                        ..Default::default()
                    })
                    .label("named"),
                ),
            ),
        leaf("beside"),
    ]);
    let place = |run: &FrameRun, name| published(run, name).0.config().position_in_set();
    let assert_places = |run: &FrameRun, plain, when: &str| {
        for (name, expected) in [
            ("row", None),
            ("cell", None),
            ("own", Some(3)),
            ("first", None),
            ("second", Some(5)),
            ("plain", Some(plain)),
            ("named", Some(plain + 1)),
        ] {
            assert_eq!(place(run, name), expected, "{name}, {when}");
        }
    };
    assert_places(&run, 2, "at first");
    for marked in ["row", "list", "first", "a", "cell"] {
        mark(&mut run, marked);
        run.pump();
        assert_places(&run, 2, marked);
    }
    restamp(&mut run, "list", 7);
    run.pump();
    assert_places(&run, 9, "stamped again");
}

#[test]
fn a_subtree_under_another_context_is_described_again() {
    type Edit = fn(&mut SemanticsContainer);
    let cases: [(&str, Edit, (usize, usize)); 3] = [
        // Reaches the groups, which are nodes, and ends there.
        (
            "explicit child nodes",
            |panel| panel.explicit_child_nodes = true,
            (4, 4),
        ),
        ("merging", |panel| panel.merging_descendants = true, (8, 0)),
        (
            "blocked actions",
            |panel| panel.block_user_actions = true,
            (8, 0),
        ),
    ];
    for (name, edit, expected) in cases {
        let mut run = page([
            box_node(SemanticsContainer::default().with_boundary())
                .label("panel")
                .child(group("a", ["a1", "a2"]))
                .child(group("b", ["b1", "b2"])),
            leaf("beside"),
        ]);
        edit_container(&mut run, "panel", |_| {});
        run.pump();
        assert_eq!(walked(&run), (2, 2), "{name}: nothing changed yet");

        edit_container(&mut run, "panel", edit);
        run.pump();
        assert_eq!(walked(&run), expected, "{name}");
    }
}

#[test]
fn a_subtree_that_only_moved_is_kept_and_one_that_turned_is_not() {
    let tilted = |x| {
        let mut m = Matrix4::IDENTITY;
        m.m[3] = 0.001;
        m.m[12] = x;
        m
    };
    let kept = (3, 3);
    let described = (5, 1);
    for (name, from, to, expected) in [
        (
            "a translation",
            Matrix4::IDENTITY,
            Matrix4::translation(30.0, 12.0, 0.0),
            kept,
        ),
        (
            "a translation of a scaled subtree",
            Matrix4::scaling(2.0, 2.0, 1.0),
            Matrix4::translation(5.0, 0.0, 0.0) * Matrix4::scaling(2.0, 2.0, 1.0),
            kept,
        ),
        (
            "a scale",
            Matrix4::IDENTITY,
            Matrix4::scaling(2.0, 2.0, 1.0),
            described,
        ),
        // Under a perspective what stands farther moves less.
        (
            "a translation under a perspective",
            tilted(0.0),
            tilted(20.0),
            described,
        ),
    ] {
        let mut run = page([
            box_node(RenderTransform::new(from))
                .label("mover")
                .child(group("card", ["a", "b"])),
            leaf("beside"),
        ]);
        let before = published(&run, "a").1;
        move_to(&mut run, "mover", to);
        run.pump();
        assert_eq!(walked(&run), expected, "{name}");
        assert_ne!(published(&run, "a").1, before, "{name}: the leaf moved");
    }
}

#[test]
fn what_an_only_child_moves_is_kept_whole_from_its_second_move_on() {
    let mut run = page([box_node(RenderTransform::new(Matrix4::IDENTITY))
        .label("wrapper")
        .child(
            box_node(RenderTransform::new(Matrix4::IDENTITY))
                .label("mover")
                .child(group("card", ["a", "b"])),
        )]);
    // The root, the wrapper, the mover and the card, which only a mark beside it has recorded.
    for (x, expected) in [(10.0, (4, 2)), (20.0, (3, 1)), (30.0, (3, 1))] {
        move_to(&mut run, "mover", Matrix4::translation(x, 0.0, 0.0));
        run.pump();
        assert_eq!(walked(&run), expected, "moved to {x}");
        assert_eq!(published(&run, "b").1.left(), x, "moved to {x}");
    }
}

#[test]
fn what_an_only_child_moves_is_kept_whole_only_while_it_forms_few_nodes() {
    const LEAVES: [&str; 9] = ["0", "1", "2", "3", "4", "5", "6", "7", "8"];
    // The root, the wrapper, the mover, and the column where its leaves are kept one by one.
    for (leaves, expected) in [(8, (3, 1)), (9, (4, 9))] {
        let column = LEAVES[..leaves].iter().map(|name| leaf(name)).fold(
            box_node(SemanticsContainer::default()).label("column"),
            TreeNode::child,
        );
        let mut run = page([box_node(RenderTransform::new(Matrix4::IDENTITY))
            .label("wrapper")
            .child(
                box_node(RenderTransform::new(Matrix4::IDENTITY))
                    .label("mover")
                    .child(column),
            )]);
        for x in [10.0, 20.0, 30.0] {
            move_to(&mut run, "mover", Matrix4::translation(x, 0.0, 0.0));
            run.pump();
            assert_eq!(published(&run, "7").1.left(), x, "{leaves} leaves at {x}");
        }
        assert_eq!(walked(&run), expected, "{leaves} leaves");
    }
}

/// Ten rows of ten pixels, one in each twenty, under a clip of the first hundred, on a holder
/// that may be moved itself.
fn clipped_rows(clip: fn(&mut SemanticsContainer), left: f64) -> FrameRun {
    const ROWS: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
    let mut holder = SemanticsContainer::default()
        .with_boundary()
        .with_side(100.0);
    clip(&mut holder);
    let mut column = SemanticsContainer::default().with_child_offset(left, 0.0);
    column.spacing = 20.0;
    page([
        box_node(RenderTransform::new(Matrix4::IDENTITY))
            .label("page")
            .child(
                box_node(holder)
                    .label("holder")
                    .child(
                        box_node(RenderTransform::new(Matrix4::IDENTITY))
                            .label("content")
                            .child(
                                ROWS.into_iter()
                                    .map(leaf)
                                    .fold(box_node(column).label("column"), TreeNode::child),
                            ),
                    )
                    .child(leaf("bar")),
            ),
        leaf("beside"),
    ])
}

#[test]
fn a_row_is_described_again_only_where_a_clip_leaves_another_part_of_it() {
    type SetClip = fn(&mut SemanticsContainer);
    // The root, the page, the holder, the content and the column.
    const ABOVE: usize = 5;
    let clips: [(&str, SetClip); 2] = [
        ("paint", |holder| {
            holder.paint_clip = Some(Rect::from_ltrb(0.0, 0.0, 100.0, 100.0));
        }),
        ("semantics", |holder| {
            holder.semantics_clip = Some(Rect::from_ltrb(0.0, 0.0, 100.0, 100.0));
        }),
    ];
    for (clip, set) in clips {
        // Rows cut at the left by a clip they move along are cut the same.
        for left in [0.0, -5.0] {
            let mut run = clipped_rows(set, left);
            for (to, changed) in [
                (-4.0, 2), // the first row is cut and so is the sixth
                (-8.0, 2), // both are cut elsewhere
                (-9.0, 2),
                (-20.0, 2),  // the first is gone and the sixth whole
                (-22.0, 2),  // the second and the seventh are cut
                (-22.0, 0),  // nothing moves
                (-120.0, 9), // of all ten only the first, long gone, stays as it was
            ] {
                move_to(&mut run, "content", Matrix4::translation(0.0, to, 0.0));
                mark(&mut run, "content");
                run.pump();
                // The bar beside the content is looked at where the content contributes something
                // else, and the leaf beside the page never; a column that stands is kept whole.
                let expected = match changed {
                    0 => (ABOVE - 1, 1),
                    _ => (ABOVE + changed, 10 - changed + 1),
                };
                assert_eq!(
                    walked(&run),
                    expected,
                    "{clip} clip, rows at {left}, moved to {to}"
                );
            }
        }
    }
}

#[test]
fn rows_cut_by_a_clip_that_moves_with_them_are_kept() {
    let mut run = clipped_rows(
        |holder| holder.paint_clip = Some(Rect::from_ltrb(0.0, 0.0, 100.0, 85.0)),
        0.0,
    );
    let cut = published(&run, "4").1;
    assert_eq!(cut.height(), 5.0, "the clip cuts the fifth row");
    move_to(&mut run, "page", Matrix4::translation(0.0, 30.0, 0.0));
    run.pump();
    // The root, the page and the holder; its content, whole, its bar and the leaf beside.
    assert_eq!(walked(&run), (3, 3));
    assert_eq!(
        published(&run, "4").1,
        cut.translate_offset(Offset::new(0.0, 30.0))
    );
}

#[test]
fn a_page_a_barrier_covered_is_described_again_when_it_is_back() {
    let mut barrier = SemanticsConfiguration::new();
    barrier.set_blocks_previous_siblings(true);
    let mut run = page([
        group("covered", ["a", "b"]),
        box_node(SemanticsContainer::default()).label("barrier"),
    ]);
    edit_container(&mut run, "barrier", |node| {
        node.configuration = Some(barrier);
    });
    run.pump();
    assert!(labels(&run).is_empty(), "the barrier hides the page");

    edit_container(&mut run, "barrier", |node| node.configuration = None);
    run.pump();
    assert_eq!(labels(&run), ["a", "b"]);
    assert_eq!(
        walked(&run).0,
        5,
        "the covered page lost its nodes, though nothing in it was marked"
    );
}

#[test]
fn a_child_its_parent_has_to_see_into_is_described_with_it() {
    let label = |text| box_node(SemanticsLeaf::new(10.0).with_label(text)).label(text);
    let keyed = |name: &'static str, order| {
        let mut config = labelled(name);
        config.set_sort_key(SemanticsSortKey::new(order));
        box_node(SemanticsLeaf {
            configuration: Some(config),
            ..SemanticsLeaf::new(10.0).with_boundary()
        })
        .label(name)
    };
    let region = |name| {
        box_node(SemanticsContainer {
            regions: vec![SemanticsRegion::new(
                SemanticsRegionKey(1),
                Rect::from_origin_size(Point::ZERO, Size::new(8.0, 6.0)),
                labelled(name),
            )],
            ..Default::default()
        })
        .label(name)
    };
    let cases = [
        // What forms no node is absorbed by the parent.
        ("a merged label", [label("one"), label("two")]),
        // The parent orders its children by their keys.
        ("a sort key", [keyed("late", 2.0), keyed("early", 1.0)]),
        // A region's identity is reserved after the walk.
        ("a region", [region("left"), region("right")]),
    ];
    for (name, [first, second]) in cases {
        let holder = box_node(
            SemanticsContainer::default()
                .with_boundary()
                .with_side(40.0),
        )
        .label("holder")
        .child(first)
        .child(second);
        let mut run = page([holder, leaf("beside")]);
        let before = labels(&run);
        mark(&mut run, "holder");
        run.pump();
        assert_eq!(walked(&run), (4, 0), "{name}: the holder and both children");
        if name == "a sort key" {
            assert_eq!(before, ["early", "late", "beside"]);
        }
        assert_eq!(labels(&run), before, "{name}");
    }
}

#[test]
fn a_control_an_annotation_may_name_is_described_with_it() {
    let control = SemanticsContainer {
        boundary: true,
        configuration: Some({
            let mut config = labelled("Go");
            config.set_role(flui_semantics::SemanticsRole::Button);
            config
        }),
        ..Default::default()
    };
    let mut run = page([
        box_node(SemanticsContainer::default().with_configuration(labelled("Send")))
            .label("annotation")
            .child(
                // No node of its own, and nothing but the control below it.
                box_node(SemanticsContainer::default())
                    .label("row")
                    .child(box_node(SemanticsContainer::default()))
                    .child(box_node(control).label("control")),
            ),
        leaf("beside"),
    ]);
    assert_eq!(labels(&run), ["Send Go", "beside"]);

    edit_container(&mut run, "annotation", |node| {
        node.configuration = Some(labelled("Post"));
    });
    run.pump();
    assert_eq!(labels(&run), ["Post Go", "beside"]);
    // Its record under the row is of another node, so the pass has none to start over for.
    assert_eq!(walked(&run), (4, 1));

    // The control was recorded below the annotation with a name that is not its own.
    edit_container(&mut run, "annotation", |node| node.configuration = None);
    run.pump();
    assert_eq!(labels(&run), ["Go", "beside"]);
}

#[test]
fn a_control_left_alone_in_an_annotation_takes_its_name() {
    let button = |name: &'static str| {
        let mut config = labelled(name);
        config.set_role(flui_semantics::SemanticsRole::Button);
        box_node(SemanticsContainer {
            boundary: true,
            configuration: Some(config),
            ..Default::default()
        })
        .label(name)
    };
    let mut run = page([
        box_node(SemanticsContainer::default().with_configuration(labelled("Send")))
            .label("annotation")
            .child(button("Go"))
            .child(button("Back")),
        leaf("beside"),
    ]);
    assert_eq!(labels(&run), ["Send", "Go", "Back", "beside"]);
    // Two controls: neither is the annotation's own, and both are kept under it.
    mark(&mut run, "annotation");
    run.pump();
    assert_eq!(walked(&run), (2, 2));

    edit_container(&mut run, "Back", |node| {
        *node = SemanticsContainer::default();
    });
    run.pump();
    assert_eq!(labels(&run), ["Send Go", "beside"]);
}

/// The second walk of a pass takes nothing from the first: not the regions it met, nor the nodes
/// it was to put in place.
#[test]
fn a_pass_that_starts_over_describes_everything_once() {
    let mut button = labelled("Go");
    button.set_role(SemanticsRole::Button);
    let control = SemanticsContainer {
        boundary: true,
        configuration: Some(button),
        ..Default::default()
    };
    let mut region = SemanticsRegion::new(
        SemanticsRegionKey(1),
        Rect::from_ltrb(0.0, 0.0, 8.0, 6.0),
        labelled("region"),
    );
    region.hit_rects = Some(vec![Rect::from_ltrb(0.0, 0.0, 4.0, 6.0)]);
    let host = SemanticsContainer {
        regions: vec![region],
        ..SemanticsContainer::default().with_boundary()
    };
    let mut run = page([
        group("stands", ["a", "b"]),
        box_node(host).label("host"),
        box_node(SemanticsContainer::default().with_configuration(labelled("Send")))
            .child(box_node(control))
            .child(leaf("leaves")),
    ]);
    assert_eq!(labels(&run), ["a", "b", "region", "Send", "Go", "leaves"]);

    relabel(&mut run, "a", "edited");
    mark(&mut run, "host");
    // The kept control is left alone in its annotation, so the pass walks again.
    let leaves = run.id("leaves");
    edit_render_object::<SemanticsLeaf, _>(run.owner_mut(), leaves, |leaf| {
        *leaf = SemanticsLeaf::new(10.0);
    });
    run.owner_mut().mark_needs_semantics(leaves);
    run.pump();
    assert_eq!(labels(&run), ["edited", "b", "region", "Send Go"]);
    // The root, the group and its leaves, the host, the annotation, the control and the leaf.
    assert_eq!(walked(&run), (8, 0));

    // What the second walk recorded is kept by the next pass, and nothing of the first is.
    mark(&mut run, "root");
    run.pump();
    assert_eq!(labels(&run), ["edited", "b", "region", "Send Go"]);
    relabel(&mut run, "b", "too");
    run.pump();
    assert_eq!(labels(&run), ["edited", "too", "region", "Send Go"]);
}

#[test]
fn members_under_another_set_are_held_to_it() {
    let sized = |size| {
        let mut config = SemanticsConfiguration::new();
        config.set_size_of_set(size);
        Some(config)
    };
    let member = |name: &'static str, place| {
        let mut config = labelled(name);
        config.set_position_in_set(place);
        box_node(SemanticsLeaf {
            configuration: Some(config),
            ..SemanticsLeaf::new(10.0).with_boundary()
        })
        .label(name)
    };
    let mut run = page([
        box_node(SemanticsContainer {
            configuration: sized(SetSize::Known(9)),
            ..Default::default()
        })
        .label("set")
        .child(member("second", 1))
        .child(member("last", 8)),
        leaf("beside"),
    ]);
    let place = |run: &FrameRun, name| published(run, name).0.config().position_in_set();
    assert_eq!(
        (place(&run, "second"), place(&run, "last")),
        (Some(1), Some(8))
    );

    mark(&mut run, "set");
    run.pump();
    assert_eq!(
        walked(&run),
        (2, 2),
        "the set is as it was, so its members are kept"
    );

    edit_container(&mut run, "set", |set| {
        set.configuration = sized(SetSize::Known(3));
    });
    run.pump();
    assert_eq!(
        (place(&run, "second"), place(&run, "last")),
        (Some(1), None),
        "a ninth member of three is not published"
    );
    assert_eq!(
        walked(&run),
        (5, 0),
        "the pass keeps nothing it held to the old set"
    );
}

/// A member of a set whose size is not known withholds the total of the known set around it, in
/// the passes that keep it too.
#[test]
fn a_kept_member_of_an_unsized_set_withholds_the_total_above() {
    let sized = |size| {
        let mut config = SemanticsConfiguration::new();
        config.set_size_of_set(size);
        box_node(
            SemanticsContainer::default()
                .with_boundary()
                .with_configuration(config),
        )
    };
    let member = |place: Option<usize>| {
        let mut config = labelled("member");
        if let Some(place) = place {
            config.set_position_in_set(place);
        }
        config
    };
    let mut run = page([
        sized(SetSize::Known(9))
            .label("outer")
            .child(
                sized(SetSize::Unknown).label("inner").child(
                    box_node(SemanticsLeaf {
                        configuration: Some(member(Some(1))),
                        ..SemanticsLeaf::new(10.0).with_boundary()
                    })
                    .label("member"),
                ),
            )
            .child(leaf("divider")),
        leaf("beside"),
    ]);
    let total = |run: &FrameRun| published(run, "outer").0.config().size_of_set();
    assert_eq!(total(&run), Some(SetSize::Unknown), "withheld");

    for marked in ["outer", "divider", "inner", "member", "outer"] {
        mark(&mut run, marked);
        run.pump();
        assert_eq!(total(&run), Some(SetSize::Unknown), "{marked} marked");
    }
    assert_eq!(
        walked(&run),
        (2, 2),
        "the inner set and the divider are kept"
    );

    let id = run.id("member");
    for (place, held) in [
        (None, SetSize::Known(9)),
        (Some(1), SetSize::Unknown),
        (None, SetSize::Known(9)),
    ] {
        edit_render_object::<SemanticsLeaf, _>(run.owner_mut(), id, |leaf| {
            leaf.configuration = Some(member(place));
        });
        run.owner_mut().mark_needs_semantics(id);
        run.pump();
        assert_eq!(total(&run), Some(held), "a member at {place:?}");
    }
}

#[test]
fn a_new_owner_and_a_new_root_start_from_nothing() {
    let whole = (4, 0);
    let mut run = page([group("a", ["a1", "a2"])]);
    mark(&mut run, "root");
    run.pump();
    assert_eq!(walked(&run), (2, 2));

    run.owner_mut().set_semantics_enabled(false);
    run.owner_mut().set_semantics_enabled(true);
    run.pump();
    assert_eq!(walked(&run), whole, "semantics turned off and on");

    run.owner_mut()
        .set_semantics_owner(Some(SemanticsOwner::new_without_callback()));
    run.pump();
    assert_eq!(walked(&run), whole, "another owner installed");

    let root = run.id("root");
    run.owner_mut().set_root_id(None);
    run.owner_mut().set_root_id(Some(root));
    assert!(run.owner().has_stale_semantics());
    run.pump();
    assert_eq!(walked(&run), whole, "the root left its slot and came back");
    assert!(!run.owner().has_stale_semantics());

    mark(&mut run, "root");
    run.pump();
    assert_eq!(walked(&run), (2, 2), "one pass serves the root that left");
}

/// The updates a run publishes from here on.
fn updates(run: &mut FrameRun) -> Rc<RefCell<Vec<TreeUpdate>>> {
    let updates = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&updates);
    run.owner_mut()
        .set_semantics_update_callback(Rc::new(move |update: &TreeUpdate| {
            sink.borrow_mut().push(update.clone());
        }));
    updates
}

#[test]
fn rows_that_moved_whole_are_delivered_as_the_one_node_above_them() {
    let mut run = clipped_rows(
        |holder| holder.paint_clip = Some(Rect::from_ltrb(0.0, 0.0, 100.0, 100.0)),
        0.0,
    );
    let updates = updates(&mut run);
    move_to(&mut run, "content", Matrix4::translation(0.0, -1.0, 0.0));
    run.pump();
    updates.borrow_mut().clear();

    let before = published(&run, "2").1;
    move_to(&mut run, "content", Matrix4::translation(0.0, -3.0, 0.0));
    run.pump();
    let after = published(&run, "2").1;
    assert_eq!(after, before.translate_offset(Offset::new(0.0, -2.0)));

    let delivered: Vec<RenderId> = {
        let updates = updates.borrow();
        let [update] = updates.as_slice() else {
            panic!("one frame publishes one update, not {}", updates.len());
        };
        let named = ["holder", "bar", "0", "1", "2", "3", "4", "5", "6"].map(|name| run.id(name));
        update
            .nodes
            .iter()
            .filter_map(|(node, _)| {
                named
                    .into_iter()
                    .find(|&id| flui_semantics::AccessibilityNodeId::from(id).as_u64() == node.0)
            })
            .collect()
    };
    // The holder's space moved with the rows, so the bar, which stood still, moved in it.
    for (name, expected) in [
        ("holder", true),
        ("bar", true),
        ("0", true),
        ("1", false),
        ("2", false),
        ("3", false),
        ("4", false),
    ] {
        assert_eq!(delivered.contains(&run.id(name)), expected, "{name}");
    }
}

/// Two pages side by side, each a scroller of rows that a transform may move whole.
fn two_scrollers() -> FrameRun {
    let scroller = |names: [&'static str; 6]| {
        let [page, scroller, content, a, b, bar] = names;
        let mut holder = SemanticsContainer::default()
            .with_boundary()
            .with_side(40.0);
        holder.paint_clip = Some(Rect::from_ltrb(0.0, 0.0, 40.0, 40.0));
        let column = SemanticsContainer {
            spacing: 20.0,
            ..SemanticsContainer::default()
        };
        box_node(RenderTransform::new(Matrix4::IDENTITY))
            .label(page)
            .child(
                box_node(holder)
                    .label(scroller)
                    .child(
                        box_node(RenderTransform::new(Matrix4::IDENTITY))
                            .label(content)
                            .child(box_node(column).child(leaf(a)).child(leaf(b))),
                    )
                    .child(leaf(bar)),
            )
    };
    page([
        scroller(["page 1", "list 1", "content 1", "a1", "b1", "bar 1"]),
        scroller(["page 2", "list 2", "content 2", "a2", "b2", "bar 2"]),
    ])
}

pub(crate) fn down(y: f64) -> Matrix4 {
    Matrix4::translation(0.0, y, 0.0)
}

fn top(run: &FrameRun, name: &'static str) -> f64 {
    published(run, name).1.top()
}

#[test]
fn a_scroller_that_took_its_old_place_moves_with_its_page() {
    let mut run = two_scrollers();
    for step in 1..=3 {
        move_to(&mut run, "content 1", down(f64::from(step)));
        run.pump();
        // The root, the page, the list, the content and the column; its rows and its bar.
        assert_eq!(
            walked(&run),
            (5, 3),
            "nothing above the list looks elsewhere"
        );
    }
    assert_eq!((top(&run, "a1"), top(&run, "list 1")), (3.0, 0.0));

    // The page's record is older than the list's node, and still says where the node stands.
    move_to(&mut run, "page 1", down(10.0));
    run.pump();
    assert_eq!(walked(&run), (3, 3), "the root, the page and the list");
    assert_eq!((top(&run, "a1"), top(&run, "list 1")), (13.0, 10.0));
    assert_eq!(top(&run, "a2"), 0.0);
}

#[test]
fn a_node_in_place_is_kept_in_the_tree_another_change_makes_new() {
    let mut run = two_scrollers();
    // The first list contributes what it did; the second page moves, so the root is made anew
    // around the first, whose list has another space than it had.
    move_to(&mut run, "content 1", down(4.0));
    move_to(&mut run, "page 2", down(7.0));
    run.pump();
    assert_eq!((top(&run, "a1"), top(&run, "list 1")), (4.0, 0.0));
    assert_eq!((top(&run, "a2"), top(&run, "list 2")), (7.0, 7.0));

    // Both of them in place in one pass, and then each taken where it is.
    move_to(&mut run, "content 1", down(5.0));
    move_to(&mut run, "content 2", down(1.0));
    run.pump();
    assert_eq!((top(&run, "a1"), top(&run, "a2")), (5.0, 8.0));
    mark(&mut run, "root");
    run.pump();
    assert_eq!(walked(&run), (1, 2));
    assert_eq!((top(&run, "a1"), top(&run, "a2")), (5.0, 8.0));
}

#[test]
fn a_child_covered_while_something_in_it_changed_is_described_when_it_is_back() {
    let mut barrier = SemanticsConfiguration::new();
    barrier.set_blocks_previous_siblings(true);
    let mut run = page([
        group("covered", ["a", "b"]).child(box_node(SemanticsContainer::default()).label("mute")),
        box_node(SemanticsContainer::default().with_configuration(barrier)).label("barrier"),
    ]);
    assert!(labels(&run).is_empty(), "the barrier hides the page");

    // What is marked in the page contributes nothing, so the page would stand, but it is not there.
    mark(&mut run, "mute");
    edit_container(&mut run, "barrier", |node| node.configuration = None);
    run.pump();
    assert_eq!(labels(&run), ["a", "b"]);
}

#[test]
fn a_member_that_joins_another_set_is_held_with_the_sets_above_it() {
    let member = |place| {
        let mut config = labelled("member");
        config.set_position_in_set(place);
        config
    };
    let mut set = SemanticsConfiguration::new();
    set.set_size_of_set(SetSize::Known(3));
    let mut run = page([
        box_node(SemanticsContainer {
            configuration: Some(set),
            ..Default::default()
        })
        .label("set")
        .child(
            box_node(SemanticsLeaf {
                configuration: Some(member(1)),
                ..SemanticsLeaf::new(10.0).with_boundary()
            })
            .label("member"),
        )
        .child(leaf("divider")),
        leaf("beside"),
    ]);
    let place = |run: &FrameRun| published(run, "member").0.config().position_in_set();
    assert_eq!(place(&run), Some(1));
    for (to, held) in [(2, Some(2)), (8, None)] {
        let id = run.id("member");
        edit_render_object::<SemanticsLeaf, _>(run.owner_mut(), id, |leaf| {
            leaf.configuration = Some(member(to));
        });
        run.owner_mut().mark_needs_semantics(id);
        run.pump();
        assert_eq!(place(&run), held, "a member of three at {to}");
        assert_eq!(walked(&run), (3, 0), "its set stands");
    }
}

#[test]
fn many_marks_under_one_node_are_described_together() {
    const NAMES: [&str; 12] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11"];
    let mut run = page(NAMES.into_iter().map(leaf).chain([leaf("last")]));
    for name in NAMES {
        relabel(&mut run, name, "edited");
    }
    run.pump();
    assert_eq!(walked(&run), (1 + NAMES.len(), 1));
    assert_eq!(labels(&run)[..NAMES.len()], ["edited"; NAMES.len()]);
}

#[test]
fn a_mark_under_an_excluded_subtree_is_not_walked_to() {
    let mut run = page([
        box_node(SemanticsContainer {
            boundary: true,
            excludes_subtree: true,
            ..Default::default()
        })
        .label("panel")
        .child(leaf("hidden"))
        .child(leaf("too")),
        leaf("beside"),
    ]);
    assert_eq!(labels(&run), ["beside"]);

    // Described, it would refuse the whole tree.
    let hidden = run.id("hidden");
    edit_render_object::<SemanticsLeaf, _>(run.owner_mut(), hidden, |leaf| {
        let mut config = labelled("hidden");
        config.set_sort_key(SemanticsSortKey::new(f64::NAN));
        leaf.configuration = Some(config);
    });
    run.owner_mut().mark_needs_semantics(hidden);
    run.pump();
    assert_eq!(
        walked(&run),
        (2, 0),
        "the way to the panel, and nothing in it"
    );
    assert_eq!(labels(&run), ["beside"]);
}

#[test]
fn a_mark_no_walk_came_to_leaves_nothing_known_of_its_node() {
    let hides = |hides: bool| {
        move |panel: &mut SemanticsContainer| {
            panel.excludes_subtree = hides;
        }
    };
    let mut run = page([
        box_node(SemanticsContainer::default().with_boundary())
            .label("panel")
            .child(
                box_node(SemanticsContainer::default())
                    .child(box_node(SemanticsLeaf::new(10.0)).label("silent"))
                    .child(leaf("other")),
            ),
        leaf("beside"),
    ]);
    assert_eq!(labels(&run), ["other", "beside"]);

    edit_container(&mut run, "panel", hides(true));
    run.pump();
    assert_eq!(labels(&run), ["beside"]);

    let silent = run.id("silent");
    edit_render_object::<SemanticsLeaf, _>(run.owner_mut(), silent, |leaf| {
        leaf.label = Some("speaks");
        leaf.boundary = true;
    });
    run.owner_mut().mark_needs_semantics(silent);
    run.pump();
    assert_eq!(labels(&run), ["beside"]);

    edit_container(&mut run, "panel", hides(false));
    run.pump();
    assert_eq!(labels(&run), ["speaks", "other", "beside"]);
}

/// The nodes above such a mark are known by nothing either: a group none of
/// whose children said anything is described again when one of them does.
#[test]
fn a_mark_no_walk_came_to_leaves_nothing_known_of_the_nodes_above_it() {
    let silent = |name| box_node(SemanticsLeaf::new(10.0)).label(name);
    let mut run = page([
        box_node(SemanticsContainer::default().with_boundary())
            .label("panel")
            .child(
                box_node(SemanticsContainer::default())
                    .child(silent("first"))
                    .child(silent("second")),
            )
            .child(leaf("other")),
        leaf("beside"),
    ]);
    // Once more, so that what stands under the panel is known.
    relabel(&mut run, "other", "other");
    run.pump();
    assert_eq!(labels(&run), ["other", "beside"]);

    edit_container(&mut run, "panel", |panel| panel.excludes_subtree = true);
    run.pump();
    let first = run.id("first");
    edit_render_object::<SemanticsLeaf, _>(run.owner_mut(), first, |leaf| {
        leaf.label = Some("speaks");
        leaf.boundary = true;
    });
    run.owner_mut().mark_needs_semantics(first);
    run.pump();
    assert_eq!(labels(&run), ["beside"]);

    edit_container(&mut run, "panel", |panel| panel.excludes_subtree = false);
    run.pump();
    assert_eq!(labels(&run), ["speaks", "other", "beside"]);
}

#[test]
fn a_control_its_annotation_can_name_now_takes_the_name() {
    let annotation = || {
        let mut config = labelled("Send");
        config.set_identifier("send");
        config.add_action(
            SemanticsAction::Click,
            flui_semantics::SemanticsActionHandler::new(|_| {}),
        );
        config
    };
    let button = || {
        let mut config = labelled("Go");
        config.set_role(SemanticsRole::Button);
        config
    };
    let mut no_control = button();
    no_control.set_role(SemanticsRole::None);
    let mut disabled = button();
    disabled.set_enabled(Some(false));
    let mut named = button();
    named.set_identifier("go");

    for (refused, control) in [
        ("no control", no_control),
        ("a disabled one", disabled),
        ("one with an identifier of its own", named),
    ] {
        let mut run = page([
            box_node(SemanticsContainer::default().with_configuration(annotation())).child(
                // No node of its own, and nothing but the control below it.
                box_node(SemanticsContainer::default())
                    .child(box_node(SemanticsContainer::default()))
                    .child(
                        box_node(SemanticsContainer {
                            boundary: true,
                            configuration: Some(control),
                            ..Default::default()
                        })
                        .label("control"),
                    ),
            ),
            leaf("beside"),
        ]);
        assert_eq!(labels(&run), ["Send", "Go", "beside"], "{refused}");

        edit_container(&mut run, "control", |node| {
            node.configuration = Some(button());
        });
        run.pump();
        assert_eq!(labels(&run), ["Send Go", "beside"], "it was {refused}");
    }
}

#[test]
fn a_node_that_becomes_a_cell_is_held_to_its_table() {
    let mut table = SemanticsConfiguration::new();
    table.set_role(SemanticsRole::Table);
    table.set_table_shape(TableShape::new(SetSize::Known(2), SetSize::Known(2)));
    let at = |row| {
        let row = NonZeroUsize::new(row).expect("rows count from one");
        CellPosition::new(row, NonZeroUsize::MIN)
    };
    let cell = |row| {
        let mut config = labelled("cell");
        config.set_role(SemanticsRole::Cell);
        config.set_cell_position(at(row));
        config
    };
    let mut run = page([
        box_node(SemanticsContainer {
            boundary: true,
            configuration: Some(table),
            ..Default::default()
        })
        .child(leaf("cell"))
        .child(leaf("other")),
        leaf("beside"),
    ]);
    let place = |run: &FrameRun| published(run, "cell").0.config().cell_position();
    assert_eq!(place(&run), None);
    for (row, held) in [(2, Some(at(2))), (5, None)] {
        let id = run.id("cell");
        edit_render_object::<SemanticsLeaf, _>(run.owner_mut(), id, |leaf| {
            leaf.configuration = Some(cell(row));
        });
        run.owner_mut().mark_needs_semantics(id);
        run.pump();
        assert_eq!(place(&run), held, "a cell in row {row} of two");
    }
}

/// What the captures of a [`FreshHandler`] and the host's callback saw, in order.
#[derive(Debug, Default)]
struct Teardown {
    fails: Cell<bool>,
    events: RefCell<Vec<&'static str>>,
}

impl Teardown {
    /// Has the host hear what `run` publishes, and the next destructor fail.
    fn arm(self: &Rc<Self>, run: &mut FrameRun) {
        let host = Rc::clone(self);
        run.owner_mut()
            .set_semantics_update_callback(Rc::new(move |update: &TreeUpdate| {
                let mut labels = update.nodes.iter().map(|(_, node)| node.label());
                if labels.any(|label| label == Some("after")) {
                    host.events.borrow_mut().push("delivered");
                }
            }));
        self.fails.set(true);
    }
}

/// Fails when it is destroyed, once, after [`Teardown::arm`].
struct Capture(Rc<Teardown>);

impl Drop for Capture {
    fn drop(&mut self) {
        if self.0.fails.replace(false) {
            self.0.events.borrow_mut().push("destroyed");
            panic!("the capture's destructor failed");
        }
    }
}

/// Describes itself with an assistive-focus handler no one else holds.
#[derive(Debug)]
struct FreshHandler {
    label: &'static str,
    teardown: Rc<Teardown>,
}

impl flui_foundation::inspect::Inspect for FreshHandler {
    fn kind(&self) -> &'static str {
        "FreshHandler"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for FreshHandler {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(ctx.constraints().constrain(Size::new(10.0, 10.0)))
    }

    fn describe_semantics_configuration(&self, config: &mut SemanticsConfiguration) {
        config.set_semantics_boundary(true);
        config.set_label(self.label);
        let capture = Capture(Rc::clone(&self.teardown));
        config.add_assistive_focus_handler(Rc::new(move |_| {
            let _ = &capture;
        }));
    }
}

/// The handlers a pass drops with what it does not use run no destructor before the tree is
/// published, so one that fails there costs the frame nothing.
#[test]
fn a_pass_that_starts_over_drops_no_handler_before_it_has_published() {
    let mut button = labelled("Go");
    button.set_role(SemanticsRole::Button);
    let control = SemanticsContainer {
        boundary: true,
        configuration: Some(button),
        ..Default::default()
    };
    let teardown = Rc::<Teardown>::default();
    let mut run = page([
        box_node(SemanticsContainer::default().with_configuration(labelled("Send")))
            .child(box_node(control))
            .child(leaf("leaves")),
        box_node(FreshHandler {
            label: "before",
            teardown: Rc::clone(&teardown),
        })
        .label("fresh"),
    ]);
    assert_eq!(labels(&run), ["Send", "Go", "leaves", "before"]);

    // The kept control is left alone in its annotation, so the pass walks again.
    let leaves = run.id("leaves");
    edit_render_object::<SemanticsLeaf, _>(run.owner_mut(), leaves, |leaf| {
        *leaf = SemanticsLeaf::new(10.0);
    });
    run.owner_mut().mark_needs_semantics(leaves);
    let fresh = run.id("fresh");
    edit_render_object::<FreshHandler, _>(run.owner_mut(), fresh, |node| node.label = "after");
    run.owner_mut().mark_needs_semantics(fresh);
    teardown.arm(&mut run);
    let failure = flui_foundation::panic::catch(|| run.pump());
    assert!(failure.is_err(), "the destructor's failure is the frame's");
    assert_eq!(*teardown.events.borrow(), ["delivered", "destroyed"]);
    assert_eq!(labels(&run), ["Send Go", "after"]);
}

/// Nor does a node that leaves the tree, taken out by the pass that describes it again: beside
/// nodes in place, in a tree made anew, or in place itself.
#[test]
fn a_node_that_is_replaced_drops_its_handlers_after_the_tree_is_published() {
    type Change = fn(&mut FrameRun);
    let changes: [(&str, Change); 3] = [
        ("in place", |_| {}),
        ("in a new tree", |run| {
            edit_container(run, "root", |root| root.spacing = 1.0);
        }),
        ("in a new tree around a node in place", |run| {
            relabel(run, "a", "edited");
            edit_container(run, "root", |root| root.spacing = 1.0);
        }),
    ];
    for (name, change) in changes {
        let teardown = Rc::<Teardown>::default();
        let mut run = page([
            group("group", ["a", "b"]),
            box_node(FreshHandler {
                label: "before",
                teardown: Rc::clone(&teardown),
            })
            .label("fresh"),
        ]);
        let fresh = run.id("fresh");
        edit_render_object::<FreshHandler, _>(run.owner_mut(), fresh, |node| node.label = "after");
        run.owner_mut().mark_needs_semantics(fresh);
        change(&mut run);
        teardown.arm(&mut run);
        let failure = flui_foundation::panic::catch(|| run.pump());
        assert!(
            failure.is_err(),
            "{name}: the destructor's failure is the frame's"
        );
        assert_eq!(
            *teardown.events.borrow(),
            ["delivered", "destroyed"],
            "{name}"
        );
        assert_eq!(
            labels(&run).last().map(String::as_str),
            Some("after"),
            "{name}"
        );
        assert_eq!(published(&run, "fresh").0.label(), Some("after"), "{name}");
    }
}

/// Lays out the text it is given, describes what it laid out, and fails after that when `fails`.
#[derive(Debug)]
struct LaidOutText {
    given: &'static str,
    laid_out: &'static str,
    fails: bool,
}

impl flui_foundation::inspect::Inspect for LaidOutText {
    fn kind(&self) -> &'static str {
        "LaidOutText"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for LaidOutText {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        self.laid_out = self.given;
        if self.fails {
            return Err(flui_rendering::error::RenderError::contract_violation(
                "LaidOutText",
                "the layout failed after it took the text",
            ));
        }
        Ok(ctx.constraints().constrain(Size::new(10.0, 10.0)))
    }

    fn describe_semantics_configuration(&self, config: &mut SemanticsConfiguration) {
        config.set_semantics_boundary(true);
        config.set_label(self.laid_out);
    }
}

#[test]
fn a_child_whose_layout_failed_is_described_again() {
    let mut run = page([
        box_node(LaidOutText {
            given: "first",
            laid_out: "",
            fails: false,
        })
        .label("text"),
        leaf("beside"),
    ]);
    assert_eq!(labels(&run), ["first", "beside"]);

    let text = run.id("text");
    update_render_object::<LaidOutText>(run.owner_mut(), text, |text| {
        text.given = "second";
        text.fails = true;
        flui_rendering::RenderUpdateImpact::LAYOUT
    });
    run.pump();
    assert_eq!(labels(&run), ["second", "beside"]);
}

/// Runs `edit` with a host that fails to wake: the edit is made, and its panic
/// is the caller's.
#[track_caller]
fn while_the_host_fails_to_wake(run: &mut FrameRun, edit: impl FnOnce(&mut FrameRun)) {
    run.owner_mut()
        .set_on_need_visual_update(|| panic!("the host failed to wake"));
    let failure = flui_foundation::panic::catch(|| edit(run));
    assert!(failure.is_err(), "the host's panic is the caller's");
    run.owner_mut().set_on_need_visual_update(|| {});
}

/// An update marks its node for paint and for semantics. The host is woken
/// after both, so a wake that fails loses neither, and the node, which has its
/// new place already, is described there by the next pass.
#[test]
fn an_update_whose_wake_failed_is_described_by_the_next_pass() {
    let mut run = page([
        box_node(RenderTransform::new(Matrix4::IDENTITY))
            .label("moved")
            .child(leaf("a")),
        leaf("b"),
    ]);
    let (_, before) = published(&run, "a");

    while_the_host_fails_to_wake(&mut run, |run| {
        move_to(run, "moved", Matrix4::translation(30.0, 0.0, 0.0));
    });
    relabel(&mut run, "b", "edited");
    run.pump();
    let (_, after) = published(&run, "a");
    assert_eq!(after, before.translate_offset(Offset::new(30.0, 0.0)));
    assert_eq!(labels(&run), ["a", "edited"]);
}

/// A child that changes parents marks both, and a host that fails to wake
/// costs the one it left nothing.
#[test]
fn a_child_whose_move_failed_to_wake_the_host_leaves_its_old_parent() {
    let moves: [fn(&mut FrameRun, [RenderId; 5]); 2] = [
        |run, [_, b, b1, b2, a1]| {
            run.owner_mut().set_render_children(b, &[b1, b2, a1]);
        },
        |run, [_, b, b1, b2, a1]| {
            run.owner_mut()
                .edit_render_children(|edit| edit.set_children(b, &[b1, b2, a1]));
        },
    ];
    for change in moves {
        let mut run = page([group("a", ["a1", "a2"]), group("b", ["b1", "b2"])]);
        let ids = ["a", "b", "b1", "b2", "a1"].map(|name| run.id(name));
        while_the_host_fails_to_wake(&mut run, |run| change(run, ids));
        run.pump();
        assert_eq!(labels(&run), ["a2", "b1", "b2", "a1"]);
    }
}

/// A child that keeps its place in the set is described again when it moved: the record of a
/// kept subtree holds the whole position its host stamped. A separator has no place in the set
/// at any index.
#[test]
fn a_kept_subtree_whose_lazy_slot_moved_is_assembled_again() {
    let stamp = |run: &mut FrameRun, slot: LazySlot| {
        let row = run.id("row");
        let _none = run
            .owner_mut()
            .update_parent_data(row, |data| {
                slot.stamp(data);
                RenderUpdateImpact::NONE
            })
            .expect("the row is live");
        mark(run, "root");
        run.pump();
        walked(run)
    };
    let cell = |row| LazySlot::Cell(CellIndex { row, column: 2 });
    let separator = |index| LazySlot::Index(SliverSlot::unindexed(index));
    for [first, moved] in [[cell(0), cell(1)], [separator(3), separator(5)]] {
        let mut run = page([group("row", ["a", "b"])]);
        stamp(&mut run, first);
        assert_eq!(
            stamp(&mut run, first),
            (1, 1),
            "{first:?} stands: the row is kept"
        );
        assert_eq!(
            stamp(&mut run, moved),
            (2, 2),
            "the row is described at {moved:?}, and its leaves are kept"
        );
    }
}

/// No pass runs for a change that marks nothing, so none compares the two trees: the check of what
/// is published finds it, and passes once the change is marked and published, or still waits.
///
/// Red-check: publish what was walked instead of what was published.
/// ```diff
/// src/pipeline/owner/semantics/full_walk_check.rs
/// -        (owner, &published(owner)),
/// +        (owner, &published(&full)),
/// ```
#[test]
fn a_change_that_marked_nothing_is_found_in_what_is_published() {
    let mut run = page([leaf("before"), leaf("beside")]);
    assert_eq!(run.owner_mut().stale_semantics(), None);

    let changed = run.id("before");
    edit_render_object::<SemanticsLeaf, _>(run.owner_mut(), changed, |leaf| {
        leaf.label = Some("after");
    });
    let found = run
        .owner_mut()
        .stale_semantics()
        .expect("the leaf says another name than was published");
    assert!(
        found.contains("before") && found.contains("after"),
        "both names are told: {found}"
    );

    run.owner_mut().mark_needs_semantics(changed);
    assert_eq!(run.owner_mut().stale_semantics(), None);
    run.pump();
    assert_eq!(run.owner_mut().stale_semantics(), None);
}

/// A change that waits for its layout is not stale: the layout marks what it moves.
#[test]
fn a_size_that_waits_for_its_layout_is_not_stale() {
    let mut run = page([leaf("grown"), leaf("beside")]);
    let grown = run.id("grown");
    edit_render_object::<SemanticsLeaf, _>(run.owner_mut(), grown, |leaf| {
        leaf.side = 30.0;
        leaf.label = Some("larger");
    });
    run.owner_mut().mark_needs_layout(grown);
    assert_eq!(run.owner_mut().stale_semantics(), None);
}

/// A tree no pass could publish is told too, not taken for one that holds.
#[test]
fn regions_that_came_to_share_a_key_unmarked_are_told() {
    let region = || {
        SemanticsRegion::new(
            SemanticsRegionKey(1),
            Rect::from_xywh(0.0, 0.0, 10.0, 10.0),
            labelled("region"),
        )
    };
    let host = SemanticsContainer {
        side: Some(40.0),
        regions: vec![region()],
        ..SemanticsContainer::default().with_boundary()
    };
    let mut run = page([box_node(host).label("host")]);
    assert_eq!(run.owner_mut().stale_semantics(), None);
    let id = run.id("host");
    edit_render_object::<SemanticsContainer, _>(run.owner_mut(), id, |host| {
        host.regions.push(region());
    });
    let told = run.owner_mut().stale_semantics();
    let told = told.expect("two regions of one host share a key");
    assert!(told.contains("refused"), "{told}");
}
