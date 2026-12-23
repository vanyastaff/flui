use flui_foundation::geometry::{AxisDirection, EdgeInsets, Size};
use flui_objects::{RenderColoredBox, RenderPadding, RenderSliverToBoxAdapter, RenderViewport};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::protocol::{BoxProtocol, SliverProtocol};
use flui_rendering::testing::SceneHost;
use flui_rendering::{pipeline::PipelineOwner, storage::RenderNode, testing::raw_tree};

fn clear_node_dirty_flags(owner: &mut PipelineOwner, id: flui_foundation::RenderId) {
    assert!(owner.render_tree().contains(id), "inserted render node");
    raw_tree::clear_dirty_flags(owner, id);
}

pub(crate) fn pure_reorder_marks_layout_only() {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let parent = owner.set_root_render_object(Box::new(RenderColoredBox::red(10.0, 10.0)));
    owner.set_semantics_enabled(true);
    let first = owner
        .insert_child_render_object(parent, Box::new(RenderColoredBox::blue(5.0, 5.0)))
        .expect("first child insertion");
    let second = owner
        .insert_child_render_object(parent, Box::new(RenderColoredBox::green(5.0, 5.0)))
        .expect("second child insertion");
    owner.clear_all_dirty_nodes();
    for id in [parent, first, second] {
        clear_node_dirty_flags(&mut owner, id);
    }

    owner.note_render_children_reordered(parent);

    assert_eq!(owner.queued_for_layout().len(), 1);
    assert_eq!(owner.queued_for_layout()[0], parent);
    assert_eq!(owner.queued_for_compositing_bits(), []);
    assert_eq!(owner.queued_for_semantics(), []);
    assert_eq!(owner.queued_for_paint(), []);
}

/// A subtree built top-down under a parent that is on screen queues the parent's work and none of
/// its own nodes', whichever protocol each has. The parent's next frame serves that one entry of
/// each queue, and lays out and paints every node once.
#[test]
fn a_subtree_built_under_a_parent_queues_the_parent_alone() {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let viewport =
        owner.set_root_render_object(Box::new(RenderViewport::new(AxisDirection::TopToBottom)));
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(100.0, 100.0))));
    let mut scene = SceneHost::new();
    scene.run_frame(&mut owner).expect("the empty viewport");

    let adapter = owner
        .insert_child_render_object::<SliverProtocol>(
            viewport,
            Box::new(RenderSliverToBoxAdapter::new()),
        )
        .expect("a sliver under the viewport");
    let padding = owner
        .insert_child_render_object::<BoxProtocol>(
            adapter,
            Box::new(RenderPadding::new(EdgeInsets::all(4.0))),
        )
        .expect("a box under the sliver");
    let filled = owner
        .insert_child_render_object::<BoxProtocol>(
            padding,
            Box::new(RenderColoredBox::red(10.0, 10.0)),
        )
        .expect("a box under the box");

    assert_eq!(owner.queued_for_layout(), [viewport]);
    assert_eq!(owner.queued_for_paint(), []);
    assert_eq!(owner.queued_for_compositing_bits(), [viewport]);
    let before = owner.counters();
    scene.run_frame(&mut owner).expect("the built subtree");
    let work = owner.counters().since(before);
    assert_eq!(
        (work.layout_roots, work.nodes_laid_out, work.nodes_painted),
        (1, 4, 4),
        "one layout entry, and the viewport and its three descendants laid out and painted"
    );
    assert!(
        laid_out(&owner, &[viewport, adapter, padding, filled]).is_empty(),
        "no node is left in need of layout"
    );
}

/// An insertion whose wake of the host panics takes the node back out before the panic goes on:
/// the caller never learns its id. The parent keeps its marks and its queue entries, so the next
/// frame lays it out without the child; a node with no parent leaves nothing queued.
#[test]
fn an_insertion_whose_wake_panics_leaves_no_node() {
    let insertions: [fn(&mut PipelineOwner, flui_foundation::RenderId, RenderColoredBox); 2] = [
        |owner, parent, child| {
            let _ = owner.insert_child_render_object::<BoxProtocol>(parent, Box::new(child));
        },
        |owner, _, node| {
            let _ = owner.insert::<BoxProtocol>(Box::new(node));
        },
    ];
    for (insertion, under_parent) in insertions.into_iter().zip([true, false]) {
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let root = owner.set_root_render_object(Box::new(RenderPadding::new(EdgeInsets::all(4.0))));
        owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(100.0, 100.0))));
        let mut scene = SceneHost::new();
        scene.run_frame(&mut owner).expect("the childless root");
        owner.set_on_need_visual_update(|| panic!("host wake"));

        let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            insertion(&mut owner, root, RenderColoredBox::red(10.0, 10.0));
        }))
        .expect_err("the panic of the wake goes on");

        assert_eq!(
            flui_foundation::panic::payload_text(payload.as_ref()),
            Some("host wake")
        );
        assert_eq!(owner.render_tree().len(), 1, "only the root is left");
        assert_eq!(owner.render_tree().children(root), []);
        let queued = if under_parent { vec![root] } else { vec![] };
        assert_eq!(owner.queued_for_layout(), queued);
        assert_eq!(owner.queued_for_compositing_bits(), queued);
        assert_eq!(owner.queued_for_paint(), []);
        owner.set_on_need_visual_update(|| {});
        scene.run_frame(&mut owner).expect("the root alone");
        assert!(!owner.has_dirty_nodes(), "the frame served what was queued");
    }
}

/// A root over two holders, `left` with two children and `right` with one,
/// every dirty mark cleared.
struct Holders {
    owner: PipelineOwner,
    root: flui_foundation::RenderId,
    left: flui_foundation::RenderId,
    right: flui_foundation::RenderId,
    left_children: [flui_foundation::RenderId; 2],
    right_child: flui_foundation::RenderId,
}

fn holders() -> Holders {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let root = owner.set_root_render_object(Box::new(RenderColoredBox::red(40.0, 40.0)));
    owner.set_semantics_enabled(true);
    let child = |owner: &mut PipelineOwner, parent| {
        owner
            .insert_child_render_object(parent, Box::new(RenderColoredBox::blue(5.0, 5.0)))
            .expect("BUG: the parent is live")
    };
    let left = child(&mut owner, root);
    let right = child(&mut owner, root);
    let left_children = [child(&mut owner, left), child(&mut owner, left)];
    let right_child = child(&mut owner, right);
    owner.clear_all_dirty_nodes();
    for id in [root, left, right, right_child]
        .into_iter()
        .chain(left_children)
    {
        clear_node_dirty_flags(&mut owner, id);
    }
    Holders {
        owner,
        root,
        left,
        right,
        left_children,
        right_child,
    }
}

/// Which of `ids` carry the mark `flag` reads, in the order given. A mark
/// queues the node it climbs to (here the tree's root), so the node's own
/// flag is what tells which parent a batch marked.
fn flagged(
    owner: &PipelineOwner,
    ids: &[flui_foundation::RenderId],
    flag: impl Fn(&RenderNode) -> bool,
) -> Vec<flui_foundation::RenderId> {
    ids.iter()
        .copied()
        .filter(|&id| flag(owner.render_tree().get(id).expect("BUG: the node is live")))
        .collect()
}

/// Which of `ids` need layout.
fn laid_out(
    owner: &PipelineOwner,
    ids: &[flui_foundation::RenderId],
) -> Vec<flui_foundation::RenderId> {
    flagged(owner, ids, RenderNode::needs_layout)
}

/// Which of `ids` need their compositing bits updated: the parents that
/// gained or lost a child.
fn rebits(
    owner: &PipelineOwner,
    ids: &[flui_foundation::RenderId],
) -> Vec<flui_foundation::RenderId> {
    flagged(owner, ids, RenderNode::needs_compositing_bits_update)
}

/// A batch marks a parent whose children were only reordered for layout, and
/// a parent that gained a child, and the one that lost it, for layout,
/// compositing bits and semantics. An edit that changes nothing answers so
/// and marks nothing.
#[test]
fn a_batch_marks_each_parent_it_changed_by_what_changed() {
    let Holders {
        mut owner,
        root,
        left,
        right,
        left_children: [first, second],
        right_child,
    } = holders();
    let answers = owner.edit_render_children(|edit| {
        [
            edit.set_children(left, &[second, first, right_child]),
            edit.set_children(root, &[left, right]),
        ]
    });
    assert_eq!(
        answers,
        [true, false],
        "the second edit leaves the list as it was"
    );
    assert_eq!(laid_out(&owner, &[left, right]), [left, right]);
    assert_eq!(rebits(&owner, &[left, right]), [left, right]);

    let Holders {
        mut owner,
        left,
        right,
        left_children: [first, second],
        ..
    } = holders();
    owner.edit_render_children(|edit| edit.set_children(left, &[second, first]));
    assert_eq!(laid_out(&owner, &[left, right]), [left]);
    assert_eq!(rebits(&owner, &[left, right]), []);
}

/// A batch that detaches a child marks the parent it left as having lost a
/// child, and leaves the child a root.
#[test]
fn a_batch_that_detaches_a_child_marks_the_parent_it_left() {
    let Holders {
        mut owner,
        left,
        right,
        left_children: [first, second],
        ..
    } = holders();
    owner.edit_render_children(|edit| edit.detach_child(left, first));
    assert_eq!(owner.render_tree().parent(first), None);
    assert_eq!(owner.render_tree().children(left), [second]);
    assert_eq!(laid_out(&owner, &[left, right]), [left]);
    assert_eq!(rebits(&owner, &[left, right]), [left]);
}

/// A batch marks only the parents it changed: the parents an earlier batch
/// marked are not marked again.
#[test]
fn a_batch_does_not_mark_the_parents_of_the_batch_before_it() {
    let Holders {
        mut owner,
        left,
        right,
        left_children: [first, _],
        right_child,
        ..
    } = holders();
    owner.edit_render_children(|edit| edit.detach_child(left, first));
    owner.clear_all_dirty_nodes();
    for id in [left, right] {
        clear_node_dirty_flags(&mut owner, id);
    }
    owner.edit_render_children(|edit| edit.set_children(right, &[right_child, first]));
    assert_eq!(laid_out(&owner, &[left, right]), [right]);
    assert_eq!(rebits(&owner, &[left, right]), [right]);
}
