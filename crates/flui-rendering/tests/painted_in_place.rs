//! A render object that changed is painted alone, and what it draws takes the place of what it drew
//! before, wherever nothing else of its boundary moved (ADR-0642).
//!
//! The fixture is `paint_reach`'s: a 100 x 50 window over 20 px strips. `random_edits` holds such a
//! frame against a fresh one of the same tree.

use flui_foundation::RenderId;
use flui_foundation::geometry::{Offset, Rect};
use flui_objects::{RenderOpacity, RenderRepaintBoundary};
use flui_painting::paint::{Clip, Paint};
use flui_painting::styling::Color;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::layout::Mounted;
use flui_rendering::testing::{TreeNode, box_node, update_render_object};

use crate::measured_children::{drawn, only_children};
use crate::paint_reach::{STRIPS, Stage, Strip, Strips, Window, strip_at};
use crate::random_edits::strip;

const RED: Color = Color::rgb(255, 0, 0);
const BLUE: Color = Color::rgb(0, 0, 255);
const GREEN: Color = Color::rgb(0, 255, 0);

/// A window that shows each of its strips.
fn open() -> Window {
    Window {
        clip: Clip::None,
        ..Window::new()
    }
}

fn recolor(stage: &mut Stage, strip: usize, color: Color) {
    update_render_object::<Strip>(&mut stage.owner, stage.strips[strip], |strip| {
        strip.color = color;
        RenderUpdateImpact::PAINT
    });
}

/// Runs a frame and returns how many render objects it painted.
fn painted(stage: &mut Stage) -> u64 {
    let before = stage.owner.counters();
    let _ = stage.tree();
    stage.owner.counters().since(before).nodes_painted
}

fn colors(stage: &Stage) -> Vec<Color> {
    (stage.draw_list().rects().into_iter())
        .map(|(_, color)| color)
        .collect()
}

fn labelled(stage: &Stage, label: &str) -> RenderId {
    stage.labels.get(label).expect("it is labelled")
}

fn boundary(child: TreeNode) -> TreeNode {
    box_node(Mounted::new(RenderRepaintBoundary)).child(child)
}

/// One strip that changed is the only render object painted: neither the window over it nor the
/// strips beside it are, and the next frame owes nothing.
#[test]
fn a_changed_strip_is_painted_alone() {
    let mut stage = Stage::plain(open());
    let _ = stage.tree();
    for (color, other) in [(BLUE, GREEN), (GREEN, BLUE)] {
        recolor(&mut stage, 2, color);
        assert_eq!(painted(&mut stage), 1);
        assert_eq!(colors(&stage), [RED, RED, color, RED, RED]);
        assert!(!stage.owner.has_dirty_nodes());
        recolor(&mut stage, 2, other);
        assert_eq!(painted(&mut stage), 1, "after a paint in place too");
    }
}

/// A render object over what changed is clean once its part is painted in place, so that the next
/// repaint of the window takes its row over.
#[test]
fn a_part_painted_in_place_is_taken_over_by_the_next_repaint() {
    let mut strips = Strips::default();
    let row = drawn(only_children)
        .child(strips.next())
        .child(strips.next());
    let root = box_node(open())
        .label("window")
        .child(row)
        .child(strips.next());
    let mut stage = Stage::of(root, strips);
    let _ = stage.tree();
    recolor(&mut stage, 1, BLUE);
    assert_eq!(painted(&mut stage), 1);
    stage.owner.mark_needs_paint(stage.window);
    assert_eq!(painted(&mut stage), 1, "the window alone");
    assert_eq!(colors(&stage), [RED, BLUE, RED]);
}

/// Strips that changed in two places of a boundary are painted each in its place, and one that
/// changed with its row is painted once, in the row.
#[test]
fn two_changed_strips_and_one_under_a_changed_row_are_painted_once_each() {
    let mut strips = Strips::default();
    let row = |label, strips: &mut Strips| {
        drawn(only_children)
            .label(label)
            .child(strips.next())
            .child(strips.next())
    };
    let first = row("first", &mut strips);
    let second = row("second", &mut strips);
    let root = box_node(open()).label("window").child(first).child(second);
    let mut stage = Stage::of(root, strips);
    let _ = stage.tree();

    recolor(&mut stage, 0, BLUE);
    recolor(&mut stage, 3, GREEN);
    assert_eq!(painted(&mut stage), 2);
    assert_eq!(colors(&stage), [BLUE, RED, RED, GREEN]);

    recolor(&mut stage, 0, GREEN);
    let first = labelled(&stage, "first");
    stage.owner.mark_needs_paint(first);
    assert_eq!(painted(&mut stage), 2, "the row and its changed strip");
    assert_eq!(colors(&stage), [GREEN, RED, RED, GREEN]);
}

/// A strip that changed with the window is painted by the window's walk.
#[test]
fn a_strip_that_changed_with_its_boundary_is_painted_by_its_walk() {
    let mut stage = Stage::plain(open());
    let _ = stage.tree();
    recolor(&mut stage, 1, BLUE);
    stage.update_window(|window| window.scroll = 10.0);
    let shown: Vec<_> = (0..5).map(|i| strip_at(i, 10.0)).collect();
    assert_eq!(stage.frame(), shown);
    assert_eq!(colors(&stage), [RED, BLUE, RED, RED, RED]);
}

/// One of two changed strips reaches farther than it did, so the window is painted whole, and the
/// other, whose paint in place was spent, shows its change too, whichever stands first.
///
/// Fails against a repaint after a part that failed which does not mark the parts again.
#[test]
fn a_strip_that_reaches_farther_leaves_the_change_of_another_to_be_shown() {
    for (grown, recolored) in [(1, 3), (3, 1)] {
        let mut stage = Stage::plain(open());
        let _ = stage.tree();
        recolor(&mut stage, recolored, BLUE);
        stage.set_rise(grown, 30.0);
        let shown = stage.frame();
        let top = strip_at(u32::try_from(grown).expect("a few strips"), 0.0)
            .min
            .y;
        assert_eq!(
            shown[grown],
            Rect::from_ltrb(0.0, top - 30.0, 100.0, top + 20.0)
        );
        let mut expected = [RED; STRIPS];
        expected[recolored] = BLUE;
        assert_eq!(colors(&stage), expected, "strip {grown} grew");
        let mut paints = [1; STRIPS];
        (paints[grown], paints[recolored]) = (2, 2);
        assert_eq!(stage.paints(), paints, "each once for the frame");
        stage.owner.mark_needs_paint(stage.window);
        assert_eq!(painted(&mut stage), 1, "every strip is clean after it");
        assert_eq!(colors(&stage), expected);
    }
}

/// A strip that grew in a row whose own ink reaches as far has the row painted in place, and the
/// window above it is not painted; the strip is painted once for it.
#[test]
fn a_strip_that_grows_within_the_ink_of_its_row_has_the_row_painted() {
    let mut strips = Strips::default();
    let row = drawn(|ctx| {
        let back = Rect::from_ltrb(0.0, -40.0, 100.0, 60.0);
        ctx.canvas().draw_rect(back, &Paint::fill(GREEN));
        ctx.paint_child(0);
        ctx.paint_child(1);
    })
    .child(strips.next())
    .child(strips.next());
    let root = box_node(open())
        .label("window")
        .child(row)
        .child(strips.next());
    let mut stage = Stage::of(root, strips);
    let _ = stage.tree();
    for (rise, color) in [(10.0, BLUE), (0.0, RED)] {
        stage.set_rise(1, rise);
        recolor(&mut stage, 1, color);
        let before = stage.owner.probes();
        assert_eq!(painted(&mut stage), 2, "the strip and its row");
        let done = stage.owner.probes().since(before);
        assert_eq!(done.parts_painted_in_place, 1);
        assert_eq!(colors(&stage), [GREEN, RED, color, RED]);
        assert!(!stage.owner.has_dirty_nodes());
    }

    // The row lies around both, so neither is widened to it alone.
    stage.set_rise(1, 10.0);
    recolor(&mut stage, 0, BLUE);
    let before = stage.owner.probes();
    let _ = painted(&mut stage);
    let done = stage.owner.probes().since(before);
    assert_eq!(done.parts_painted_in_place, 0);
    assert_eq!(colors(&stage), [GREEN, BLUE, RED, RED]);
    assert!(!stage.owner.has_dirty_nodes());
}

/// A strip that no longer shows through the clip, or comes to, is left out and brought in though it
/// alone changed.
#[test]
fn a_strip_that_comes_into_the_clip_by_its_own_change_is_brought_in() {
    let mut stage = Stage::plain(Window::new());
    assert_eq!(stage.frame().len(), 3);
    stage.set_rise(3, 30.0);
    assert_eq!(stage.frame().len(), 4);
    recolor(&mut stage, 3, BLUE);
    assert_eq!(painted(&mut stage), 1);
    assert_eq!(colors(&stage), [RED, RED, RED, BLUE]);
    stage.set_rise(3, 0.0);
    assert_eq!(stage.frame().len(), 3);
}

/// A strip under an opacity is painted with it alone, and with the opacity's own change in one
/// frame both show.
#[test]
fn a_strip_under_an_effect_changes_alone_and_with_its_effect() {
    let mut strips = Strips::default();
    let faded = box_node(Mounted::new(RenderOpacity::new(0.5)))
        .label("faded")
        .child(strips.next());
    let root = box_node(open())
        .label("window")
        .child(faded)
        .child(strips.next());
    let mut stage = Stage::of(root, strips);
    let _ = stage.tree();
    recolor(&mut stage, 0, BLUE);
    assert_eq!(
        painted(&mut stage),
        2,
        "an only child lies in the part of its parent"
    );

    recolor(&mut stage, 0, GREEN);
    let faded = labelled(&stage, "faded");
    update_render_object::<Mounted<RenderOpacity>>(&mut stage.owner, faded, |opacity| {
        opacity.update(&mut RenderOpacity::new(0.25))
    });
    let tree = stage.tree();
    assert_eq!(colors(&stage), [GREEN, RED]);
    let alphas = flui_rendering::testing::inspect::opacity_alphas(&tree);
    assert_eq!(alphas.len(), 1);
    assert!((alphas[0] - 0.25).abs() < 0.01, "{alphas:?}");
}

/// A change beside a nested boundary and one inside it are each painted alone, in one frame too.
#[test]
fn a_change_in_a_nested_boundary_and_one_beside_it_are_painted_apart() {
    let mut strips = Strips::default();
    let beside = strips.next();
    let row = drawn(only_children).child(strips.next()).child(boundary(
        drawn(only_children)
            .child(strips.next())
            .child(strips.next()),
    ));
    let root = box_node(open()).label("window").child(beside).child(row);
    let mut stage = Stage::of(root, strips);
    let _ = stage.tree();
    recolor(&mut stage, 1, BLUE);
    assert_eq!(painted(&mut stage), 1);
    recolor(&mut stage, 0, BLUE);
    recolor(&mut stage, 3, GREEN);
    assert_eq!(painted(&mut stage), 2);
    assert_eq!(colors(&stage), [BLUE, BLUE, RED, GREEN]);
}

/// A child its parent painted twice shows its change in both places.
#[test]
fn a_child_painted_twice_shows_its_change_in_both_places() {
    let mut strips = Strips::default();
    let twice = drawn(|ctx| {
        ctx.paint_child(0);
        ctx.paint_child_at(0, Offset::new(0.0, 20.0));
    })
    .child(strips.next());
    let root = box_node(open()).label("window").child(twice);
    let mut stage = Stage::of(root, strips);
    let _ = stage.tree();
    recolor(&mut stage, 0, BLUE);
    let _ = stage.tree();
    assert_eq!(colors(&stage), [BLUE, BLUE]);
}

/// A strip whose paint panics in place shows its filled box, as in a walk of its boundary, and the
/// change beside it is shown with it. Once it paints again its rect is back.
#[test]
fn a_strip_that_panics_in_place_leaves_the_others_their_changes() {
    let mut stage = Stage::plain(open());
    let _ = stage.tree();
    let fail = |stage: &mut Stage, fails| {
        update_render_object::<Strip>(&mut stage.owner, stage.strips[2], |strip| {
            strip.fails = fails;
            RenderUpdateImpact::PAINT
        });
    };
    fail(&mut stage, true);
    recolor(&mut stage, 1, BLUE);
    recolor(&mut stage, 3, GREEN);
    let _ = stage.tree();
    let shown = colors(&stage);
    assert_eq!((shown[0], shown[1]), (RED, BLUE));
    assert!(shown.contains(&GREEN), "{shown:?}");
    assert_ne!(shown[2], RED, "the box of the strip that cannot paint");

    fail(&mut stage, false);
    let _ = stage.tree();
    assert_eq!(colors(&stage), [RED, BLUE, RED, GREEN, RED]);
}

/// A strip that is taken out in the frame it changed is gone, and the change beside it shows.
#[test]
fn a_changed_strip_taken_out_before_the_frame_is_gone() {
    let mut stage = Stage::plain(open());
    let _ = stage.tree();
    recolor(&mut stage, 1, BLUE);
    recolor(&mut stage, 2, GREEN);
    let left: Vec<_> = (stage.strips.iter().copied())
        .filter(|&strip| strip != stage.strips[1])
        .collect();
    stage.owner.set_render_children(stage.window, &left);
    let _ = stage.tree();
    assert_eq!(colors(&stage), [RED, GREEN, RED, RED]);
}

/// More strips than are painted in place are painted by one walk of the window, which shows each.
#[test]
fn many_changed_strips_are_painted_by_one_walk() {
    const MANY: u64 = 40;
    let list = (0..MANY).fold(drawn(only_children).label("list"), |list, _| {
        list.child(box_node(strip(0.0, None)))
    });
    let root = box_node(open()).label("window").child(list);
    let mut stage = Stage::of(root, Strips::default());
    let _ = stage.tree();
    let list = labelled(&stage, "list");
    let strips = stage.owner.render_tree().children(list).to_vec();
    for (changed, walked) in [(16, 0), (17, 2)] {
        for &strip in &strips[..changed] {
            update_render_object::<Strip>(&mut stage.owner, strip, |strip| {
                strip.color = if strip.color == BLUE { GREEN } else { BLUE };
                RenderUpdateImpact::PAINT
            });
        }
        assert_eq!(painted(&mut stage), changed as u64 + walked);
        let shown = colors(&stage);
        assert!(shown[..changed].iter().all(|&color| color != RED));
        assert!(shown[changed..].iter().all(|&color| color == RED));
    }
}

/// A strip and the group it stands in both changed, and then the group also reaches
/// farther: the paint of the group holds the strip, so each is painted once, and the next frame owes
/// nothing.
#[test]
fn a_changed_group_and_a_strip_in_it_are_painted_once_together() {
    let mut strips = Strips::default();
    let inner = box_node(open())
        .label("inner")
        .child(strips.next())
        .child(strips.next());
    let row = drawn(only_children).child(inner).child(strips.next());
    let root = box_node(open())
        .label("window")
        .child(row)
        .child(strips.next());
    let mut stage = Stage::of(root, strips);
    let _ = stage.tree();
    let inner = labelled(&stage, "inner");
    // Whole, the walk comes to the window and the row too.
    for (rise, color, walked) in [(0.0, BLUE, 2), (30.0, GREEN, 4)] {
        stage.owner.mark_needs_paint(inner);
        recolor(&mut stage, 1, color);
        stage.set_rise(1, rise);
        let before = stage.paints()[1];
        assert_eq!(painted(&mut stage), walked, "rise: {rise}");
        assert_eq!(stage.paints()[1], before + 1, "rise: {rise}");
        assert_eq!(colors(&stage), [RED, color, RED, RED]);
        assert!(!stage.owner.has_dirty_nodes());
        recolor(&mut stage, 1, RED);
        assert_eq!(painted(&mut stage), 1, "it is found where it came to stand");
    }
}

/// A boundary whose change grew it moves in the same frame into an empty box of another boundary:
/// the walk of that box comes to it, and takes over what was painted of it already.
///
/// Fails against a walk that reads the changes of a part from the list the loop over the parts holds.
#[test]
fn a_changed_boundary_that_moves_into_another_shows_its_change_there() {
    for grown in [false, true] {
        let mut strips = Strips::default();
        let moved = boundary(
            drawn(only_children)
                .child(strips.next())
                .child(strips.next()),
        );
        let from = drawn(only_children)
            .label("from")
            .child(moved.label("moved"));
        let other = boundary(
            drawn(only_children)
                .child(drawn(only_children).label("to"))
                .child(strips.next()),
        );
        let root = box_node(open()).label("window").child(from).child(other);
        let mut stage = Stage::of(root, strips);
        let _ = stage.tree();
        let (moved, to) = (labelled(&stage, "moved"), labelled(&stage, "to"));
        recolor(&mut stage, 1, BLUE);
        if grown {
            stage.set_rise(1, 5.0);
        }
        stage.owner.set_render_children(to, &[moved]);
        let before = stage.owner.probes();
        let _ = stage.tree();
        let taken_over = stage.owner.probes().since(before).parts_taken_over;
        assert_eq!(taken_over, u64::from(grown));
        let mut shown = colors(&stage);
        shown.sort_unstable_by_key(|color| *color != BLUE);
        assert_eq!(shown, [BLUE, RED, RED], "grown: {grown}");
        recolor(&mut stage, 0, GREEN);
        let _ = stage.tree();
        assert!(colors(&stage).contains(&GREEN), "grown: {grown}");
    }
}

/// A strip that changed under an opacity of nothing keeps its mark, though what the opacity left is
/// taken over by the walk of a window another strip grew in: it shows its change once the opacity
/// does.
///
/// Fails against a part taken over that clears the marks its paint did not come to.
#[test]
fn a_change_under_a_hidden_opacity_shows_once_it_is_shown() {
    let fade = |stage: &mut Stage, alpha| {
        let faded = labelled(stage, "faded");
        update_render_object::<Mounted<RenderOpacity>>(&mut stage.owner, faded, |opacity| {
            opacity.update(&mut RenderOpacity::new(alpha))
        });
    };
    for frames in [false, true] {
        let mut strips = Strips::default();
        let mut clipped = box_node(Window::new());
        for _ in 0..4 {
            clipped = clipped.child(strips.next());
        }
        let root = box_node(open())
            .label("window")
            .child(
                box_node(Mounted::new(RenderOpacity::new(1.0)))
                    .label("faded")
                    .child(clipped),
            )
            .child(strips.next());
        let mut stage = Stage::of(root, strips);
        let _ = stage.tree();
        fade(&mut stage, 0.0);
        if frames {
            let _ = stage.tree();
        }
        // Out of the clip before, and in it now.
        stage.set_rise(3, 30.0);
        recolor(&mut stage, 3, BLUE);
        stage.set_rise(4, 70.0);
        let before = stage.owner.probes();
        let _ = stage.tree();
        let done = stage.owner.probes().since(before);
        let left = done.parts_taken_over_with_a_change_left;
        assert_eq!(left, 1, "{done:?}");
        assert!(!colors(&stage).contains(&BLUE));
        fade(&mut stage, 1.0);
        let _ = stage.tree();
        assert!(colors(&stage).contains(&BLUE), "a frame between: {frames}");
    }
}

/// Of two boundaries that changed in one frame, one is patched and the other walked whole, for a
/// strip that reaches farther: no strip is painted twice, whichever comes first.
///
/// Fails against a patch that lets go of the parts of another boundary.
#[test]
fn a_patched_boundary_leaves_the_parts_of_a_walked_one() {
    for grown in [0, 2] {
        let mut strips = Strips::default();
        let pair = |strips: &mut Strips| {
            boundary(
                drawn(only_children)
                    .child(strips.next())
                    .child(strips.next()),
            )
        };
        let (first, second) = (pair(&mut strips), pair(&mut strips));
        let root = box_node(open()).label("window").child(first).child(second);
        let mut stage = Stage::of(root, strips);
        let _ = stage.tree();
        recolor(&mut stage, 0, BLUE);
        recolor(&mut stage, 2, BLUE);
        stage.set_rise(grown, 5.0);
        let _ = stage.tree();
        assert_eq!(stage.paints(), [2, 1, 2, 1], "strip {grown} grew");
        assert_eq!(colors(&stage), [BLUE, RED, BLUE, RED]);
    }
}

/// One row of a long column that changes its colour costs a look at no child, however long the
/// column is.
#[test]
fn a_changed_row_of_a_long_column_looks_at_no_other() {
    for rows in [30, 3000] {
        let mut strips = Strips::default();
        let mut column = drawn(only_children);
        for row in 0..rows {
            column = column.child(if row == 20 {
                strips.next()
            } else {
                drawn(|_| {})
            });
        }
        let root = box_node(open())
            .label("window")
            .child(column)
            .child(strips.next());
        let mut stage = Stage::of(root, strips);
        let _ = stage.tree();
        recolor(&mut stage, 0, BLUE);
        let before = stage.owner.probes();
        assert_eq!(painted(&mut stage), 1, "{rows} rows");
        let looked = stage.owner.probes().since(before).children_looked_at;
        assert_eq!(looked, 0, "{rows} rows");
        assert_eq!(colors(&stage), [BLUE, RED]);
    }
}

/// A group and each of many rows in it changed: they lie in one part, so it is painted in place
/// though there are more marks than a small boundary has parts painted so.
#[test]
fn many_changes_in_one_group_are_one_part() {
    let mut strips = Strips::default();
    let labels: Vec<&'static str> = (0..16)
        .map(|row| &*Box::leak(format!("row {row}").into_boxed_str()))
        .collect();
    let mut group = drawn(only_children).label("group");
    for &label in &labels {
        group = group.child(drawn(|_| {}).label(label));
    }
    let root = box_node(open())
        .label("window")
        .child(group)
        .child(strips.next());
    let mut stage = Stage::of(root, strips);
    let _ = stage.tree();
    for &label in labels.iter().chain(&["group"]) {
        let id = labelled(&stage, label);
        stage.owner.mark_needs_paint(id);
    }
    let before = stage.owner.probes();
    assert_eq!(painted(&mut stage), 17, "the window is not among them");
    let done = stage.owner.probes().since(before);
    assert_eq!(done.parts_painted_in_place, 1);
}

/// A column that holds most of a large window is left to the walk of it, which comes to the window
/// too; a small one is painted in place.
#[test]
fn a_part_that_is_most_of_a_large_boundary_is_left_to_its_walk() {
    for (rows, in_place) in [(20, 1), (200, 0)] {
        let mut strips = Strips::default();
        let mut column = drawn(only_children).label("column");
        for _ in 0..rows {
            column = column.child(drawn(|ctx| {
                let row = Rect::from_ltrb(0.0, 0.0, 10.0, 10.0);
                ctx.canvas().draw_rect(row, &Paint::fill(RED));
            }));
        }
        let root = box_node(open())
            .label("window")
            .child(column)
            .child(strips.next());
        let mut stage = Stage::of(root, strips);
        let _ = stage.tree();
        let column = labelled(&stage, "column");
        stage.owner.mark_needs_paint(column);
        let before = stage.owner.probes();
        assert_eq!(painted(&mut stage), 2 - in_place, "{rows} rows");
        let done = stage.owner.probes().since(before);
        assert_eq!(done.parts_painted_in_place, in_place, "{rows} rows");
        assert_eq!(colors(&stage).len(), rows + 1);
    }
}
