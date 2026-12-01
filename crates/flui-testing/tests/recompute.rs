//! A tree held to its recomputation (ADR-0406 §3): `Tester::recompute` compares the settled
//! frame with the frame a reassemble computed whole.

use std::cell::Cell;
use std::rc::Rc;

use flui_painting::styling::Color;
use flui_testing::frame::Seam;
use flui_testing::scenario::{TestError, TestWindow, Tester};
use flui_view::prelude::*;
use flui_view::testing::stale::UnheardRead;
use flui_widgets::{ColoredBox, Column, SizedBox, Text};

/// The seams a capture of a mounted window holds until the semantics, the engine and the
/// renderer have a record.
const HELD: [Seam; 5] = [
    Seam::Build,
    Seam::Configuration,
    Seam::Layout,
    Seam::Paint,
    Seam::Scene,
];

/// A tree with no stale result: a frame computed whole is the frame its incremental path
/// presented, at every seam, and the recomputation can be asked again.
///
/// Fails if a seam's record depends on how the frame was reached (an id, a count of rebuilds,
/// a mark), or if the verb compares nothing.
#[test]
fn a_tree_with_no_stale_result_holds_its_recomputation() {
    let mut t = Tester::mount(Column::new((
        SizedBox::new(40.0, 20.0).child(ColoredBox::new(Color::rgb(10, 20, 30))),
        Text::new("Hello"),
    )));
    let first = t.recompute();
    assert_eq!(first.held, HELD);
    assert!(first.frames.get() >= 1);
    assert_eq!(t.recompute().held, HELD, "a recomputed frame holds again");
}

/// A stale result of this layer that a reassemble repairs: what a row plants in the view under
/// test, by changing what it reads without telling the framework.
struct Row {
    name: &'static str,
    /// Builds the planted view over its knob, and turns the knob.
    plant: fn() -> Planted,
    /// The seam the two captures part at.
    blamed: Seam,
}

/// A planted view, and what turns the knob it reads without a dependency.
struct Planted {
    view: BoxedView,
    turn: Box<dyn Fn()>,
}

/// A view that builds another kind of view once its knob turns.
fn another_kind() -> Planted {
    let boxed = Rc::new(Cell::new(false));
    let read = Rc::clone(&boxed);
    let view = UnheardRead::new(move || {
        if read.get() {
            ColoredBox::new(Color::rgb(1, 2, 3)).into_view().boxed()
        } else {
            SizedBox::new(10.0, 10.0).into_view().boxed()
        }
    });
    Planted {
        view: view.into_view().boxed(),
        turn: Box::new(move || boxed.set(true)),
    }
}

/// A view that configures its child with another value once its knob turns.
fn another_value() -> Planted {
    let width = Rc::new(Cell::new(10.0));
    let read = Rc::clone(&width);
    let view = UnheardRead::new(move || SizedBox::new(read.get(), 10.0).into_view().boxed());
    Planted {
        view: view.into_view().boxed(),
        turn: Box::new(move || width.set(30.0)),
    }
}

/// Each defect of ADR-0406 §3's table a kit can plant is named at its seam: the settled frame
/// keeps the stale result, the frame the reassemble computed whole does not, and the first seam
/// that differs while what it reads is equal is the one blamed. After the verb the window holds
/// the frame computed whole, so the next recomputation holds.
///
/// Fails if the verb compares a frame with itself, blames a seam that only reads the stale one,
/// or leaves the stale frame in place.
#[test]
fn a_planted_stale_result_is_named_at_its_seam() {
    let rows = [
        Row {
            name: "a build that is not a function of its inputs",
            plant: another_kind,
            blamed: Seam::Build,
        },
        Row {
            name: "an element that did not rebuild when what it reads changed",
            plant: another_value,
            blamed: Seam::Configuration,
        },
    ];
    for row in &rows {
        let Planted { view, turn } = (row.plant)();
        let mut t = Tester::mount(Column::new((view, Text::new("beside"))));
        drop(t.settle());
        turn();
        match t.try_recompute() {
            Err(TestError::Stale { divergences, .. }) => assert_eq!(
                divergences
                    .blamed
                    .iter()
                    .map(|parted| parted.seam)
                    .collect::<Vec<Seam>>(),
                [row.blamed],
                "{}: {divergences:?}",
                row.name
            ),
            other => panic!("{}: the recomputation answered {other:?}", row.name),
        }
        assert_eq!(t.recompute().held, HELD, "{}: repaired", row.name);
    }
}

/// A hidden window presents no frame for the reassemble, so nothing is recomputed, and the verb
/// says so rather than holding.
///
/// Fails if a recomputation that presented no frame compares the settled frame with itself and
/// passes.
#[test]
fn recompute_of_a_hidden_window_is_refused() {
    let mut t = Tester::mount_in(SizedBox::new(10.0, 10.0), TestWindow::default());
    t.platform().set_window_visible(false);
    drop(t.settle());
    assert!(
        matches!(t.try_recompute(), Err(TestError::NotRecomputed { .. })),
        "a hidden window is not recomputed"
    );
}
