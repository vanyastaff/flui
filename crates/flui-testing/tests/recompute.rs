//! A tree held to its recomputation (ADR-0406 §3): `Tester::recompute` compares the settled
//! frame with the frame a reassemble computed whole.

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::geometry::Size;
use flui_objects::TranslationFraction;
use flui_painting::styling::Color;
use flui_platform::{SystemPreferences, WindowExtent, WindowMode};
use flui_rendering::testing::stale::RenderUnmarked;
use flui_testing::frame::Seam;
use flui_testing::scenario::{TestError, TestWindow, Tester};
use flui_view::WindowHandle;
use flui_view::prelude::*;
use flui_view::testing::stale::{UnheardRead, Unmarked};
use flui_widgets::{AnimatedSlide, ColoredBox, Column, IntrinsicWidth, SizedBox, Text};

/// The seams a capture of a mounted window holds, its semantics on, until the engine and the
/// renderer have a record.
const HELD: [Seam; 6] = [
    Seam::Build,
    Seam::Configuration,
    Seam::Layout,
    Seam::Paint,
    Seam::Semantics,
    Seam::Scene,
];

/// A tree with no stale result: a frame computed whole is the frame its incremental path
/// presented, at every seam, the reassemble presents one frame, and the recomputation can be
/// asked again.
///
/// Fails if a seam's record depends on how the frame was reached (an id, a count of rebuilds,
/// a mark), if the verb compares nothing, or if it counts the frames it did not present.
#[test]
fn a_tree_with_no_stale_result_holds_its_recomputation() {
    let mut t = Tester::mount(Column::new((
        SizedBox::new(40.0, 20.0).child(ColoredBox::new(Color::rgb(10, 20, 30))),
        Text::new("Hello"),
    )));
    let first = t.recompute();
    assert_eq!(first.held, HELD);
    assert_eq!(first.frames.get(), 1, "one reassemble presents one frame");
    assert_eq!(t.recompute().held, HELD, "a recomputed frame holds again");
}

/// A box of a fixed size keeps its layout while the window around it grows, and is no stale
/// result for that.
///
/// Fails if a node that keeps its layout keeps the constraints it was laid out under too: the
/// reassemble lays it out under the new ones.
#[test]
fn a_box_that_kept_its_layout_through_a_resize_holds_its_recomputation() {
    let mut t = Tester::mount(Column::new((
        SizedBox::new(40.0, 20.0).child(ColoredBox::new(Color::rgb(10, 20, 30))),
        Text::new("Hello"),
    )));
    t.resize(1000, 700, std::num::NonZeroU32::MIN);
    assert_eq!(t.recompute().held, HELD);
}

/// Work the test queued before the verb is settled before the frame is captured: the settled
/// frame is the one the queued work presents, not the one before it.
///
/// Fails if the verb captures the frame before it settles, which parts the two captures at the
/// work the settle would have done and blames the tree for it.
#[test]
fn work_queued_before_a_recomputation_is_settled_first() {
    let mut t = Tester::mount(Column::new((Text::new("Hello"), SizedBox::new(10.0, 10.0))));
    t.platform().set_system_preferences(
        SystemPreferences::default()
            .with_text_scale(2.0)
            .expect("a finite text scale"),
    );
    assert_eq!(t.recompute().held, HELD);
}

/// A child that slides to its place by a motion track has come to rest there when the frame is
/// captured, though the tree asked for no frame while it slid.
///
/// Fails if a window counts as settled at the time its track settles, which falls between two
/// ticks: the settled frame then shows the slide a tick short of its rest, and the reassembled
/// one shows it there.
#[test]
fn a_slide_rests_before_its_recomputation() {
    let slid = |by| {
        let to = TranslationFraction::new(by, 0.0);
        AnimatedSlide::new(to).child(SizedBox::new(40.0, 20.0))
    };
    let mut t = Tester::mount(Column::new((slid(0.0),)));
    t.replace_root(Column::new((slid(1.0),)));
    assert_eq!(t.recompute().held, HELD);
}

/// A stale result of this layer that a reassemble repairs: what a row plants in the view under
/// test, by changing what it reads without telling the framework.
struct Row {
    name: &'static str,
    /// Builds the planted view over its knob, and turns the knob.
    plant: fn() -> Planted,
    /// The seam the two captures part at.
    blamed: Seam,
    /// A part of the settled frame's first line that differs.
    ours: &'static str,
    /// A part of the recomputed frame's first line that differs.
    theirs: &'static str,
}

/// A planted view, and what turns the knob it reads without a dependency.
pub(crate) struct Planted {
    pub(crate) view: BoxedView,
    pub(crate) turn: Box<dyn Fn()>,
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

/// A render object that lays itself out at another size once its knob turns, with no layout
/// mark.
pub(crate) fn another_size() -> Planted {
    let width = Rc::new(Cell::new(10.0));
    let view = Unmarked::new(RenderUnmarked::sized(Rc::clone(&width)));
    Planted {
        view: view.into_view().boxed(),
        turn: Box::new(move || width.set(30.0)),
    }
}

/// A render object whose intrinsic width another one memoized, and which answers another once
/// its knob turns, with no layout mark.
fn another_intrinsic() -> Planted {
    let width = Rc::new(Cell::new(10.0));
    let view =
        IntrinsicWidth::new().child(Unmarked::new(RenderUnmarked::intrinsic(Rc::clone(&width))));
    Planted {
        view: view.into_view().boxed(),
        turn: Box::new(move || width.set(30.0)),
    }
}

/// A render object that paints itself in another colour once its knob turns, with no paint
/// mark.
fn another_color() -> Planted {
    let color = Rc::new(Cell::new(Color::rgb(1, 2, 3)));
    let view = Unmarked::new(RenderUnmarked::colored(Rc::clone(&color)));
    Planted {
        view: view.into_view().boxed(),
        turn: Box::new(move || color.set(Color::rgb(200, 100, 50))),
    }
}

/// A render object announced by another label once its knob turns, with no semantics mark.
pub(crate) fn another_label() -> Planted {
    let label = Rc::new(Cell::new("first"));
    let view = Unmarked::new(RenderUnmarked::labeled(Rc::clone(&label)));
    Planted {
        view: view.into_view().boxed(),
        turn: Box::new(move || label.set("second")),
    }
}

/// Each defect of ADR-0406 §3's table a kit can plant is named at its seam: the settled frame
/// keeps the stale result, the frame the reassemble computed whole does not, and the first seam
/// that differs while what it reads is equal is the one blamed, with its first line that differs
/// in the error's message. After the verb the window holds the frame computed whole, so the next
/// recomputation holds.
///
/// Fails if the verb compares a frame with itself, blames a seam that only reads the stale one,
/// names a line the stale result did not write, leaves the seam or its line out of the message,
/// or leaves the stale frame in place.
#[test]
fn a_planted_stale_result_is_named_at_its_seam() {
    let rows = [
        Row {
            name: "a build that is not a function of its inputs",
            plant: another_kind,
            blamed: Seam::Build,
            ours: "SizedBox",
            theirs: "ColoredBox",
        },
        Row {
            name: "an element that did not rebuild when what it reads changed",
            plant: another_value,
            blamed: Seam::Configuration,
            ours: "10",
            theirs: "30",
        },
        Row {
            name: "a render object that changed its size without a layout mark",
            plant: another_size,
            blamed: Seam::Layout,
            ours: "size=10x10",
            theirs: "size=30x10",
        },
        Row {
            name: "a memoized intrinsic that outlived its input",
            plant: another_intrinsic,
            blamed: Seam::Layout,
            ours: "size=10x10",
            theirs: "size=30x10",
        },
        Row {
            name: "a render object that changed what it paints without a paint mark",
            plant: another_color,
            blamed: Seam::Paint,
            ours: "r: 0.003921569",
            theirs: "r: 0.78431374",
        },
        Row {
            name: "a render object that changed what it announces without a semantics mark",
            plant: another_label,
            blamed: Seam::Semantics,
            ours: "first",
            theirs: "second",
        },
    ];
    for row in &rows {
        let Planted { view, turn } = (row.plant)();
        let mut t = Tester::mount(Column::new((view, Text::new("beside"))));
        drop(t.settle());
        turn();
        let error = t.try_recompute();
        let Err(TestError::Stale { divergences, .. }) = &error else {
            panic!("{}: the recomputation answered {error:?}", row.name);
        };
        let [parted] = divergences.blamed.as_slice() else {
            panic!("{}: one seam is blamed, not {divergences:?}", row.name);
        };
        assert_eq!(parted.seam, row.blamed, "{}: {parted}", row.name);
        assert!(
            parted.ours.contains(row.ours) && parted.theirs.contains(row.theirs),
            "{}: the first line that differs is the planted one: {parted}",
            row.name
        );
        let message = error
            .as_ref()
            .expect_err("the recomputation parted")
            .to_string();
        assert!(
            message.starts_with("the frame computed whole parts from the settled frame\n")
                && message.contains(&parted.to_string()),
            "{}: the message names the seam and its line: {message}",
            row.name
        );
        drop(error);
        assert_eq!(t.recompute().held, HELD, "{}: repaired", row.name);
    }
}

/// A hidden window would present no frame for the reassemble, so nothing is recomputed, the
/// verb says so rather than holding, and it sends no reassemble: once the window is shown, the
/// stale result it holds is still named.
///
/// Fails if a recomputation that presented no frame compares the settled frame with itself and
/// passes, or if the refused verb leaves a reassemble applied unseen, which makes the next
/// settled frame one computed whole.
#[test]
fn recompute_of_a_hidden_window_is_refused() {
    let Planted { view, turn } = another_value();
    let mut t = Tester::mount_in(view, TestWindow::default());
    drop(t.settle());
    t.platform().set_window_visible(false);
    turn();
    let refused = t.try_recompute();
    let Err(TestError::NotRecomputed { .. }) = &refused else {
        panic!("a hidden window is not recomputed: {refused:?}");
    };
    let message = refused.expect_err("refused").to_string();
    assert!(
        message.starts_with(
            "the window presented no frame for the reassemble, so nothing was recomputed\n"
        ),
        "{message}"
    );
    t.platform().set_window_visible(true);
    assert!(
        matches!(t.try_recompute(), Err(TestError::Stale { .. })),
        "the stale result outlived the refusal"
    );
}

/// What an application asks of the window it is recomputed in, at each build once its knob
/// turns, counting the asks.
#[derive(Clone, StatefulView)]
struct AsksItsWindow {
    turned: Rc<Cell<bool>>,
    ask: fn(&WindowHandle),
    asked: Rc<Cell<u32>>,
}

impl std::fmt::Debug for AsksItsWindow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AsksItsWindow")
            .field("turned", &self.turned.get())
            .finish_non_exhaustive()
    }
}

/// The window the state was born with.
struct AsksItsWindowState {
    window: Option<WindowHandle>,
}

impl StatefulView for AsksItsWindow {
    type State = AsksItsWindowState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        AsksItsWindowState {
            window: ctx.window(),
        }
    }
}

impl ViewState<AsksItsWindow> for AsksItsWindowState {
    fn build(&self, view: &AsksItsWindow, _ctx: &dyn BuildContext) -> impl IntoView {
        if view.turned.get()
            && let Some(window) = &self.window
        {
            (view.ask)(window);
            view.asked.set(view.asked.get() + 1);
        }
        SizedBox::new(10.0, 10.0)
    }
}

/// A window the application closed presents nothing more: the verb answers the settle's
/// refusal, without unwinding.
///
/// Fails if the verb unwinds on a closed window, or answers it with anything but the settle's
/// refusal.
#[test]
fn recompute_of_a_closed_window_answers_the_settle() {
    let mut t = Tester::mount_in(
        AsksItsWindow {
            turned: Rc::new(Cell::new(true)),
            ask: |window| window.request_close().expect("the window is open"),
            asked: Rc::default(),
        },
        TestWindow::default(),
    );
    drop(t.try_settle());
    let answered = t.try_recompute();
    let Err(TestError::Agent { diagnosis, .. }) = &answered else {
        panic!("a closed window is not recomputed: {answered:?}");
    };
    assert_eq!(
        diagnosis.verb, "settle",
        "the settle refused it: {diagnosis}"
    );
}

/// A scenario's window keeps the size it was built to, a resize its tree asks for while the
/// reassemble rebuilds it included, so the two captures are compared.
///
/// Fails if the headless window carries out a resize, which would leave the verb two captures
/// of windows of two sizes to compare, or if the reassemble does not rebuild the tree that asks.
#[test]
fn a_resize_asked_by_the_reassemble_leaves_the_window_compared() {
    let turned = Rc::new(Cell::new(false));
    let asked = Rc::new(Cell::new(0));
    let mut t = Tester::mount_in(
        AsksItsWindow {
            turned: Rc::clone(&turned),
            ask: |window| {
                let extent =
                    WindowExtent::try_new(Size::new(123.0, 45.0)).expect("a finite extent");
                assert!(
                    window.set_size(extent).is_err(),
                    "the window keeps its size"
                );
            },
            asked: Rc::clone(&asked),
        },
        TestWindow::default(),
    );
    drop(t.settle());
    turned.set(true);
    assert_eq!(t.recompute().held, HELD);
    assert_eq!(asked.get(), 1, "the reassemble rebuilt the tree that asks");
}

/// A tree that minimizes its window as the reassemble rebuilds it still presents the frame the
/// reassemble computed: the window takes the mode at once and the UI runtime hears of it at the
/// next turn, after that frame. So a recomputation that sent its reassemble always has a frame
/// to compare.
///
/// Fails if a window the rebuilt tree hides presents no frame for the reassemble, which leaves
/// the verb nothing computed whole to compare.
#[test]
fn a_window_the_reassemble_minimizes_presents_the_frame_it_computed() {
    let turned = Rc::new(Cell::new(false));
    let asked = Rc::new(Cell::new(0));
    let mut t = Tester::mount_in(
        AsksItsWindow {
            turned: Rc::clone(&turned),
            ask: |window| {
                window
                    .set_mode(WindowMode::Minimized)
                    .expect("the window minimizes");
            },
            asked: Rc::clone(&asked),
        },
        TestWindow::default(),
    );
    drop(t.settle());
    turned.set(true);
    let recomputed = t.recompute();
    assert_eq!(
        (recomputed.held, recomputed.frames.get()),
        (HELD.to_vec(), 1)
    );
    assert_eq!(asked.get(), 1, "the reassemble rebuilt the tree that asks");
}
