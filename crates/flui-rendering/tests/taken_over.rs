//! A repaint of a content takes over what its clean children left there before, and calls none of
//! them (ADR-0304 §2).
//!
//! The fixture is `paint_reach`'s: a 100 x 50 window over 20 px strips.

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::geometry::{Offset, Rect};
use flui_objects::{RenderOpacity, RenderRepaintBoundary};
use flui_painting::paint::Clip;
use flui_rendering::context::PaintContext;
use flui_rendering::layout::Mounted;
use flui_rendering::testing::{box_node, inspect, update_render_object};

use crate::measured_children::{drawn, only_children};
use crate::paint_reach::{STRIPS, Shape, Stage, Strips, Window, strip_at};

/// Of a list whose rows are all in view, a change of one row paints that row and the nodes above it,
/// however many rows stand beside it.
#[test]
fn a_change_of_one_row_paints_none_of_the_rows_beside_it() {
    const ROWS: usize = 200;
    let mut strips = Strips::default();
    let mut list = drawn(|ctx| {
        for row in 0..ROWS {
            #[expect(clippy::cast_precision_loss, reason = "a fixture of a few rows")]
            ctx.paint_child_at(row, Offset::new(0.0, row as f64 * 0.1));
        }
    });
    for row in 0..ROWS {
        list = list.child(if row == 100 {
            drawn(only_children).child(strips.next())
        } else {
            drawn(|_| {})
        });
    }
    let mut stage = Stage::of(box_node(Window::new()).label("window").child(list), strips);
    assert_eq!(stage.frame(), [Rect::from_ltrb(0.0, 10.0, 100.0, 30.0)]);
    let before = stage.owner.counters();
    stage.set_rise(0, 5.0);
    assert_eq!(stage.frame(), [Rect::from_ltrb(0.0, 5.0, 100.0, 30.0)]);
    let done = stage.owner.counters().since(before);
    assert_eq!(
        (done.nodes_painted, done.nodes_measured),
        (4, 0),
        "the window, the list, the row and its strip"
    );
}

/// A child its parent painted once and now paints twice, first where it stood: the second paint
/// goes on from the ordinals of what was taken over, so no two entries of one painter are taken for
/// each other.
///
/// Fails against ordinals filed by walks alone.
#[test]
fn a_child_taken_over_and_painted_again_numbers_what_it_draws_once() {
    let open = |shape| Window {
        clip: Clip::None,
        // Where a window that paints it once has the last strip.
        lift: -80.0,
        ..Window::shaped(shape)
    };
    let mut stage = Stage::plain(open(Shape::Plain));
    let once: Vec<_> = (0..5).map(|i| strip_at(i, 0.0)).collect();
    assert_eq!(stage.frame(), once);

    stage.update_window(|window| window.shape = Shape::LastTwiceHiddenLast);
    let mut twice = once.clone();
    twice.push(strip_at(20, 0.0));
    assert_eq!(stage.frame(), twice);
    assert_eq!(
        stage.paints(),
        [1, 1, 1, 1, 2],
        "it is walked where it is new"
    );
    let last = stage.strips[4];
    let numbers: Vec<_> = (stage.entries().into_iter())
        .filter(|&(painter, ..)| painter == last)
        .map(|(_, ordinal, _)| ordinal)
        .collect();
    assert_eq!(numbers, [0, 1]);

    stage.update_window(|window| window.shape = Shape::Plain);
    assert_eq!(stage.frame(), once);
}

/// A strip in a row, and beside it a strip in a boundary: what the boundary shows after a change of
/// its own is not what the row was left with, wherever the paint of the window comes to it first.
#[test]
fn a_boundary_in_a_clean_row_shows_its_own_change_in_a_repaint_of_the_row_beside() {
    let mut strips = Strips::default();
    let beside = strips.next();
    let row = drawn(only_children)
        .child(strips.next())
        .child(box_node(Mounted::new(RenderRepaintBoundary)).child(strips.next()));
    let root = box_node(Window::new())
        .label("window")
        .child(beside)
        .child(row);
    let mut stage = Stage::of(root, strips);
    let before = stage.frame();
    stage.set_rise(0, 5.0);
    stage.set_sunk(2, 3.0);
    let shown = stage.frame();
    assert_eq!(shown[0], Rect::from_ltrb(0.0, -5.0, 100.0, 20.0));
    assert_eq!(shown[1], before[1]);
    assert_eq!(shown[2].min.y, before[2].min.y + 3.0);
    assert_eq!(
        stage.paints(),
        [2, 1, 2],
        "the strip beside the boundary is clean"
    );
}

/// A group of strips taken over whole keeps what each strip left: once one of them changes, the
/// others are taken over out of the group, wherever in the content the group came to stand.
#[test]
fn the_strips_of_a_group_taken_over_are_taken_over_one_by_one_after_it() {
    let mut strips = Strips::default();
    let first = strips.next();
    let mut group = box_node(Window {
        clip: Clip::None,
        ..Window::new()
    });
    for _ in 1..STRIPS {
        group = group.child(strips.next());
    }
    // Its second paint holds an effect more than its first, which moves the group in the content.
    let clipped = Rc::new(Cell::new(false));
    let clips = Rc::clone(&clipped);
    let grown = drawn(move |ctx| {
        if clips.get() {
            let all = Rect::from_ltrb(0.0, 0.0, 100.0, 100.0);
            ctx.with_clip_rect(all, Clip::HardEdge, PaintContext::paint_children);
        } else {
            ctx.paint_children();
        }
    })
    .label("grown")
    .child(first)
    .child(strips.next());
    let root = box_node(Window {
        clip: Clip::None,
        ..Window::new()
    });
    let mut stage = Stage::of(root.label("window").child(grown).child(group), strips);
    let _ = stage.frame();
    clipped.set(true);
    let grown = stage.labels.get("grown").expect("it is labelled");
    stage.owner.mark_needs_paint(grown);
    let moved = stage.frame();
    assert_eq!(
        stage.paints(),
        [2, 1, 1, 1, 1, 2],
        "the new clip is around these two"
    );
    stage.set_sunk(2, 3.0);
    let shown = stage.frame();
    assert_eq!(stage.paints(), [2, 1, 2, 1, 1, 2]);
    let changed = (0..shown.len())
        .filter(|&at| shown[at] != moved[at])
        .count();
    assert_eq!(changed, 1, "{moved:?} and then {shown:?}");
}

/// A child its parent paints twice at one place is numbered from the start in every repaint, so what
/// it draws keeps its recordings.
///
/// Fails against a repaint that takes the second of its stretches over in place of the first: the
/// numbers go up with each repaint.
#[test]
fn a_child_painted_twice_at_one_place_is_numbered_alike_in_every_repaint() {
    let mut strips = Strips::default();
    let twice = drawn(|ctx| {
        ctx.paint_child(0);
        ctx.paint_child(0);
        ctx.paint_child(1);
    })
    .child(strips.next())
    .child(strips.next());
    let root = box_node(Window::new()).label("window").child(twice);
    let mut stage = Stage::of(root, strips);
    let _ = stage.frame();
    let first = stage.entries();
    for sunk in [3.0, 4.0, 5.0] {
        stage.set_sunk(1, sunk);
        let _ = stage.frame();
        assert_eq!(stage.entries(), first, "{sunk}");
    }
}

/// What an only child painted twice holds is in the content twice, and a repaint numbers both copies
/// as before, so that a change of a layer in it reaches both.
///
/// Fails against children of the second paint that say they lie where the ones of the first did: a
/// repaint takes them over for the first, the record names one of the two layers, and the other keeps
/// the old alpha.
#[test]
fn a_layer_in_an_only_child_painted_twice_changes_in_both_places() {
    let mut strips = Strips::default();
    let child = drawn(only_children)
        .child(
            box_node(Mounted::new(RenderOpacity::new(0.5)))
                .label("opacity")
                .child(strips.next()),
        )
        .child(strips.next());
    let twice = drawn(|ctx| {
        ctx.paint_child(0);
        ctx.paint_child(0);
    })
    .label("window")
    .child(child);
    let root = box_node(Mounted::new(RenderRepaintBoundary)).child(twice);
    let mut stage = Stage::of(root, strips);
    let alphas = |tree| -> Vec<f64> {
        (inspect::opacity_alphas(&tree).iter())
            .map(|alpha| (alpha * 100.0).round())
            .collect()
    };
    assert_eq!(alphas(stage.tree()), [50.0, 50.0]);
    let opacity = stage.labels.get("opacity").expect("it is labelled");
    for (sunk, alpha) in [(3.0, 0.25), (4.0, 0.75), (5.0, 0.5)] {
        stage.set_sunk(1, sunk);
        let shown = alphas(stage.tree());
        assert_eq!(shown[0], shown[1]);
        update_render_object::<Mounted<RenderOpacity>>(&mut stage.owner, opacity, |o| {
            o.update(&mut RenderOpacity::new(alpha))
        });
        assert_eq!(alphas(stage.tree()), [alpha * 100.0; 2], "after {sunk}");
    }
}

/// A child that had a sibling, and is painted twice in the frame it changes and is alone in, draws
/// its change in both places.
///
/// Fails against a second paint that looks up what the child left beside its sibling: the first one
/// spent the marks of the change, so the old picture stands for clean.
#[test]
fn a_changed_child_left_alone_and_painted_twice_shows_its_change_twice() {
    let mut strips = Strips::default();
    let twice = Rc::new(Cell::new(false));
    let paints = Rc::clone(&twice);
    let parent = drawn(move |ctx| {
        ctx.paint_child(0);
        ctx.paint_child(usize::from(!paints.get()));
    })
    .label("window")
    .child(strips.next())
    .child(strips.next());
    let mut stage = Stage::of(parent, strips);
    let _ = stage.frame();

    let [child, _] = stage.strips[..] else {
        unreachable!("two strips were mounted")
    };
    assert!(stage.owner.set_render_children(stage.window, &[child]));
    twice.set(true);
    stage.set_rise(0, 5.0);
    let risen = Rect::from_ltrb(0.0, -5.0, 100.0, 20.0);
    assert_eq!(stage.frame(), [risen, risen]);
}
