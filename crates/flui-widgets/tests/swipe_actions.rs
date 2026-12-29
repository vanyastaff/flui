//! `SwipeActions`: rows of the `nested_scroll_channel` table in
//! `contracts.rs`. A 300 × 60 row at the top of a 300 × 300 window, Pin at
//! its leading edge and Delete then Archive at its trailing one; each action
//! reached by the swipe is the same command the row's alternatives perform
//! (its matrix rows sit in `gesture_alternatives`).

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::TextDirection;
use flui_painting::styling::Color;
use flui_protocol::input::ActionSequence;
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_testing::scenario::{HeldPointer, Tester};
use flui_view::{BoxedView, IntoView, ViewExt};
use flui_widgets::{
    Actions, CallbackAction, ColoredBox, Column, Directionality, GestureCommand, Intent,
    MenuPresenter, ScrollController, ScrollView, Semantics, SingleChildScrollView, SizedBox,
    SwipeAction, SwipeActions, SwipeActionsError, SwipeAlternative, SwipeEdge, Text,
};

use crate::nested_scroll::{DEVICES, Device, at, framed, line, seq, show};

/// The row's content.
const CONTENT: Color = Color::rgb(20, 120, 200);
/// A second row's content, under the first in a list.
const SECOND: Color = Color::rgb(200, 120, 20);

#[derive(Clone, Copy, Debug)]
struct Pin;
impl Intent for Pin {}

#[derive(Clone, Copy, Debug)]
struct Delete;
impl Intent for Delete {}

#[derive(Clone, Copy, Debug)]
struct Archive;
impl Intent for Archive {}

/// What the actions did, in order.
type Log = Rc<RefCell<Vec<&'static str>>>;

/// How a scene's row is configured.
#[derive(Clone, Copy, Default)]
struct Options {
    full_swipe: bool,
    rtl: bool,
    /// Delete's action panics.
    delete_panics: bool,
}

/// One row whose content is `color`, its actions logging into `log`.
fn row(color: Color, options: Options, log: &Log) -> BoxedView {
    let action = |label: &'static str| Text::new(label);
    let row = SwipeActions::try_new(
        ColoredBox::new(color).child(SizedBox::new(300.0, 60.0)),
        [SwipeAction::new(
            GestureCommand::new("Pin Alice", Pin),
            action("Pin"),
        )],
        [
            SwipeAction::new(
                GestureCommand::new("Delete Alice", Delete),
                action("Delete"),
            ),
            SwipeAction::new(
                GestureCommand::new("Archive Alice", Archive),
                action("Archive"),
            ),
        ],
        SwipeAlternative::PresentedMenu(MenuPresenter::new(|_ctx, _request| {})),
    )
    .expect("three labelled actions")
    .target("Alice");
    let row = if options.full_swipe {
        row.full_swipe(SwipeEdge::Trailing)
    } else {
        row
    };
    let (pin, delete, archive) = (Rc::clone(log), Rc::clone(log), Rc::clone(log));
    let panics = options.delete_panics;
    Actions::new(row)
        .action(CallbackAction::new(move |_ctx, _: &Pin| {
            pin.borrow_mut().push("Pin");
        }))
        .action(CallbackAction::new(move |_ctx, _: &Delete| {
            assert!(!panics, "intentional Delete action panic");
            delete.borrow_mut().push("Delete");
        }))
        .action(CallbackAction::new(move |_ctx, _: &Archive| {
            archive.borrow_mut().push("Archive");
        }))
        .boxed()
}

/// The row at the top of the window, in `options`' reading direction.
fn scene(options: Options, log: &Log) -> BoxedView {
    let direction = if options.rtl {
        TextDirection::Rtl
    } else {
        TextDirection::Ltr
    };
    Directionality::new(direction, Column::new(vec![row(CONTENT, options, log)])).boxed()
}

fn mount(view: impl IntoView) -> Tester {
    show(300.0, 300.0, view)
}

/// The left edge of the first rectangle the window's last frame painted `color`.
fn painted(t: &mut Tester, color: Color) -> f64 {
    let rects = t.frame().draw_list().rects_of(color);
    rects
        .first()
        .expect("the frame paints the row's content")
        .left()
}

/// Where the row's content is painted: its left edge.
fn content(t: &mut Tester) -> f64 {
    painted(t, CONTENT)
}

/// The same scene on a host of the test's own, for the rows that read what the scenario
/// tester has no name for: the input regions a window reports, and a panic of a frame.
mod host {
    use flui_animation::Vsync;
    use flui_view::environment::VsyncScope;
    use flui_view::{IntoView, ViewExt};

    use crate::anchored_drag::painted_at;
    use crate::common::LaidOut;
    use crate::nested_scroll::mounted;
    pub(super) use crate::nested_scroll::{press, settle, slow};

    pub(super) fn mount(view: impl IntoView) -> LaidOut {
        let vsync = Vsync::new();
        let mut laid = mounted(VsyncScope::new(vsync.clone(), view).boxed(), vsync);
        laid.tick();
        laid
    }

    /// Where the row's content is painted: its left edge.
    pub(super) fn content(laid: &LaidOut) -> f64 {
        painted_at(laid, super::CONTENT).0
    }
}

fn near(value: f64, target: f64) -> bool {
    (value - target).abs() < 0.5
}

/// A swipe toward the reading start reveals the trailing actions, one toward
/// the reading end the leading one: a release past halfway or a fling leaves
/// them shown, a short release or a fling back closes the row, and tapping a
/// revealed action closes the row and performs its command.
pub(crate) fn swipe_actions_reveal_settle_and_perform_a_tapped_action() {
    for device in DEVICES {
        let log = Log::default();
        let mut t = mount(scene(Options::default(), &log));
        let play = |t: &mut Tester, sequence: ActionSequence| {
            t.perform(&sequence);
            t.settle();
            content(t)
        };
        assert!(
            near(
                play(&mut t, seq::slow(device, at(250.0, 30.0), at(220.0, 30.0))),
                0.0
            ),
            "{device:?}: short of halfway the row closes again"
        );
        let opened = play(&mut t, seq::slow(device, at(250.0, 30.0), at(120.0, 30.0)));
        assert!(
            near(opened, -160.0),
            "{device:?}: past halfway Delete and Archive stay shown, at {opened}"
        );
        // Delete is the trailing edge's first action: at the row's edge.
        assert!(near(play(&mut t, seq::press(device, at(260.0, 30.0))), 0.0));
        assert_eq!(*log.borrow(), ["Delete"], "{device:?}: the tap deleted");
        assert!(
            near(
                play(&mut t, seq::fling(device, at(250.0, 30.0), at(220.0, 30.0))),
                -160.0
            ),
            "{device:?}: a fling opens the row"
        );
        assert!(
            near(
                play(&mut t, seq::fling(device, at(100.0, 30.0), at(130.0, 30.0))),
                0.0
            ),
            "{device:?}: a fling back closes it"
        );
        assert!(
            near(
                play(&mut t, seq::slow(device, at(50.0, 30.0), at(150.0, 30.0))),
                80.0
            ),
            "{device:?}: a swipe toward the reading end shows Pin"
        );
        assert!(near(play(&mut t, seq::press(device, at(40.0, 30.0))), 0.0));
        assert_eq!(
            *log.borrow(),
            ["Delete", "Pin"],
            "{device:?}: the tap pinned"
        );
    }
}

/// With a full swipe, a release far past the trailing actions performs the
/// edge's first action once and closes the row; without one, the same
/// release leaves the actions shown.
pub(crate) fn swipe_actions_full_swipe_performs_the_first_action_on_release() {
    for device in DEVICES {
        for full_swipe in [true, false] {
            let log = Log::default();
            let options = Options {
                full_swipe,
                ..Options::default()
            };
            let mut t = mount(scene(options, &log));
            t.perform(&seq::slow(device, at(270.0, 30.0), at(5.0, 30.0)));
            t.settle();
            let (expected_log, expected_at): (&[&str], f64) = if full_swipe {
                (&["Delete"], 0.0)
            } else {
                (&[], -160.0)
            };
            assert_eq!(
                *log.borrow(),
                expected_log,
                "{device:?}, full swipe {full_swipe}: what the release performed"
            );
            let at_rest = content(&mut t);
            assert!(
                near(at_rest, expected_at),
                "{device:?}, full swipe {full_swipe}: the row rests at {at_rest}"
            );
        }
    }
}

/// Under right-to-left text the trailing actions are at the left: a swipe to
/// the right reveals them, Delete outermost at the row's left edge.
pub(crate) fn swipe_actions_mirror_right_to_left() {
    for device in DEVICES {
        let log = Log::default();
        let options = Options {
            rtl: true,
            ..Options::default()
        };
        let mut t = mount(scene(options, &log));
        t.perform(&seq::slow(device, at(50.0, 30.0), at(180.0, 30.0)));
        t.settle();
        assert!(
            near(content(&mut t), 160.0),
            "{device:?}: the content moved right, at {}",
            content(&mut t)
        );
        t.perform(&seq::press(device, at(40.0, 30.0)));
        t.settle();
        assert_eq!(
            *log.borrow(),
            ["Delete"],
            "{device:?}: Delete is at the left"
        );
        assert!(near(content(&mut t), 0.0), "{device:?}: and the row closed");
    }
}

/// Swipe rows in a vertical list share each contact by axis: a horizontal
/// swipe opens the row under it and leaves the list, a vertical drag on a row
/// scrolls the list and leaves the rows closed.
pub(crate) fn swipe_rows_in_a_vertical_list_share_contacts_by_axis() {
    for device in DEVICES {
        let (log, list) = (Log::default(), ScrollController::new());
        let rows = Column::new(vec![
            row(CONTENT, Options::default(), &log),
            row(SECOND, Options::default(), &log),
            SizedBox::new(300.0, 1000.0).boxed(),
        ]);
        let mut t = mount(
            SingleChildScrollView::new()
                .controller(list.clone())
                .child(rows),
        );
        t.perform(&seq::slow(device, at(250.0, 90.0), at(120.0, 90.0)));
        t.settle();
        assert!(
            near(painted(&mut t, SECOND), -160.0) && near(content(&mut t), 0.0),
            "{device:?}: the horizontal swipe opened the second row only"
        );
        assert_eq!(list.pixels(), 0.0, "{device:?}: the list did not move");
        t.perform(&seq::slow(device, at(150.0, 55.0), at(150.0, 0.0)));
        t.settle();
        assert!(
            list.pixels() > 20.0,
            "{device:?}: a vertical drag on a row scrolls the list, at {}",
            list.pixels()
        );
        assert!(
            near(content(&mut t), 0.0),
            "{device:?}: and the row it went down on stays closed"
        );
        assert!(log.borrow().is_empty());
    }
}

/// A touch that goes down in the window's system-gesture strip at either
/// side is the operating system's edge swipe (going back): the row does not
/// take it, and asks the OS to exclude nothing. A mouse there, or a touch
/// just inside the strip, swipes the row.
pub(crate) fn swipe_actions_leave_the_system_edges_to_the_os() {
    use flui_platform::input::regions::InputRegionKind;
    let rows: [(&str, Device, f64, f64, f64); 5] = [
        ("a touch at the left edge", Device::Touch, 8.0, 150.0, 0.0),
        (
            "a touch at the right edge",
            Device::Touch,
            292.0,
            150.0,
            0.0,
        ),
        ("a mouse at the left edge", Device::Mouse, 8.0, 150.0, 80.0),
        (
            "a touch inside the left strip",
            Device::Touch,
            30.0,
            150.0,
            80.0,
        ),
        (
            "a touch inside the right strip",
            Device::Touch,
            270.0,
            120.0,
            -160.0,
        ),
    ];
    for (name, device, from, to, rest) in rows {
        let log = Log::default();
        let mut laid = host::mount(scene(Options::default(), &log));
        laid.replay(&host::slow(device, at(from, 30.0), at(to, 30.0)));
        host::settle(&mut laid);
        assert!(
            near(host::content(&laid), rest),
            "{name}: the row rests at {}, not {rest}",
            host::content(&laid)
        );
        let excluded = laid.window().input_region_updates().iter().any(|update| {
            update
                .iter()
                .any(|region| region.kind() == InputRegionKind::SystemGestureExclusion)
        });
        assert!(!excluded, "{name}: the row excludes no system gesture");
    }
}

/// Unmounting a row in the middle of a full swipe performs nothing; the row
/// mounted again rests closed and swipes on.
pub(crate) fn swipe_actions_unmounted_mid_swipe_perform_nothing() {
    let log = Log::default();
    let options = Options {
        full_swipe: true,
        ..Options::default()
    };
    let mut t = mount(scene(options, &log));
    let finger = HeldPointer::touch();
    finger.press(&mut t, seq::point(at(270.0, 30.0)));
    for step in 1..=10 {
        t.pump_for(Duration::from_millis(16));
        finger.move_to(&mut t, seq::point(at(270.0 - f64::from(step) * 25.0, 30.0)));
    }
    t.pump();
    assert!(
        content(&mut t) < -200.0,
        "the swipe is past its actions: {}",
        content(&mut t)
    );
    t.replace_root(framed(300.0, 300.0, SizedBox::new(300.0, 60.0)));
    finger.release(&mut t);
    t.settle();
    assert!(
        log.borrow().is_empty(),
        "the unmounted row performed nothing"
    );
    t.replace_root(framed(300.0, 300.0, scene(options, &log)));
    t.settle();
    assert!(near(content(&mut t), 0.0), "the row mounts closed");
    t.perform(&seq::slow(Device::Touch, at(270.0, 30.0), at(5.0, 30.0)));
    t.settle();
    assert_eq!(*log.borrow(), ["Delete"], "and its full swipe works");
}

/// An action that panics leaves the row closed: the close is committed
/// before the command runs, whether a tap or a full swipe performed it, and
/// the next swipe works.
pub(crate) fn a_panicking_swipe_action_leaves_the_row_closed() {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    let log = Log::default();
    let options = Options {
        full_swipe: true,
        delete_panics: true,
        ..Options::default()
    };
    let mut laid = host::mount(scene(options, &log));
    laid.replay(&host::slow(Device::Touch, at(250.0, 30.0), at(120.0, 30.0)));
    host::settle(&mut laid);
    assert!(near(host::content(&laid), -160.0), "open");
    let tapped = catch_unwind(AssertUnwindSafe(|| {
        laid.replay(&host::press(Device::Touch, at(260.0, 30.0)));
    }));
    let payload = tapped.expect_err("the tapped action's panic reaches the caller");
    assert_eq!(
        payload.downcast_ref::<&str>().copied(),
        Some("intentional Delete action panic")
    );
    host::settle(&mut laid);
    assert!(
        near(host::content(&laid), 0.0),
        "the tap closed the row first"
    );

    let swiped = catch_unwind(AssertUnwindSafe(|| {
        laid.replay(&host::slow(Device::Touch, at(270.0, 30.0), at(5.0, 30.0)));
        host::settle(&mut laid);
    }));
    let payload = swiped.expect_err("the full swipe's panic reaches the frame");
    assert_eq!(
        payload.downcast_ref::<&str>().copied(),
        Some("intentional Delete action panic")
    );
    host::settle(&mut laid);
    assert!(
        near(host::content(&laid), 0.0),
        "the full swipe closed the row first"
    );

    laid.replay(&host::slow(Device::Touch, at(250.0, 30.0), at(120.0, 30.0)));
    host::settle(&mut laid);
    laid.replay(&host::press(Device::Touch, at(180.0, 30.0)));
    host::settle(&mut laid);
    assert_eq!(*log.borrow(), ["Archive"], "the row works on");
}

/// A cancelled contact undoes its swipe: past the full swipe it performs
/// nothing and the row returns closed; from an open row it returns open.
pub(crate) fn a_cancelled_swipe_returns_where_it_began() {
    let cancelled = |from: f64, to: f64| {
        let (first, rest) = (at(from, 30.0), line(at(from, 30.0), at(to, 30.0), 8));
        let moved = rest
            .iter()
            .fold(Pointer::touch(seq::point(first)).down(), |contact, next| {
                contact.move_to(seq::point(*next), Duration::from_millis(16))
            });
        Gesture::new().pointer(moved.cancel()).build()
    };
    let log = Log::default();
    let options = Options {
        full_swipe: true,
        ..Options::default()
    };
    let mut t = mount(scene(options, &log));
    t.perform(&cancelled(270.0, 5.0));
    t.settle();
    assert!(
        log.borrow().is_empty(),
        "a cancelled full swipe performs nothing"
    );
    assert!(near(content(&mut t), 0.0), "and returns the row closed");
    t.perform(&seq::slow(Device::Touch, at(250.0, 30.0), at(120.0, 30.0)));
    t.settle();
    t.perform(&cancelled(100.0, 20.0));
    t.settle();
    assert!(
        near(content(&mut t), -160.0),
        "a cancelled drag of an open row leaves it open, at {}",
        content(&mut t)
    );
}

/// A row needs an action, and its commands must be told apart.
pub(crate) fn swipe_actions_refuse_rows_without_distinct_actions() {
    let menu = || SwipeAlternative::PresentedMenu(MenuPresenter::new(|_ctx, _request| {}));
    let none = SwipeActions::try_new(SizedBox::shrink(), [], [], menu());
    assert_eq!(none.err(), Some(SwipeActionsError::NoActions));
    let twice = SwipeActions::try_new(
        SizedBox::shrink(),
        [SwipeAction::new(
            GestureCommand::new("Delete", Delete),
            SizedBox::shrink(),
        )],
        [SwipeAction::new(
            GestureCommand::new("Delete", Archive),
            SizedBox::shrink(),
        )],
        menu(),
    );
    assert!(matches!(twice, Err(SwipeActionsError::Alternatives(_))));
}

/// The actions stand under the row in the paint order. A revealed one is read where it is seen:
/// a leading one before the content, a trailing one after it.
#[test]
fn a_revealed_action_is_read_on_its_side_of_the_content() {
    let device = DEVICES[0];
    // An element of its own: a text alone would name the row, which is read before both.
    let content = Semantics::new().container(true).child(Text::new("Message"));
    for (to, order) in [(120.0, ["Message", "Delete"]), (350.0, ["Pin", "Message"])] {
        let row = SwipeActions::try_new(
            SizedBox::new(300.0, 60.0).child(content.clone()),
            [SwipeAction::new(
                GestureCommand::new("Pin Alice", Pin),
                Text::new("Pin"),
            )],
            [SwipeAction::new(
                GestureCommand::new("Delete Alice", Delete),
                Text::new("Delete"),
            )],
            SwipeAlternative::PresentedMenu(MenuPresenter::new(|_ctx, _request| {})),
        )
        .expect("two labelled actions");
        let mut t = mount(
            Actions::new(Column::new(vec![row.boxed()]))
                .action(CallbackAction::new(|_ctx, _: &Pin| {}))
                .action(CallbackAction::new(|_ctx, _: &Delete| {})),
        );
        t.perform(&seq::slow(device, at(235.0, 30.0), at(to, 30.0)));
        t.settle();
        let tree = t.snapshot();
        let read: Vec<_> = flui_testing::scenario::tree::nodes_below_window(&tree)
            .into_iter()
            .filter_map(|node| node.name.as_deref())
            .filter_map(|name| {
                ["Message", "Pin", "Delete"]
                    .into_iter()
                    .find(|label| name.starts_with(label))
            })
            .collect();
        assert_eq!(read, order, "swiped to {to}");
    }
}
