//! What the clips above a kept subtree leave of it (ADR-0483 §2): a subtree is kept only while they
//! leave the same of all it reaches, which may lie past the rects of its own nodes.
//!
//! As in `kept_semantics`, each pass that keeps a subtree is also compared with a walk of the
//! whole tree.

use flui_foundation::geometry::{Matrix4, Rect};
use flui_objects::{RenderFlex, RenderTransform};
use flui_rendering::layout::Mounted;
use flui_rendering::testing::{FrameRun, Probe, TreeNode, box_node};
use flui_semantics::{
    SemanticsAction, SemanticsActionHandler, SemanticsConfiguration, SemanticsRegion,
    SemanticsRegionKey,
};

use crate::kept_semantics::{
    down, edit_container, labels, leaf, mark, move_to, page, published, relabel, semantics, walked,
};
use crate::semantics_assembly::{SemanticsContainer, SemanticsLeaf, labelled};

pub(crate) type SetClip = fn(&mut SemanticsContainer);

/// The first hundred pixels, as paint clips them, as authored bounds do and as a viewport shows
/// them with a cache around.
pub(crate) const HUNDRED: [(&str, SetClip); 3] = [
    ("paint", |holder| {
        holder.paint_clip = Some(Rect::from_ltrb(0.0, 0.0, 200.0, 100.0));
    }),
    ("bounds", |holder| {
        holder.semantics_clip = Some(Rect::from_ltrb(0.0, 0.0, 200.0, 100.0));
    }),
    ("viewport", |holder| {
        holder.paint_clip = Some(Rect::from_ltrb(0.0, 0.0, 200.0, 100.0));
        holder.scroll_cache = Some(Rect::from_ltrb(0.0, -50.0, 200.0, 150.0));
    }),
];

pub(crate) fn moved(name: &'static str) -> TreeNode {
    box_node(Mounted::new(RenderTransform::new(Matrix4::IDENTITY))).label(name)
}

/// A box of no size with no node of its own over `children`, so that nothing of it hides how far
/// they reach.
fn no_node(children: impl IntoIterator<Item = TreeNode>) -> TreeNode {
    let between = SemanticsContainer::default().with_side(0.0);
    children
        .into_iter()
        .fold(box_node(between), TreeNode::child)
}

/// `child` in "content", which moves under the clip that `set` gives the holder.
pub(crate) fn under(set: SetClip, child: TreeNode) -> FrameRun {
    let mut holder = SemanticsContainer::default()
        .with_boundary()
        .with_side(200.0);
    set(&mut holder);
    page([
        box_node(holder)
            .label("holder")
            .child(moved("content").child(child)),
        leaf("beside"),
    ])
}

/// A node forty pixels high whose child was moved past its lower edge.
fn a_child_past_its_edge() -> TreeNode {
    box_node(
        SemanticsContainer::default()
            .with_boundary()
            .with_side(40.0),
    )
    .label("group")
    .child(moved("reaches").child(leaf("low")))
}

#[test]
fn a_node_whose_child_reaches_further_is_described_again_where_the_child_is_cut() {
    for (clip, set) in HUNDRED {
        let mut run = under(set, no_node([a_child_past_its_edge(), leaf("other")]));
        let mut at = (0.0, 0.0);
        // The child moves in its node, which lies where it did and looks the same from above but
        // for how far it reaches; then all of it moves.
        for (moved, to) in [
            ("content", 5.0),
            ("content", 6.0),
            // Past its node both times, so that the node hides it no better than before.
            ("reaches", 45.0),
            ("content", 7.0),
            ("reaches", 60.0),
            ("content", 35.0),
            ("reaches", 50.0),
            ("content", 45.0),
            ("content", 46.0),
            ("reaches", 20.0),
            ("content", 47.0),
            ("reaches", 48.0),
            ("content", 45.0),
        ] {
            move_to(&mut run, moved, down(to));
            run.pump();
            if moved == "content" {
                at.0 = to;
            } else {
                at.1 = to;
            }
            assert_eq!(published(&run, "group").1.height(), 40.0);
            assert_eq!(
                published(&run, "low").1.height(),
                (100.0_f64 - at.0 - at.1).min(10.0),
                "{clip}: what is left of the child, the content and the child moved to {at:?}"
            );
        }
    }
}

#[test]
fn a_region_past_the_rect_of_its_host_is_cut_where_it_reaches() {
    for (clip, set) in HUNDRED {
        let host = SemanticsContainer {
            regions: vec![SemanticsRegion::new(
                SemanticsRegionKey(1),
                Rect::from_ltrb(0.0, 60.0, 10.0, 70.0),
                labelled("region"),
            )],
            ..SemanticsContainer::default()
                .with_boundary()
                .with_side(40.0)
        };
        let mut run = under(set, no_node([box_node(host).label("host"), leaf("other")]));
        for (to, left) in [(5.0, 10.0), (35.0, 5.0), (36.0, 4.0), (20.0, 10.0)] {
            move_to(&mut run, "content", down(to));
            run.pump();
            let tree = semantics(&run).tree();
            let (region, _) = tree
                .iter()
                .find(|(_, node)| node.label() == Some("region"))
                .expect("the region has a node");
            let rect = tree.window_rect(region).expect("a found node is live");
            assert_eq!(
                rect.height(),
                left,
                "{clip}: what is left of the region moved to {to}"
            );
        }
    }
}

/// Of the two nodes a box gives the one above it, one moves out of that node's rect and one stays:
/// what clips them all is told to hold its children only while both lie inside.
#[test]
fn a_node_is_described_again_when_one_of_the_nodes_a_child_gave_it_left_its_rect() {
    let mut holder = SemanticsContainer::default()
        .with_boundary()
        .with_side(200.0);
    holder.paint_clip = Some(Rect::from_ltrb(0.0, 0.0, 200.0, 200.0));
    let group = SemanticsContainer::default()
        .with_boundary()
        .with_side(40.0);
    // Itself past the node above, so that the move changes nothing of how far it reaches.
    let two = box_node(SemanticsContainer::default().with_side(100.0))
        .child(moved("shifts").child(leaf("a")))
        .child(leaf("b"));
    let mut run = page([
        box_node(holder)
            .label("holder")
            .child(box_node(group).label("group").child(two).child(leaf("c")))
            .child(leaf("d")),
        leaf("beside"),
    ]);
    assert!(published(&run, "holder").0.clips_children());

    for (to, holds) in [(10.0, true), (60.0, false), (70.0, false), (20.0, true)] {
        move_to(&mut run, "shifts", down(to));
        run.pump();
        assert_eq!(
            published(&run, "holder").0.clips_children(),
            holds,
            "moved to {to}"
        );
    }
}

/// Nothing moved, and the clip widened by no more than rounding may add to an edge that did.
#[test]
fn a_node_a_clip_begins_to_show_is_described_however_little_the_clip_grew() {
    const NEGLIGIBLE: f64 = 1.0 / 1_048_576.0;
    let mut run = under(
        |holder| holder.paint_clip = Some(Rect::from_ltrb(0.0, 0.0, 200.0, 50.0 + NEGLIGIBLE)),
        no_node([moved("below").child(leaf("low")), leaf("other")]),
    );
    move_to(&mut run, "below", down(50.0));
    run.pump();
    assert_eq!(labels(&run), ["other", "beside"]);

    edit_container(&mut run, "holder", |holder| {
        holder.paint_clip = Some(Rect::from_ltrb(0.0, 0.0, 200.0, 50.0 + 2.0 * NEGLIGIBLE));
    });
    run.pump();
    assert_eq!(labels(&run), ["low", "other", "beside"]);
}

/// A clip below another reaches as far as its own rect, whatever lies under it.
#[test]
fn what_a_clip_below_another_leaves_is_cut_by_both() {
    for (clip, set) in HUNDRED {
        let mut inner = SemanticsContainer::default()
            .with_side(0.0)
            .with_child_offset(0.0, 30.0);
        inner.paint_clip = Some(Rect::from_ltrb(0.0, 0.0, 200.0, 40.0));
        let mut run = under(set, box_node(inner).label("inner").child(leaf("low")));
        for (to, left) in [(10.0, 10.0), (65.0, 5.0), (66.0, 4.0), (30.0, 10.0)] {
            move_to(&mut run, "content", down(to));
            run.pump();
            assert_eq!(
                published(&run, "low").1.height(),
                left,
                "{clip}: what is left of the child moved to {to}"
            );
        }
    }
}

/// A row past the edge of a scrollable and in its cache is cut by the bounds an author gave.
#[test]
fn a_row_in_a_scroll_cache_is_cut_by_the_bounds_above_the_scrollable() {
    let (_, bounds) = HUNDRED[1];
    let mut list = SemanticsContainer::default()
        .with_side(0.0)
        .with_child_offset(0.0, 60.0);
    list.paint_clip = Some(Rect::from_ltrb(0.0, 0.0, 200.0, 40.0));
    list.scroll_cache = Some(Rect::from_ltrb(0.0, 0.0, 200.0, 80.0));
    let mut run = under(bounds, box_node(list).label("list").child(leaf("cached")));
    for (to, left) in [(10.0, 10.0), (35.0, 5.0), (36.0, 4.0), (20.0, 10.0)] {
        move_to(&mut run, "content", down(to));
        run.pump();
        assert_eq!(
            published(&run, "cached").1.height(),
            left,
            "what is left of the row moved to {to}"
        );
    }
    move_to(&mut run, "content", down(45.0));
    run.pump();
    assert_eq!(labels(&run), ["beside"], "nothing is left of it");
}

/// Two clips that part leave nothing, which is no clip that came or went.
#[test]
fn a_row_two_clips_part_over_is_gone_until_they_meet() {
    let inner = SemanticsContainer {
        paint_clip: Some(Rect::from_ltrb(0.0, 0.0, 200.0, 40.0)),
        side: Some(0.0),
        ..Default::default()
    };
    let mut run = under(
        HUNDRED[0].1,
        box_node(inner)
            .label("inner")
            .child(leaf("row"))
            .child(leaf("other")),
    );
    for (to, shown) in [
        (10.0, true),
        (150.0, false),
        (160.0, false),
        (20.0, true),
        (150.0, false),
        (10.0, true),
    ] {
        move_to(&mut run, "content", down(to));
        run.pump();
        let read: &[&str] = if shown {
            &["row", "other", "beside"]
        } else {
            &["beside"]
        };
        assert_eq!(labels(&run), read, "moved to {to}");
    }
}

#[test]
fn a_clip_that_grew_or_shrank_at_one_edge_cuts_the_row_there_anew() {
    let mut run = under(
        |holder| holder.paint_clip = Some(Rect::from_ltrb(0.0, 4.0, 200.0, 8.0)),
        leaf("row"),
    );
    let row = |run: &FrameRun| {
        let rect = published(run, "row").1;
        (rect.top(), rect.bottom())
    };
    assert_eq!(row(&run), (4.0, 8.0));
    for (top, bottom) in [(4.0, 9.0), (3.0, 9.0), (2.0, 7.0), (2.0, 20.0), (6.0, 20.0)] {
        edit_container(&mut run, "holder", |holder| {
            holder.paint_clip = Some(Rect::from_ltrb(0.0, top, 200.0, bottom));
        });
        run.pump();
        assert_eq!(row(&run), (top, bottom.min(10.0)));
    }
    // The clip stands and the row moves under its near edge.
    move_to(&mut run, "content", down(1.0));
    run.pump();
    assert_eq!(row(&run), (6.0, 11.0));
    move_to(&mut run, "content", down(3.0));
    run.pump();
    assert_eq!(row(&run), (6.0, 13.0));
}

/// A reveal scrolls to the whole of a row, whatever the clip leaves of it.
#[test]
fn a_row_that_is_cut_is_revealed_whole() {
    let mut run = under(HUNDRED[0].1, leaf("row"));
    let revealed = |run: &FrameRun| {
        let tree = semantics(run).tree();
        let id = tree
            .find_by_accessibility_id(run.id("row").into())
            .expect("the row has a node");
        let whole = tree.window_reveal_rect(id).expect("a found node is live");
        (whole.top(), whole.height())
    };
    for to in [94.0, 95.0, 93.0] {
        move_to(&mut run, "content", down(to));
        run.pump();
        assert_eq!(published(&run, "row").1.height(), 100.0 - to);
        assert_eq!(revealed(&run), (to, 10.0));
    }
    // One described again in its place is as whole as it was.
    relabel(&mut run, "row", "renamed");
    run.pump();
    assert_eq!(revealed(&run), (93.0, 10.0));
}

/// A clip that grows over a whole row leaves the row's rect as it was, and the node above, which
/// clips its children while one of them is past the clip, is described again.
#[test]
fn a_node_is_described_again_when_the_clip_uncovers_a_whole_child() {
    let mut clip = SemanticsContainer::default().with_side(200.0);
    clip.paint_clip = Some(Rect::from_ltrb(0.0, 0.0, 200.0, 50.0));
    // A row past the clip is published where something above it can scroll it into view.
    let mut reveals = SemanticsConfiguration::new();
    reveals.add_action(
        SemanticsAction::ScrollIntoView,
        SemanticsActionHandler::new(|_| {}),
    );
    let outer = SemanticsContainer::default()
        .with_configuration(reveals)
        .with_boundary()
        .with_side(200.0);
    let mut run = page([
        box_node(outer).label("outer").child(
            box_node(clip)
                .label("clip")
                .child(leaf("top"))
                .child(moved("below").child(leaf("low"))),
        ),
        leaf("beside"),
    ]);
    move_to(&mut run, "below", down(60.0));
    run.pump();
    assert!(published(&run, "outer").0.clips_children());
    let low = published(&run, "low").1;

    for (bottom, clips) in [(100.0, false), (50.0, true)] {
        edit_container(&mut run, "clip", |holder| {
            holder.paint_clip = Some(Rect::from_ltrb(0.0, 0.0, 200.0, bottom));
        });
        run.pump();
        assert_eq!(published(&run, "low").1, low, "the row stands");
        assert_eq!(
            published(&run, "outer").0.clips_children(),
            clips,
            "the clip ends at {bottom}"
        );
    }
}

/// `child` in "content" beside a row, in a viewport a hundred pixels high with a cache of fifty
/// around, under a node that can scroll to what is in it.
pub(crate) fn revealable(child: TreeNode) -> FrameRun {
    under(
        |holder| {
            let mut reveals = SemanticsConfiguration::new();
            reveals.add_action(
                SemanticsAction::ScrollIntoView,
                SemanticsActionHandler::new(|_| {}),
            );
            *holder = std::mem::take(holder).with_configuration(reveals);
            HUNDRED[2].1(holder);
        },
        no_node([child, leaf("other")]),
    )
}

/// A row of a scrollable that an edge of the window or of the scroll cache cuts keeps its node, and
/// only what the window leaves of it is told anew: the pass describes what is above the row alone.
///
/// Red-check: walk a row the window's edge cuts.
/// ```diff
/// src/pipeline/owner/semantics/kept.rs
/// -            revealable.then_some(Holds::ButForPaintClip)
/// +            None
/// ```
///
/// Red-check: let the edge of the cache cut a row that can be scrolled to.
/// ```diff
/// src/pipeline/owner/semantics/clips.rs
/// -        (revealable || clip_stands(self.cache, then.cache, &reach.held, moved))
/// +        clip_stands(self.cache, then.cache, &reach.held, moved)
/// ```
///
/// Red-check: leave the cut row the rect it had.
/// ```diff
/// src/pipeline/owner/semantics/kept.rs
/// -                        kept.is_cut_anew = true;
/// ```
#[test]
fn a_row_an_edge_cuts_keeps_its_node() {
    let mut run = revealable(leaf("row"));
    move_to(&mut run, "content", down(50.0));
    run.pump();
    let id = |run: &FrameRun| {
        let tree = semantics(run).tree();
        tree.find_by_accessibility_id(run.id("row").into())
            .expect("the row has a node")
    };
    let node = id(&run);
    for (to, left) in [
        (93.0, 7.0),
        (95.0, 5.0),
        (145.0, 10.0),
        (147.0, 10.0),
        (160.0, 10.0),
        (99.0, 1.0),
        (20.0, 10.0),
        (-4.0, 6.0),
    ] {
        move_to(&mut run, "content", down(to));
        run.pump();
        assert_eq!(
            walked(&run),
            (3, 1),
            "moved to {to}: the root, the holder and the content are described, the rows are not"
        );
        assert_eq!(id(&run), node);
        assert_eq!(published(&run, "row").1.height(), left, "moved to {to}");
    }
    // The records made of the cut rows hold as those of a walk do.
    move_to(&mut run, "content", down(-5.0));
    run.pump();
    relabel(&mut run, "row", "renamed");
    run.pump();
    assert_eq!(published(&run, "row").1.height(), 5.0);
}

/// Where more than the clip above decides what is left of a row, one an edge cuts is described
/// again, and what is left of it is right: a node with a child, one under a clip of its own, one with
/// a region, one that took in what is painted past it, and one that took in a label of no area, which no
/// clip narrows.
///
/// Red-check: cut every row in place.
/// ```diff
/// src/pipeline/owner/semantics/kept.rs
/// -                holds == Holds::Whole || self.nodes.iter().all(|node| node.facts.follows_clips)
/// +                holds == Holds::Whole || self.nodes.len() < 9
/// ```
///
/// Red-check: take a label of no area for one the clips cut with its row.
/// ```diff
/// src/pipeline/owner/semantics.rs
/// -                        && !is_nothing(&pending.reveal_rect);
/// +                        && (true || !is_nothing(&pending.reveal_rect));
/// ```
#[test]
fn a_row_with_more_to_cut_than_its_rect_is_described_again() {
    let clipped = SemanticsContainer {
        paint_clip: Some(Rect::from_ltrb(0.0, 0.0, 200.0, 6.0)),
        ..SemanticsContainer::default().with_side(40.0)
    };
    let with_region = SemanticsContainer {
        regions: vec![SemanticsRegion::new(
            SemanticsRegionKey(1),
            Rect::from_ltrb(0.0, 30.0, 10.0, 36.0),
            labelled("region"),
        )],
        ..SemanticsContainer::default()
            .with_boundary()
            .with_side(40.0)
    };
    let around = SemanticsContainer::default()
        .with_boundary()
        .with_side(10.0);
    let took_in = SemanticsContainer::default()
        .with_boundary()
        .with_side(10.0)
        .with_child_offset(0.0, 20.0);
    let rows = [
        ("a node with a child", a_child_past_its_edge()),
        ("a clip of its own", box_node(clipped).child(leaf("row"))),
        ("a region", box_node(with_region)),
        (
            "a label of no area",
            box_node(around).child(box_node(SemanticsLeaf::new(0.0).with_label("inside"))),
        ),
        (
            "ink past it",
            box_node(took_in).child(box_node(SemanticsLeaf::new(10.0).with_label("inside"))),
        ),
    ];
    for (name, row) in rows {
        let mut run = revealable(row);
        let mut whole = 0;
        for to in [
            50.0, 71.0, 73.0, 85.0, 92.0, 95.0, 97.0, 103.0, 60.0, -3.0, -8.0, 40.0,
        ] {
            move_to(&mut run, "content", down(to));
            // Compared with a walk of the whole tree.
            run.pump();
            whole = whole.max(walked(&run).0);
        }
        assert!(whole > 3, "{name}: a cut row is walked");
    }
}

/// A row that came to hold a node of its own is walked where an edge cuts it, though nothing above it
/// was when it did: the clip cuts what it holds too.
///
/// Red-check: let the nodes above a row stand that no longer follows the clips.
/// ```diff
/// src/pipeline/owner/semantics/kept.rs
/// -                        && (now.facts.follows_clips || !was.facts.follows_clips)
/// +
/// ```
#[test]
fn a_row_that_came_to_hold_a_region_is_described_again_where_it_is_cut() {
    let row = SemanticsContainer::default()
        .with_boundary()
        .with_side(40.0);
    let rows = no_node([box_node(row).label("row"), leaf("a")]).label("rows");
    let mut run = revealable(rows);
    move_to(&mut run, "content", down(10.0));
    run.pump();
    edit_container(&mut run, "row", |row| {
        let inside = SemanticsRegion::new(
            SemanticsRegionKey(1),
            Rect::from_ltrb(0.0, 0.0, 40.0, 40.0),
            labelled("inside"),
        );
        row.regions = vec![inside];
    });
    run.pump();
    // The edge of the window cuts the row and the region in it.
    move_to(&mut run, "content", down(80.0));
    run.pump();
    assert_eq!(published(&run, "row").1.bottom(), 100.0);
}

/// Rows of a scrollable, at random places under a clip of random height and changed at random: each
/// pass publishes what a walk of the whole tree does. A row an edge cuts while a larger subtree is
/// kept is cut there again when its own record, made before that, is the one asked.
///
/// Red-check: trust the arena to have a row as its own record does.
/// ```diff
/// src/pipeline/owner/semantics/kept.rs
/// -            let is_cut_anew = node.facts.follows_clips && !edges_meet(&in_arena, &recorded);
/// +            let is_cut_anew = false;
/// ```
#[test]
fn rows_cut_at_random_are_what_a_whole_walk_publishes() {
    const ROWS: [&str; 6] = ["a", "b", "c", "d", "e", "f"];
    for seed in 0..60_u64 {
        let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        let mut next = |below: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state % below
        };
        let rows = ROWS.iter().fold(
            box_node(Mounted::new(RenderFlex::column())),
            |column, row| column.child(leaf(row)),
        );
        let mut run = revealable(rows.label("rows"));
        for _ in 0..40 {
            for _ in 0..=next(2) {
                match next(5) {
                    0 => {
                        let row = ROWS[next(6) as usize];
                        relabel(&mut run, row, ["one", "two"][next(2) as usize]);
                    }
                    1 => {
                        let (top, bottom) = (next(30) as f64, 60.0 + next(60) as f64);
                        edit_container(&mut run, "holder", |holder| {
                            holder.paint_clip = Some(Rect::from_ltrb(0.0, top, 200.0, bottom));
                        });
                    }
                    2 => mark(&mut run, "rows"),
                    _ => move_to(&mut run, "content", down(next(140) as f64 - 40.0)),
                }
            }
            run.pump();
        }
    }
}
