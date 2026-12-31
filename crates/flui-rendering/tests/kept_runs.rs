//! The neighbouring children a semantics pass keeps together (ADR-0483 §2): what it takes as
//! one, and what makes it go over each.
//!
//! As in `kept_semantics`, each pass that keeps a subtree is also compared with a walk of the
//! whole tree.

use std::sync::LazyLock;

use flui_foundation::geometry::{Matrix4, Offset, Rect};
use flui_objects::RenderTransform;
use flui_rendering::layout::Mounted;
use flui_rendering::testing::{FrameRun, Probe, TreeNode, box_node, edit_render_object};
use flui_semantics::{SemanticsAction, SemanticsActionHandler, SemanticsConfiguration, SetSize};

use crate::kept_semantics::{down, edit_container, labels, mark, move_to, published, relabel};
use crate::kept_under_clips::{HUNDRED, moved, revealable, under};
use crate::semantics_assembly::{SemanticsContainer, SemanticsLeaf};

/// Three runs, the last of them half as long.
static ROWS: LazyLock<Vec<&'static str>> =
    LazyLock::new(|| (0..40).map(|row| &*format!("row {row}").leak()).collect());

/// Where a row's upper edge lies below that of the row before; a run is eighty pixels high.
const SPACING: f64 = 5.0;

fn row(name: &'static str) -> TreeNode {
    let row = SemanticsLeaf::new(SPACING).with_boundary().with_label(name);
    box_node(row).label(name)
}

/// `rows` in "rows", which has no node of its own.
fn column(rows: impl Iterator<Item = TreeNode>) -> TreeNode {
    let column = SemanticsContainer {
        spacing: SPACING,
        ..SemanticsContainer::default()
    };
    rows.fold(box_node(column).label("rows"), TreeNode::child)
}

/// The rows in "content", under a window a hundred pixels high, once a pass has made runs of them:
/// the first is in the window and the last below it, as they stay while the page is less than twenty
/// down.
fn settled_page() -> FrameRun {
    let mut run = revealable(column(ROWS.iter().copied().map(row)));
    scroll(&mut run, 1.0);
    scroll(&mut run, 2.0);
    assert_eq!(kept_in_runs(&run), 24);
    run
}

/// How many children the last pass kept together with those beside them.
#[track_caller]
fn kept_in_runs(run: &FrameRun) -> usize {
    let assembly = run.owner().last_semantics_assembly();
    let assembly = assembly.expect("the frame ran a semantics pass");
    assembly.kept_in_runs
}

/// Moves the page; the pass is compared with a walk of the whole tree.
fn scroll(run: &mut FrameRun, to: f64) {
    move_to(run, "content", down(to));
    run.pump();
}

fn edit_row(run: &mut FrameRun, name: &'static str, edit: impl FnOnce(&mut SemanticsLeaf)) {
    let id = run.id(name);
    edit_render_object::<SemanticsLeaf, _>(run.owner_mut(), id, edit);
    run.owner_mut().mark_needs_semantics(id);
}

/// Red-check: go over the rows one by one.
/// ```diff
/// src/pipeline/owner/semantics/runs.rs
/// -        self.runs.push(run.map(Rc::new));
/// +        self.runs.push(run.map(Rc::new).filter(|_| false));
/// ```
#[test]
fn rows_a_scroll_moves_whole_are_kept_together() {
    let mut run = revealable(column(ROWS.iter().copied().map(row)));
    scroll(&mut run, 3.0);
    assert_eq!(kept_in_runs(&run), 0, "the pass before looked at each row");
    scroll(&mut run, 6.0);
    assert_eq!(kept_in_runs(&run), 24, "an edge cuts the second run alone");
    scroll(&mut run, 19.0);
    assert_eq!(kept_in_runs(&run), 24);

    // The first run leaves over the upper edge and is one again when all of it is out.
    scroll(&mut run, -20.0);
    assert_eq!(kept_in_runs(&run), 8, "the edges cut the first two");
    scroll(&mut run, -83.0);
    scroll(&mut run, -84.0);
    scroll(&mut run, -85.0);
    assert_eq!(kept_in_runs(&run), 16, "the first is out");
    assert_eq!(labels(&run)[..40], ROWS[..]);
}

/// Red-check: take a run something is marked in.
/// ```diff
/// src/pipeline/owner/semantics/runs.rs
/// -        if self.marked.binary_search(&number).is_ok() {
/// +        if false {
/// ```
#[test]
fn a_row_that_changed_is_described_and_the_other_runs_stand() {
    let mut run = settled_page();
    relabel(&mut run, ROWS[3], "edited");
    scroll(&mut run, 3.0);
    assert_eq!(kept_in_runs(&run), 8, "the last run");
    assert_eq!(labels(&run)[3], "edited");
    scroll(&mut run, 4.0);
    scroll(&mut run, 5.0);
    assert_eq!(kept_in_runs(&run), 24);

    // Where the page stands, the change stops at the row and nothing goes over the rows; what they
    // were together is not known any more.
    relabel(&mut run, ROWS[3], "edited again");
    run.pump();
    scroll(&mut run, 6.0);
    assert_eq!(labels(&run)[3], "edited again");
}

/// Red-check: trust that the arena has the nodes of a run.
/// ```diff
/// src/pipeline/owner/semantics/runs.rs
/// -        if holds != Some(Holds::Whole) || !run.nodes.iter().all(|node| node.is_in(last.arena)) {
/// +        if holds != Some(Holds::Whole) {
/// ```
#[test]
fn rows_barred_by_a_later_one_come_back() {
    let mut run = settled_page();
    let bar = |run: &mut FrameRun, bars| {
        edit_row(run, ROWS[39], |row| {
            let mut config = SemanticsConfiguration::new();
            config.set_blocks_previous_siblings(bars);
            row.configuration = Some(config);
        });
    };
    bar(&mut run, true);
    scroll(&mut run, 3.0);
    assert_eq!(labels(&run), [ROWS[39], "other", "beside"]);
    scroll(&mut run, 4.0);
    bar(&mut run, false);
    scroll(&mut run, 5.0);
    assert_eq!(labels(&run)[..40], ROWS[..]);
}

/// The space of the node above goes with most of what it holds, so where that stands the rows that move
/// are laid in it anew.
///
/// Red-check: leave the rows where they were in a node that moved another way.
/// ```diff
/// src/pipeline/owner/semantics/runs.rs
/// -        self.above = (!stands).then_some(window);
/// +        self.above = None;
/// ```
#[test]
fn rows_that_move_beside_more_that_stand_are_laid_anew() {
    let still = (0..64).map(|_| {
        let row = SemanticsLeaf::new(SPACING).with_boundary();
        box_node(row.with_label("still"))
    });
    let column_of_still = still.fold(
        box_node(SemanticsContainer::default().with_side(0.0)),
        TreeNode::child,
    );
    let between = SemanticsContainer::default().with_side(0.0);
    let mut run = revealable(
        box_node(between)
            .child(moved("rows move").child(column(ROWS.iter().copied().map(row))))
            .child(column_of_still),
    );
    for to in [1.0, 2.0, 3.0] {
        move_to(&mut run, "rows move", down(to));
        run.pump();
        assert_eq!(published(&run, ROWS[0]).1.top(), to);
    }
    assert_eq!(
        kept_in_runs(&run),
        24,
        "the others are kept with their column"
    );
}

/// Red-check: put a row that has a place in a set in a run.
/// ```diff
/// src/pipeline/owner/semantics/runs.rs
/// -                if facts.holds_popup || facts.declares_position || facts.membership.is_some() {
/// +                if facts.holds_popup {
/// ```
#[test]
fn a_row_with_a_place_in_a_set_is_held_to_the_set() {
    let mut run = settled_page();
    let size = |run: &mut FrameRun, size| {
        edit_container(run, "holder", |holder| {
            let set = holder.configuration.as_mut();
            set.expect("it reveals its rows")
                .set_size_of_set(SetSize::Known(size));
        });
    };
    size(&mut run, 40);
    edit_row(&mut run, ROWS[3], |row| {
        let mut config = SemanticsConfiguration::new();
        config.set_position_in_set(3);
        row.configuration = Some(config);
    });
    for to in [3.0, 4.0, 5.0] {
        scroll(&mut run, to);
    }
    let place = |run: &FrameRun| published(run, ROWS[3]).0.config().position_in_set();
    assert_eq!(kept_in_runs(&run), 8, "the last run alone");
    assert_eq!(place(&run), Some(3));

    size(&mut run, 2);
    scroll(&mut run, 6.0);
    assert_eq!(place(&run), None, "the set has no such place any more");
}

/// Red-check: put a row that ranks among its siblings in a run.
/// ```diff
/// src/pipeline/owner/semantics.rs
/// -                let is_whole = is_whole && rank == 0 && !fragments.blocks_previous_siblings;
/// +                let is_whole = is_whole && !fragments.blocks_previous_siblings;
/// ```
#[test]
fn a_row_read_after_its_siblings_is_in_no_run() {
    let mut run = settled_page();
    edit_row(&mut run, ROWS[3], |row| row.reading_rank = 1);
    for to in [3.0, 4.0, 5.0] {
        scroll(&mut run, to);
    }
    assert_eq!(kept_in_runs(&run), 8, "the last run alone");
    let read = labels(&run);
    assert_eq!(read[..4], [ROWS[0], ROWS[1], ROWS[2], ROWS[4]]);
    assert_eq!(read[39], ROWS[3]);
}

/// A node that makes selections for the texts below it reads them by their places, run or not.
///
/// Red-check: order the runs as they are.
/// ```diff
/// src/pipeline/owner/semantics.rs
/// -            take_apart(&mut children, last.arena);
/// +            let _ = (take_apart, last);
/// ```
#[test]
fn a_document_puts_the_rows_of_a_run_in_reading_order() {
    let mut run = settled_page();
    edit_container(&mut run, "holder", |holder| {
        let document = holder.configuration.as_mut().expect("it reveals its rows");
        document.set_merge_boundary(true);
        document.add_action(
            SemanticsAction::SetTextSelection,
            SemanticsActionHandler::new(|_| {}),
        );
    });
    scroll(&mut run, 3.0);
    scroll(&mut run, 4.0);
    scroll(&mut run, 5.0);
    assert_eq!(kept_in_runs(&run), 24);
    // "other" stands beside the first row, and is listed after the last.
    assert_eq!(labels(&run)[..3], [ROWS[0], "other", ROWS[1]]);
}

/// Pages of rows of several kinds, moved, cut, marked, laid out, barred, hidden and put in another
/// order at random: each pass publishes what a walk of the whole tree does.
///
/// Red-check: keep a run the clips cut otherwise.
/// ```diff
/// src/pipeline/owner/semantics/runs.rs
/// -        let holds = run.surroundings.stand_as(handed_down, &run.reach, moved);
/// +        let holds = Some(Holds::Whole);
/// ```
#[test]
fn long_pages_at_random_are_what_a_whole_walk_publishes() {
    for seed in 0..80_u64 {
        let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        let mut next = |below: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state % below
        };
        // A few kinds of edit for each seed, so that one follows another of its kind.
        let kinds: [u64; 4] = std::array::from_fn(|_| next(13));
        let odd = next(5);
        let rows = ROWS
            .iter()
            .enumerate()
            .map(|(at, &name)| match (odd, at % 16) {
                (1, 2 | 9) => box_node(SemanticsLeaf::new(SPACING)).label(name),
                (2, 5) => box_node(SemanticsContainer {
                    side: Some(SPACING),
                    child_offset: Some(Offset::new(3.0, 2.0)),
                    ..SemanticsContainer::default()
                })
                .child(row(name))
                .child(box_node(
                    SemanticsLeaf::new(2.0).with_boundary().with_label("pair"),
                )),
                (3, 7) => {
                    let holder = SemanticsContainer::default().with_boundary();
                    box_node(holder.with_side(SPACING)).child(
                        box_node(Mounted::new(RenderTransform::new(down(30.0)))).child(row(name)),
                    )
                }
                (4, 4) => {
                    box_node(SemanticsLeaf::new(0.0).with_boundary().with_label(name)).label(name)
                }
                _ => row(name),
            });
        let rows = column(rows);
        let mut run = match next(3) {
            0 => revealable(rows),
            1 => under(HUNDRED[1].1, rows),
            _ => under(HUNDRED[0].1, rows),
        };
        for _ in 0..30 {
            for _ in 0..=next(2) {
                // One of the rows that are plain in every page.
                let name = ROWS[[0, 1, 15, 17, 31, 32, 39][next(7) as usize]];
                match kinds[next(4) as usize] {
                    0 => relabel(&mut run, name, ["one", "two"][next(2) as usize]),
                    1 => {
                        let (top, bottom) = (next(30) as f64, 60.0 + next(60) as f64);
                        edit_container(&mut run, "holder", |holder| {
                            holder.paint_clip = Some(Rect::from_ltrb(0.0, top, 200.0, bottom));
                        });
                    }
                    2 => mark(&mut run, ["rows", "holder"][next(2) as usize]),
                    3 => {
                        let side = [0.0, SPACING, 30.0][next(3) as usize];
                        edit_row(&mut run, name, |row| row.side = side);
                        let id = run.id(name);
                        run.owner_mut().mark_needs_layout(id);
                    }
                    4 => {
                        let bars = next(2) == 0;
                        edit_row(&mut run, name, |row| {
                            let mut config = SemanticsConfiguration::new();
                            config.set_blocks_previous_siblings(bars);
                            row.configuration = Some(config);
                        });
                    }
                    5 => {
                        let hides = next(2) == 0;
                        edit_container(&mut run, "rows", |rows| rows.excludes_subtree = hides);
                    }
                    6 => {
                        let id = run.id("rows");
                        let tree = run.owner().render_tree();
                        let mut order = tree.get(id).expect("it is there").children().to_vec();
                        order.rotate_left(1 + next(20) as usize);
                        run.owner_mut()
                            .edit_render_children(|edit| edit.set_children(id, &order));
                    }
                    7 => {
                        let spacing = [SPACING, 2.0, 11.0][next(3) as usize];
                        edit_container(&mut run, "rows", |rows| rows.spacing = spacing);
                        let id = run.id("rows");
                        run.owner_mut().mark_needs_layout(id);
                    }
                    8 => {
                        let turned = Matrix4::rotation_z([0.0, 0.3][next(2) as usize]);
                        move_to(&mut run, "content", turned);
                    }
                    9 => {
                        let clips = next(2) == 0;
                        edit_container(&mut run, "rows", |rows| {
                            rows.paint_clip =
                                clips.then(|| Rect::from_ltrb(0.0, 0.0, 200.0, 150.0));
                        });
                    }
                    10 => {
                        let forms_a_node = next(2) == 0;
                        edit_container(&mut run, "rows", |rows| rows.boundary = forms_a_node);
                    }
                    _ => {}
                }
            }
            let to = [
                next(30) as f64,
                next(300) as f64 - 220.0,
                (next(7) * 4) as f64 - 200.0,
            ];
            if next(5) > 0 {
                move_to(&mut run, "content", down(to[next(3) as usize]));
            }
            run.pump();
        }
    }
}
