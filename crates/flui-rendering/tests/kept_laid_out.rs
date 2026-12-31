//! What a layout went through and left as it was (ADR-0483 §2): a node that says nothing of itself and
//! holds its children where they were stands with them, so a label that changes in a long page costs
//! the pass what is above it alone.
//!
//! As in `kept_semantics`, each pass that keeps a subtree is also compared with a walk of the
//! whole tree.

use flui_foundation::geometry::{Offset, Rect, Size};
use flui_objects::{RenderConstrainedBox, RenderFlex, RenderPadding, RenderTransform};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::layout::Mounted;
use flui_rendering::testing::{FrameRun, Probe as _, TreeNode, box_node, edit_render_object};

use crate::kept_semantics::{
    down, edit_container, labels, leaf, mark, move_to, page, published, relabel, walked,
};
use crate::semantics_assembly::{SemanticsContainer, SemanticsLeaf};

const ROWS: [[&str; 2]; 12] = [
    ["a1", "a2"],
    ["b1", "b2"],
    ["c1", "c2"],
    ["d1", "d2"],
    ["e1", "e2"],
    ["f1", "f2"],
    ["g1", "g2"],
    ["h1", "h2"],
    ["i1", "i2"],
    ["j1", "j2"],
    ["k1", "k2"],
    ["l1", "l2"],
];

/// A column of a fixed size, which a layout inside it does not leave, over rows of two leaves: a
/// layout of a leaf goes through its padding, its row and the column.
fn column() -> TreeNode {
    let rows = ROWS.map(|leaves| {
        let leaves =
            leaves.map(|name| box_node(Mounted::new(RenderPadding::all(1.0))).child(leaf(name)));
        let row = box_node(Mounted::new(RenderFlex::row()));
        leaves.into_iter().fold(row, TreeNode::child)
    });
    let column = box_node(Mounted::new(RenderFlex::column())).label("column");
    let column = rows.into_iter().fold(column, TreeNode::child);
    box_node(Mounted::new(RenderConstrainedBox::new(
        BoxConstraints::tight(Size::new(100.0, 200.0)),
    )))
    .child(column)
}

/// "holder", which clips, over "moved", which moves what it holds: "pane" alone, and in it "shifted",
/// over the column and a leaf, a leaf beside it and one that says nothing. A layout moves and cuts what
/// the two hold.
fn moving_page() -> FrameRun {
    let shifted = box_node(SemanticsContainer::default()).label("shifted");
    let shifted = shifted.child(column()).child(leaf("deep"));
    let pane = box_node(SemanticsContainer::default()).label("pane");
    let blank = box_node(SemanticsLeaf::new(10.0)).label("blank");
    let pane = pane.child(shifted).child(leaf("aside")).child(blank);
    let frame = box_node(SemanticsContainer::default()).label("frame");
    let moved = box_node(Mounted::new(RenderTransform::new(down(0.0)))).label("moved");
    let holder = box_node(SemanticsContainer::default()).label("holder");
    page([holder.child(moved.child(frame.child(pane))), leaf("beside")])
}

/// Changes what `name` hands to its children by a layout alone.
fn arrange(run: &mut FrameRun, name: &'static str, edit: impl FnOnce(&mut SemanticsContainer)) {
    let id = run.id(name);
    edit_render_object::<SemanticsContainer, _>(run.owner_mut(), id, edit);
    run.owner_mut().mark_needs_layout(id);
}

fn shown_down_to(bottom: f64) -> Rect<f64> {
    Rect::from_ltrb(0.0, -100.0, 200.0, bottom)
}

fn lay_out(run: &mut FrameRun, name: &'static str, side: f64) {
    let id = run.id(name);
    edit_render_object::<SemanticsLeaf, _>(run.owner_mut(), id, |leaf| leaf.side = side);
    run.owner_mut().mark_needs_layout(id);
}

/// A leaf that is laid out at the size it had is described with what is above it in its row, from the
/// second time on; the rows beside it are not described, and the page keeps its node.
///
/// Red-check: take no column for one that stands.
/// ```diff
/// src/pipeline/owner/semantics/laid_out.rs
/// -        presented == self.presented.len()
/// +        false
/// ```
#[test]
fn a_label_laid_out_where_it_was_costs_nothing_beside_it() {
    let mut run = page([column()]);
    for label in ["one", "two", "three"] {
        relabel(&mut run, "c1", label);
        lay_out(&mut run, "c1", 10.0);
        run.pump();
    }
    // The root, the box, the column, the row, the padding and the leaf.
    assert_eq!(walked(&run), (6, 0));
    assert_eq!(labels(&run)[3..6], ["b2", "three", "c2"]);
}

/// A page over "pane", which was laid out as it is twice, so that how it holds what is in it
/// is noted; beside it stands "beside".
fn noted_pane(children: [TreeNode; 2]) -> FrameRun {
    let pane = box_node(SemanticsContainer::default()).label("pane");
    let mut run = page([
        children.into_iter().fold(pane, TreeNode::child),
        leaf("beside"),
    ]);
    for _ in 0..2 {
        arrange(&mut run, "pane", |_| {});
        run.pump();
    }
    run
}

/// Children that a layout moves and the next one moves back are published where they now are: the
/// record of each has the first place alone, since a child that only moved is kept with its record.
///
/// Red-check: do not ask where a child stood.
/// ```diff
/// src/pipeline/owner/semantics/laid_out.rs
/// -            if self.presented.get(presented) != Some(&(child_id, at)) {
/// +            if self.presented.get(presented).map(|&(id, _)| id) != Some(child_id) {
/// ```
#[test]
fn children_moved_and_moved_back_are_published_where_they_are() {
    let mut run = noted_pane([leaf("first"), leaf("second")]);
    for to in [1.0, 0.0, 1.0, 0.0] {
        arrange(&mut run, "pane", |pane| {
            pane.child_offset = Some(Offset::new(0.0, to));
        });
        run.pump();
        assert_eq!(published(&run, "second").1.top(), to);
    }
}

/// A page that moves back takes with it what moved in it as far the other way, so what is in it stands
/// where the last tree has it though the page does not. What the page's record says of it is from
/// before both moves.
///
/// Red-check: take the record's word for where the page stands.
/// ```diff
/// src/pipeline/owner/semantics/kept.rs
/// -                && record.is_shown_at(self.at(), last.arena)
/// +                && record.is_in(last.arena)
/// ```
#[test]
fn what_moves_against_its_page_is_published_where_it_stands() {
    let holds = |name| box_node(SemanticsContainer::default()).label(name);
    let pane = holds("pane").child(leaf("a")).child(leaf("b"));
    let mut run = page([
        holds("page").child(holds("frame").child(pane)),
        leaf("beside"),
    ]);
    // The page alone moves in the third step, so what it holds is kept with its record.
    let steps = [
        (0.0, Some(0.0)),
        (0.0, Some(0.0)),
        (20.0, None),
        (0.0, Some(20.0)),
    ];
    for (page, pane) in steps {
        for (name, to) in [("page", Some(page)), ("pane", pane)] {
            let Some(to) = to else { continue };
            arrange(&mut run, name, |it| {
                it.child_offset = Some(Offset::new(0.0, to));
            });
        }
        run.pump();
        assert_eq!(published(&run, "a").1.top(), page + pane.unwrap_or(0.0));
    }
}

/// Layouts that went through more nodes than are told one by one leave none of them out: the page is
/// described as they left it.
///
/// Red-check: forget that the layouts are not known.
/// ```diff
/// src/pipeline/scheduler.rs
/// -            _ => self.are_known = false,
/// +            _ => {}
/// ```
#[test]
fn a_layout_of_the_whole_page_is_published() {
    let mut run = moving_page();
    for to in [0.0, 0.0, 13.0] {
        arrange(&mut run, "shifted", |it| {
            it.child_offset = Some(Offset::new(0.0, to));
        });
        for name in ROWS.as_flattened() {
            lay_out(&mut run, name, 10.0 + to);
        }
        run.pump();
        assert_eq!(published(&run, "a1").1.top(), 1.0 + to);
        assert_eq!(published(&run, "a1").1.height(), 10.0 + to);
    }
}

/// Two children that stand in one place change their order by a layout alone, which leaves each as
/// it was.
///
/// Red-check: ask of a node only how many children it presents.
/// ```diff
/// src/pipeline/owner/semantics/laid_out.rs
/// -            if self.presented.get(presented) != Some(&(child_id, at)) {
/// +            if self.presented.len() <= presented {
/// ```
#[test]
fn children_that_changed_places_are_read_in_their_new_order() {
    let mut run = noted_pane([leaf("first"), leaf("second")]);
    let order = [run.id("second"), run.id("first")];
    let pane = run.id("pane");
    run.owner_mut()
        .edit_render_children(|edit| edit.set_children(pane, &order));
    run.pump();
    assert_eq!(labels(&run), ["second", "first", "beside"]);
}

/// A node shows another of its children than it did, one that says nothing.
#[test]
fn a_child_shown_in_place_of_another_takes_its_node_away() {
    let blank = box_node(SemanticsLeaf::new(10.0)).label("blank");
    let mut run = noted_pane([leaf("button"), blank]);
    for (shown, expected) in [
        (1..2, &["beside"][..]),
        (0..1, &["button", "beside"]),
        (1..2, &["beside"]),
    ] {
        arrange(&mut run, "pane", |pane| pane.lays_out = Some(shown));
        run.pump();
        assert_eq!(labels(&run), expected);
    }
}

/// A clip that goes and comes back by layouts alone cuts each child as it did, also one whose record
/// is from another clip than its neighbour's.
///
/// Red-check: compare the clips of the first child for all of them.
/// ```diff
/// src/pipeline/owner/semantics/kept.rs
/// -            self.is_under_what_was_recorded(record)
/// +            self.shared.is_some()
/// ```
#[test]
fn a_clip_that_came_back_cuts_every_child_again() {
    let mut run = noted_pane([leaf("first"), leaf("second")]);
    for bottom in [15.0, 500.0, 15.0] {
        arrange(&mut run, "pane", |pane| {
            pane.spacing = 10.0;
            pane.paint_clip = Some(shown_down_to(bottom));
        });
        run.pump();
        assert_eq!(published(&run, "second").1.bottom(), bottom.min(20.0));
    }
}

/// A leaf without a label that a layout gives a size has a node once a clip hides it, as it has where
/// it had the size from the start.
///
/// Red-check: let a node stand at any size.
/// ```diff
/// src/pipeline/owner/semantics/laid_out.rs
/// -        if self.rect != rect {
/// +        if false {
/// ```
#[test]
fn a_leaf_that_grew_from_nothing_is_hidden_with_its_page() {
    let blank = box_node(SemanticsLeaf::new(0.0)).label("blank");
    let pane = SemanticsContainer {
        spacing: 30.0,
        ..SemanticsContainer::default()
    };
    let pane = box_node(pane).label("pane");
    let moved = box_node(Mounted::new(RenderTransform::new(down(0.0)))).label("moved");
    let moved = moved.child(pane.child(leaf("first")).child(blank));
    let holder = box_node(SemanticsContainer::default()).label("holder");
    let mut run = page([holder.child(moved), leaf("beside")]);
    edit_container(&mut run, "holder", |holder| {
        holder.paint_clip = Some(shown_down_to(60.0));
        holder.semantics_clip = Some(shown_down_to(500.0));
    });
    for side in [0.0, 0.0, 10.0] {
        lay_out(&mut run, "blank", side);
        run.pump();
    }
    move_to(&mut run, "moved", down(40.0));
    run.pump();
}

/// Layouts at random, of leaves at the size they had and at others and of the nodes that hold them,
/// which then move, cut and leave out what they hold, in a page that moves and is marked in between:
/// each pass publishes what a walk of the whole tree does.
///
/// Red-check: let a node stand whose child is under another clip.
/// ```diff
/// src/pipeline/owner/semantics/laid_out.rs
/// -            if !place.is_as_recorded(last) {
/// +            if false {
/// ```
///
/// Red-check: let a node stand that cuts its only child elsewhere.
/// ```diff
/// src/pipeline/owner/semantics/laid_out.rs
/// -        self.surroundings.are_of(above)
/// +        true
/// ```
///
/// Red-check: let a node stand that left a child out.
/// ```diff
/// src/pipeline/owner/semantics/laid_out.rs
/// -        presented == self.presented.len()
/// +        true
/// ```
#[test]
fn layouts_at_random_are_what_a_whole_walk_publishes() {
    for seed in 0..200_u64 {
        let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        let mut next = |below: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state % below
        };
        // A few kinds of edit for each seed, so that one follows another of its kind.
        let kinds: [u64; 4] = std::array::from_fn(|_| next(17));
        let mut run = moving_page();
        for _ in 0..30 {
            for _ in 0..=next(2) {
                let leaf = ROWS[next(3) as usize][next(2) as usize];
                let holds = ["shifted", "frame", "holder", "pane"][next(4) as usize];
                match kinds[next(4) as usize] {
                    0 => {
                        let bottom = [35.0, 40.0, 60.0, 500.0][next(4) as usize];
                        edit_container(&mut run, "holder", |holder| {
                            holder.paint_clip = Some(shown_down_to(bottom));
                        });
                    }
                    1 => mark(
                        &mut run,
                        ["column", "blank", "blank", "moved"][next(4) as usize],
                    ),
                    2 => move_to(
                        &mut run,
                        "moved",
                        down([0.0, -13.0, 12.0][next(3) as usize]),
                    ),
                    3 => {
                        let to = Offset::new(0.0, [0.0, 13.0, -12.0][next(3) as usize]);
                        arrange(&mut run, holds, |it| it.child_offset = Some(to));
                    }
                    4 => {
                        let bottom = [35.0, 60.0, 500.0][next(3) as usize];
                        arrange(&mut run, holds, |it| {
                            it.paint_clip = Some(shown_down_to(bottom));
                        });
                    }
                    5 => {
                        let of =
                            [Some(0..1), Some(1..2), Some(0..2), None][next(4) as usize].clone();
                        arrange(&mut run, ["shifted", "pane"][next(2) as usize], |it| {
                            it.lays_out = of;
                        });
                    }
                    6 => lay_out(&mut run, leaf, [10.0, 12.0, 22.0][next(3) as usize]),
                    7 => lay_out(&mut run, "blank", [0.0, 0.0, 10.0][next(3) as usize]),
                    8 => {
                        let spacing = [0.0, 15.0][next(2) as usize];
                        arrange(&mut run, holds, |it| it.spacing = spacing);
                    }
                    9 => {
                        let id = run.id(["pane", "shifted"][next(2) as usize]);
                        let tree = run.owner().render_tree();
                        let mut order =
                            tree.get(id).expect("it is in the tree").children().to_vec();
                        order.rotate_left(1);
                        run.owner_mut()
                            .edit_render_children(|edit| edit.set_children(id, &order));
                    }
                    10 | 11 => relabel(&mut run, leaf, ["one", "two"][next(2) as usize]),
                    at => {
                        let id = run.id(if at < 14 { leaf } else { holds });
                        run.owner_mut().mark_needs_layout(id);
                    }
                }
            }
            run.pump();
        }
    }
}
