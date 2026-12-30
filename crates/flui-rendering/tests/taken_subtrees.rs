//! A repaint takes a clean child under a clip from the content it replaces and does not walk its
//! subtree (ADR-0617).
//!
//! That the scene is the one a walk of the whole tree would leave is held by `random_edits`; here is
//! what is walked. The fixture is `paint_reach`'s: a 100 x 50 window over 20 px strips, of which
//! 0, 1 and 2 show.

use flui_foundation::geometry::Rect;
use flui_objects::RenderOpacity;
use flui_rendering::layout::Mounted;
use flui_rendering::testing::{TreeNode, box_node};

use crate::measured_children::{drawn, only_children};
use crate::paint_reach::{STRIP_LABELS, Shape, Stage, Strips, Window, strip_at};

/// A row that paints its two strips where it stands, one over the other.
fn pair(strips: &mut Strips) -> TreeNode {
    drawn(only_children)
        .child(strips.next())
        .child(strips.next())
}

/// Three rows of two strips each, all in view.
fn pairs() -> Stage {
    let mut strips = Strips::default();
    let mut window = box_node(Window {
        pitch: 15.0,
        ..Window::new()
    })
    .label("window");
    for _ in 0..3 {
        window = window.child(pair(&mut strips));
    }
    Stage::of(window, strips)
}

/// What a frame of `stage` painted: how many more times each strip was, and how many subtrees were
/// taken.
fn frame(stage: &mut Stage) -> (Vec<usize>, u64) {
    let paints = stage.paints();
    let taken = stage.owner.probes();
    let _ = stage.frame();
    let now = stage.paints();
    let more = now.iter().zip(paints).map(|(now, then)| now - then);
    (
        more.collect(),
        stage.owner.probes().since(taken).subtrees_taken,
    )
}

/// Paints `stage`, then strip 0 again twice: the first repaint finds the rows that stand as they
/// were, and the second files where they lie.
fn warmed(stage: &mut Stage) -> Vec<Rect> {
    let shown = stage.frame();
    for _ in 0..2 {
        stage.set_sunk(0, 0.0);
        assert_eq!(frame(stage).1, 0);
    }
    shown
}

/// A change of one row in view paints that row, and the scene holds the same entries.
///
/// Fails against a repaint that walks every row in view: strips 0 and 2 are painted again.
#[test]
fn a_changed_row_is_painted_alone() {
    let mut stage = Stage::plain(Window::new());
    let shown = [strip_at(0, 0.0), strip_at(1, 0.0), strip_at(2, 0.0)];
    assert_eq!(warmed(&mut stage), shown);
    let entries = stage.entries();

    stage.set_sunk(1, 5.0);
    assert_eq!(frame(&mut stage), (vec![0, 1, 0, 0, 0], 2));
    let sunk = Rect::from_ltrb(0.0, 25.0, 100.0, 45.0);
    assert_eq!(stage.drawn(), [shown[0], sunk, shown[2]]);
    assert_eq!(stage.entries(), entries);
}

/// A row taken whole in one frame is known by its parts in the next: a change of one of its strips
/// paints that strip.
///
/// Fails against a repaint that files the row it took and not the strips in it: strip 1 is painted
/// with strip 0.
#[test]
fn a_row_that_was_taken_whole_is_taken_in_parts_when_one_of_them_changes() {
    let mut stage = pairs();
    let _ = warmed(&mut stage);

    // Rows 0 and 1 whole, and strip 4 of row 2.
    stage.set_sunk(5, 2.0);
    assert_eq!(frame(&mut stage), (vec![0, 0, 0, 0, 0, 1], 3));
    // Strip 1 of row 0, and rows 1 and 2.
    stage.set_sunk(0, 2.0);
    assert_eq!(frame(&mut stage), (vec![1, 0, 0, 0, 0, 0], 3));
}

/// A window that changed itself may have placed its rows anywhere: each is walked.
///
/// Fails against a repaint that takes a row by its own flags alone: the rows stay where they were.
#[test]
fn a_row_whose_parent_changed_is_walked() {
    let mut stage = Stage::plain(Window::new());
    let _ = warmed(&mut stage);
    stage.update_window(|window| window.scroll = 5.0);
    assert_eq!(frame(&mut stage), (vec![1, 1, 1, 0, 0], 0));
    let at = |strip| strip_at(strip, 5.0);
    assert_eq!(stage.drawn(), [at(0), at(1), at(2)]);
}

/// A row with a layer of its own is walked, and the rows beside it are taken.
///
/// Fails against a repaint that takes what is no chunk: the layer of the row is lost.
#[test]
fn a_row_with_a_layer_is_walked() {
    let mut stage = Stage::mount(Window::new(), |i, strip| match i {
        0 => box_node(Mounted::new(RenderOpacity::new(0.5))).child(strip),
        _ => strip,
    });
    let shown = warmed(&mut stage);
    stage.set_sunk(1, 0.0);
    assert_eq!(frame(&mut stage), (vec![1, 1, 0, 0, 0], 1));
    assert_eq!(stage.drawn(), shown);
}

/// A row with a layer in one of its parts is walked, and its other parts are taken, as are the rows
/// after it.
///
/// Fails against a repaint that reads past the runs inside the row it cannot take: everything
/// after the layer is painted.
#[test]
fn a_row_with_a_layer_in_it_is_taken_in_parts() {
    let mut strips = Strips::default();
    let faded = drawn(only_children)
        .child(box_node(Mounted::new(RenderOpacity::new(0.5))).child(strips.next()))
        .child(strips.next());
    let mut window = box_node(Window {
        pitch: 15.0,
        ..Window::new()
    })
    .label("window")
    .child(faded);
    for _ in 0..2 {
        window = window.child(pair(&mut strips));
    }
    let mut stage = Stage::of(window, strips);
    let shown = warmed(&mut stage);

    // Strip 1 of row 0, row 1 whole and strip 5 of row 2.
    stage.set_sunk(4, 0.0);
    assert_eq!(frame(&mut stage), (vec![1, 0, 0, 0, 1, 0], 3));
    assert_eq!(stage.drawn(), shown);
}

/// A row painted at two places of the window is taken at the first and walked at the second, and
/// each of its chunks keeps its name.
///
/// Fails against a repaint that takes a row without counting its chunks: both paints of the row
/// name their chunk the first.
#[test]
fn a_row_painted_twice_is_taken_once() {
    let mut stage = Stage::plain(Window {
        lift: 0.0,
        pitch: 10.0,
        ..Window::shaped(Shape::LastTwice)
    });
    let _ = warmed(&mut stage);
    let entries = stage.entries();
    stage.set_sunk(0, 1.0);
    let _ = frame(&mut stage);
    assert_eq!(stage.entries(), entries);
}

/// A row that moves to another window of the same content with its strips clean is painted where it
/// went, and no repaint after that takes it from where it was.
///
/// Fails against a repaint that takes a strip by the entries another place of the content held.
#[test]
fn a_row_that_moves_is_walked_where_it_goes() {
    let mut strips = Strips::default();
    let row = pair(&mut strips).label("row");
    let first = box_node(Window::new())
        .label("first")
        .child(row)
        .child(strips.next());
    let second = box_node(Window {
        scroll: -20.0,
        ..Window::new()
    })
    .label("second")
    .child(strips.next())
    .child(strips.next());
    let root = box_node(Window {
        pitch: 0.0,
        ..Window::new()
    })
    .label("window")
    .child(first)
    .child(second);
    let mut stage = Stage::of(root, strips);
    let _ = warmed(&mut stage);

    let id = |label| stage.labels.get(label).expect("a labelled node");
    let (row, first, second) = (id("row"), id("first"), id("second"));
    let [_, _, two, three, four] = stage.strips[..] else {
        panic!("{} strips", STRIP_LABELS.len());
    };
    let _ = stage.owner.set_render_children(second, &[row, three, four]);
    let _ = stage.owner.set_render_children(first, &[two]);
    for _ in 0..2 {
        // Row 0 of the second window, then its other two rows.
        let below = |top: f64| Rect::from_ltrb(0.0, top, 100.0, top + 20.0);
        assert_eq!(
            stage.frame(),
            [strip_at(0, 0.0), below(20.0), below(20.0), below(40.0)]
        );
        stage.set_sunk(3, 0.0);
    }
}
