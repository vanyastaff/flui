//! `PageView` is a `Scrollable` with a page `SnapPolicy`: a release settles on
//! a page, the scroll keys turn pages, the pager admits the device kinds its
//! author names, and assistive technology reads which page is showing.
//!
//! The tests run on the scenario `Tester` except the ones whose read the
//! Tester lacks, which keep the widget harness (the `lay_out` entry of
//! `docs/gaps.md` lists the reads):
//! `a_page_view_turns_pages_with_the_scroll_keys` asks the focus manager
//! whether a key was handled and where the focus went,
//! `assistive_technology_is_offered_only_the_turns_the_page_can_make` and
//! `a_turn_withdrawn_from_the_offer_is_refused_to_an_agent_too` read and send
//! a node's custom actions.

use std::cell::{Cell, RefCell};
use std::num::NonZeroU32;
use std::rc::Rc;
use std::time::Duration;

use flui_animation::{Curve, SharedCurve, Vsync, curves};
use flui_foundation::TextDirection;
use flui_foundation::geometry::{Axis, Offset, Size, Vec2};
use flui_interaction::events::{Code, Key, KeyPress, KeyState, Modifiers, NamedKey};
use flui_interaction::gesture::{GestureSettings, PanClaim};
use flui_painting::styling::Color;
use flui_platform::input::capabilities::PointerKindSet;
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::{ActionSequence, PointerDevice};
use flui_rendering::view::ViewportOffset;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::gesture::{Gesture, Pointer, Wheel};
use flui_testing::scenario::matcher::{exists, gone};
use flui_testing::scenario::{Tester, find};
use flui_view::environment::VsyncScope;
use flui_view::prelude::*;
use flui_view::{BoxedView, RebuildHandle, RebuildReason, StatefulView, ViewExt};
use flui_widgets::{
    Center, ColoredBox, Directionality, PageController, PageView, PanClaimRegion, SizedBox,
    ViewportFraction,
};

use crate::common::{LaidOut, lay_out_animated, pager_alternatives, tight};
use crate::gesture_settings::SettingsScope;
use flui_testing::scenario::HeldPointer;

const PAGE: f64 = 300.0;

fn pages(count: u8) -> Vec<BoxedView> {
    (0..count)
        .map(|index| {
            ColoredBox::new(Color::rgb(40 * index, 20, 30))
                .into_view()
                .boxed()
        })
        .collect()
}

/// `view` in a window of exactly one page.
fn show(view: impl IntoView) -> Tester {
    Tester::mount(Constrain::tight(Size::new(PAGE, PAGE)).child(view))
}

fn mount(view: PageView) -> (LaidOut, Vsync) {
    mount_tree(|vsync| VsyncScope::new(vsync, view).boxed())
}

fn mount_tree(build: impl FnOnce(Vsync) -> BoxedView) -> (LaidOut, Vsync) {
    let vsync = Vsync::new();
    let tree = build(vsync.clone());
    (
        lay_out_animated(tree, tight(PAGE, PAGE), vsync.clone()),
        vsync,
    )
}

fn settle(laid: &mut LaidOut) {
    for _ in 0..120 {
        laid.pump_for(Duration::from_millis(16));
    }
}

fn at(x: f64, y: f64) -> Offset<f64> {
    Offset::new(x, y)
}

fn point(at: Offset<f64>) -> LogicalPoint {
    LogicalPoint::new(at.dx, at.dy)
}

/// The points of a drag from `from` to `to`, in ten steps.
fn drag_points(from: Offset<f64>, to: Offset<f64>) -> Vec<Offset<f64>> {
    (0..=10)
        .map(|step| {
            let t = f64::from(step) / 10.0;
            at(
                from.dx + (to.dx - from.dx) * t,
                from.dy + (to.dy - from.dy) * t,
            )
        })
        .collect()
}

/// A drag from `from` to `to` that comes to rest before it lifts.
fn slow_drag(device: PointerDevice, from: Offset<f64>, to: Offset<f64>) -> ActionSequence {
    let points = drag_points(from, to);
    let mut pointer = Pointer::new(device, point(points[0])).down();
    for next in &points[1..] {
        pointer = pointer.move_to(point(*next), Duration::from_millis(16));
    }
    Gesture::new()
        .pointer(pointer.hold(Duration::from_millis(300)).up())
        .build()
}

struct Keys(std::rc::Rc<flui_interaction::focus::FocusManager>);

impl Keys {
    fn press(&self, code: Code, key: NamedKey) -> bool {
        self.press_key(code, Key::Named(key), Modifiers::NONE)
    }

    fn press_key(&self, code: Code, key: Key, modifiers: Modifiers) -> bool {
        let down = flui_interaction::testing::input::KeyEventBuilder::new(code)
            .state(KeyState::Down(KeyPress::First))
            .key(key.clone())
            .modifiers(modifiers)
            .build();
        let handled = self.0.dispatch_key_event(&down).is_handled();
        let up = flui_interaction::testing::input::KeyEventBuilder::new(code)
            .state(KeyState::Up)
            .key(key)
            .build();
        let _ = self.0.dispatch_key_event(&up);
        handled
    }
}

fn near(pixels: f64, target: f64) -> bool {
    (pixels - target).abs() < 1.0
}

/// Where a drag of `device` along `from` to `to` leaves a three-page pager.
fn rests(device: PointerDevice, from: f64, to: f64) -> f64 {
    let controller = PageController::new();
    let mut t = show(PageView::new(pager_alternatives(), pages(3)).controller(controller.clone()));
    t.perform(&slow_drag(device, at(from, 150.0), at(to, 150.0)));
    t.settle();
    let pixels = controller.position().extents_snapshot().pixels;
    t.finish();
    pixels
}

/// Red-check: the page snap rounding down on release leaves the long drag on page 0.
/// ```diff
/// src/scroll/nested/snap.rs
/// -            nearest
/// -        };
/// +            page.floor()
/// +        };
/// ```
#[test]
fn a_release_settles_on_a_page() {
    for device in [PointerDevice::Touch, PointerDevice::Pen] {
        let short = rests(device, 250.0, 150.0);
        assert!(
            near(short, 0.0),
            "{device:?}: a short drag returns, at {short}"
        );
        let long = rests(device, 280.0, 80.0);
        assert!(
            near(long, PAGE),
            "{device:?}: past half a page, the next one, at {long}"
        );
    }
}

/// The pager's drag is axial: a drag along its axis turns the page, one
/// across it never moves the pager, for either axis and device.
#[test]
fn a_drag_across_the_axis_does_not_turn_the_page() {
    let horizontal = (at(280.0, 150.0), at(80.0, 150.0));
    let vertical = (at(150.0, 280.0), at(150.0, 80.0));
    for device in [PointerDevice::Touch, PointerDevice::Pen] {
        for (axis, along, across) in [
            (Axis::Horizontal, horizontal, vertical),
            (Axis::Vertical, vertical, horizontal),
        ] {
            let drag = |(from, to): (Offset<f64>, Offset<f64>)| {
                let controller = PageController::new();
                let mut t = show(
                    PageView::new(pager_alternatives(), pages(3))
                        .controller(controller.clone())
                        .scroll_direction(axis),
                );
                let contact = HeldPointer::named("held-drag", device);
                let mut furthest = 0.0_f64;
                let points = drag_points(from, to);
                contact.press(&mut t, point(points[0]));
                for next in &points[1..] {
                    contact.move_to(&mut t, point(*next));
                    t.pump();
                    furthest = furthest.max(controller.position().extents_snapshot().pixels.abs());
                }
                t.pump_for(Duration::from_millis(300));
                contact.release(&mut t);
                t.settle();
                let page = controller.page();
                t.finish();
                (furthest, page)
            };
            let (_, page) = drag(along);
            assert_eq!(page, Some(1.0), "{device:?} {axis:?}: along the axis");
            let (furthest, page) = drag(across);
            assert_eq!(
                furthest, 0.0,
                "{device:?} {axis:?}: a drag across the axis never moves the pager"
            );
            assert_eq!(page, Some(0.0), "{device:?} {axis:?}: and turns no page");
        }
    }
}

/// A pager is a leaf of the nested scroll channel and its page snap settles
/// through it: a connection above it hears the drag's steps, the release,
/// then the settle onto the page as the same sequence's `SideEffect` steps,
/// and the end once the page is reached.
#[test]
fn a_page_view_settles_onto_its_page_through_the_channel() {
    use std::cell::Cell;
    use std::rc::Rc;

    use flui_widgets::{NestedScroll, ScrollCause, ScrollEndReason};

    use crate::nested_scroll::{Probe, Seen};

    for device in [PointerDevice::Touch, PointerDevice::Pen] {
        let controller = PageController::new();
        let probe = Probe::new();
        let connection = probe.connection();
        let pager = PageView::new(pager_alternatives(), pages(3)).controller(controller.clone());
        let mut t = show(NestedScroll::new(connection, pager));
        let released_at = Rc::new(Cell::new(f64::NAN));
        {
            let (released_at, controller) = (Rc::clone(&released_at), controller.clone());
            probe.set_observe(move |seen| {
                if matches!(seen, Seen::Released(_)) {
                    released_at.set(controller.position().extents_snapshot().pixels);
                }
            });
        }
        t.perform(&slow_drag(device, at(280.0, 150.0), at(80.0, 150.0)));
        t.settle();
        let landed = controller.position().extents_snapshot().pixels;
        assert!(
            near(landed, PAGE),
            "{device:?}: on the next page, at {landed}"
        );

        let started = probe.started();
        assert_eq!(
            started.len(),
            1,
            "{device:?}: one sequence: {:?}",
            probe.seen()
        );
        let sequence = started[0];
        assert_eq!(
            probe.ended(),
            vec![(sequence, ScrollEndReason::Released)],
            "{device:?}: it ends once, released"
        );
        let released = released_at.get();
        assert!(
            released > 0.0 && released < landed - 1.0,
            "{device:?}: the drag left the pager short of the page, at {released}"
        );
        let seen = probe.seen();
        let lift = seen
            .iter()
            .position(|seen| matches!(seen, Seen::Released(_)))
            .expect("the contact was released");
        let settle_steps: Vec<_> = seen[lift..]
            .iter()
            .filter_map(|seen| match seen {
                Seen::Pre(step) => Some(*step),
                _ => None,
            })
            .collect();
        assert!(
            !settle_steps.is_empty()
                && settle_steps
                    .iter()
                    .all(|step| step.sequence == sequence && step.cause == ScrollCause::SideEffect),
            "{device:?}: the snap settles in the release's sequence: {settle_steps:?}"
        );
        let settled: f64 = settle_steps.iter().map(|step| step.available.x).sum();
        assert!(
            (settled - (landed - released)).abs() < 0.5,
            "{device:?}: the settle's steps carry it from the release to the page: \
             {settled} of {}",
            landed - released
        );
        t.finish();
    }
}

#[test]
fn a_page_view_turns_pages_with_the_scroll_keys() {
    let controller = PageController::new();
    let (mut laid, _vsync) = mount(
        PageView::new(pager_alternatives(), pages(4))
            .controller(controller.clone())
            .autofocus(true),
    );
    laid.tick();
    let keys = Keys(laid.focus_manager());
    let pixels = || controller.position().extents_snapshot().pixels;

    for (code, key, expected) in [
        (Code::ArrowRight, NamedKey::ArrowRight, PAGE),
        (Code::PageDown, NamedKey::PageDown, 2.0 * PAGE),
        (Code::ArrowLeft, NamedKey::ArrowLeft, PAGE),
        (Code::PageUp, NamedKey::PageUp, 0.0),
        (Code::End, NamedKey::End, 3.0 * PAGE),
        (Code::Home, NamedKey::Home, 0.0),
    ] {
        assert!(keys.press(code, key), "{code:?} is handled");
        settle(&mut laid);
        assert_eq!(pixels(), expected, "{code:?}");
    }
    controller.jump_to_page(3).expect("no build runs");
    laid.tick();
    assert!(
        keys.press_key(Code::Space, Key::character(" "), Modifiers::SHIFT),
        "Shift+Space goes back a page"
    );
    settle(&mut laid);
    assert_eq!(pixels(), 2.0 * PAGE);

    // A key the pager cannot act on bubbles past it: the enclosing focus
    // traversal takes it to the pager's alternatives, and no page turns.
    let pager_focus = laid.focus_manager().primary_focus();
    controller.jump_to_page(0).expect("no build runs");
    laid.tick();
    keys.press(Code::ArrowLeft, NamedKey::ArrowLeft);
    settle(&mut laid);
    assert_eq!(pixels(), 0.0, "before the first page, left moves nothing");
    assert_ne!(
        laid.focus_manager().primary_focus().map(|node| node.id()),
        pager_focus.map(|node| node.id()),
        "and bubbles past the pager"
    );
}

#[test]
fn an_arrow_across_the_axis_is_not_a_page_key() {
    let controller = PageController::new();
    let mut t = show(
        PageView::new(pager_alternatives(), pages(3))
            .controller(controller.clone())
            .autofocus(true),
    );
    t.press_keys(&["ArrowDown"]);
    t.settle();
    assert_eq!(controller.page(), Some(0.0), "no page turns");
    t.finish();
}

/// Red-check: a Left key stepping back in a right-to-left pager.
/// ```diff
/// src/scroll/scrollable.rs
///      let page_reversed = axis == Axis::Vertical && reversed;
/// +    let reversed = page_reversed;
/// ```
#[test]
fn arrow_keys_follow_the_reading_direction_and_the_axis() {
    for (direction, forward) in [
        (TextDirection::Ltr, "ArrowRight"),
        (TextDirection::Rtl, "ArrowLeft"),
    ] {
        let controller = PageController::new();
        let mut t = show(Directionality::new(
            direction,
            PageView::new(pager_alternatives(), pages(3))
                .controller(controller.clone())
                .autofocus(true),
        ));
        t.press_keys(&[forward]);
        t.settle();
        assert_eq!(controller.page(), Some(1.0), "{direction:?}: forward");
        t.finish();
    }

    let controller = PageController::new();
    let mut t = show(
        PageView::new(pager_alternatives(), pages(3))
            .controller(controller.clone())
            .scroll_direction(Axis::Vertical)
            .autofocus(true),
    );
    t.press_keys(&["ArrowDown"]);
    t.settle();
    assert_eq!(controller.page(), Some(1.0), "a vertical pager: down");
    t.press_keys(&["PageDown"]);
    t.settle();
    assert_eq!(controller.page(), Some(2.0), "and PageDown");
    t.finish();
}

#[test]
fn allowed_devices_name_who_may_turn_the_page() {
    let drag_page = |view: PageView, device: PointerDevice| {
        let controller = PageController::new();
        let mut t = show(view.controller(controller.clone()));
        t.perform(&slow_drag(device, at(280.0, 150.0), at(80.0, 150.0)));
        t.settle();
        t.finish();
        controller.page()
    };
    let touch_only =
        || PageView::new(pager_alternatives(), pages(3)).allowed_devices(PointerKindSet::TOUCH);
    assert_eq!(drag_page(touch_only(), PointerDevice::Touch), Some(1.0));
    assert_eq!(
        drag_page(touch_only(), PointerDevice::Mouse),
        Some(0.0),
        "a mouse drag is refused"
    );
    assert_eq!(
        drag_page(
            PageView::new(pager_alternatives(), pages(3)),
            PointerDevice::Mouse
        ),
        Some(0.0),
        "the default leaves a mouse drag to selection"
    );
    assert_eq!(
        drag_page(
            PageView::new(pager_alternatives(), pages(3)).allowed_devices(PointerKindSet::all()),
            PointerDevice::Mouse
        ),
        Some(1.0),
        "a page view that names every device takes the mouse"
    );

    // A page view that names no devices asks the subtree's behavior.
    use std::rc::Rc;
    #[derive(Debug)]
    struct EveryDevice;
    impl flui_widgets::ScrollBehavior for EveryDevice {
        fn drag_devices(&self, _details: &flui_widgets::ScrollBehaviorDetails) -> PointerKindSet {
            PointerKindSet::all()
        }
    }
    let behavior: Rc<dyn flui_widgets::ScrollBehavior> = Rc::new(EveryDevice);
    let configured = |device: PointerDevice| {
        let controller = PageController::new();
        let view = PageView::new(pager_alternatives(), pages(3)).controller(controller.clone());
        let mut t = show(flui_widgets::ScrollConfiguration::new(
            Rc::clone(&behavior),
            view,
        ));
        t.perform(&slow_drag(device, at(280.0, 150.0), at(80.0, 150.0)));
        t.settle();
        t.finish();
        controller.page()
    };
    assert_eq!(configured(PointerDevice::Touch), Some(1.0));
    assert_eq!(
        configured(PointerDevice::Mouse),
        Some(1.0),
        "the behavior admits a mouse drag"
    );
}

#[test]
fn a_refused_device_does_not_stop_a_pager_in_motion() {
    let press = || {
        Gesture::new()
            .pointer(
                Pointer::mouse(LogicalPoint::new(150.0, 150.0))
                    .down()
                    .hold(Duration::from_millis(50))
                    .up(),
            )
            .build()
    };
    let rests_at = |view: PageView| {
        let controller = PageController::new();
        let mut t = show(view.controller(controller.clone()));
        controller
            .animate_to_page(
                1,
                Duration::from_millis(1000),
                SharedCurve::new(curves::LINEAR),
            )
            .expect("no build runs");
        t.pump_for(Duration::from_millis(1));
        t.pump_for(Duration::from_millis(100));
        t.perform(&press());
        t.settle();
        t.finish();
        controller.page()
    };
    assert_eq!(
        rests_at(
            PageView::new(pager_alternatives(), pages(3)).allowed_devices(PointerKindSet::all())
        ),
        Some(0.0),
        "a press on the moving pager holds it, and it settles back"
    );
    assert_eq!(
        rests_at(
            PageView::new(pager_alternatives(), pages(3)).allowed_devices(PointerKindSet::TOUCH)
        ),
        Some(1.0),
        "a mouse press the pager refuses leaves its motion alone"
    );
}

/// A share of the viewport that is not finite and positive is refused where
/// it is made, so no page view mounts with one; a valid share sets the page
/// length of both the controller and the page snap.
#[test]
fn a_viewport_fraction_that_is_not_finite_and_positive_is_refused() {
    for fraction in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN, 0.0, -0.5] {
        let refused = ViewportFraction::try_new(fraction).expect_err("refused");
        assert!(
            refused.fraction().is_nan() || refused.fraction() == fraction,
            "the error names {fraction}"
        );
    }

    let half = ViewportFraction::try_new(0.5).expect("a positive share");
    let controller = PageController::with_params(2, half);
    let mut t = show(PageView::new(pager_alternatives(), pages(6)).controller(controller.clone()));
    assert_eq!(controller.page(), Some(2.0));
    assert!(near(controller.position().extents_snapshot().pixels, PAGE));
    // About 120 px past page 2, after the touch slop: the nearest half-viewport
    // page is page 3 (450 px), while a snap of full-viewport pages would rest
    // on 300 px, which is page 2, the page the drag began on.
    t.perform(&slow_drag(
        PointerDevice::Touch,
        at(250.0, 150.0),
        at(110.0, 150.0),
    ));
    t.settle();
    assert_eq!(
        controller.page(),
        Some(3.0),
        "a release rests on the nearest half-viewport page"
    );
    t.finish();
}

#[test]
fn the_controller_jumps_and_animates_to_a_page() {
    let controller = PageController::new();
    let mut t = show(PageView::new(pager_alternatives(), pages(4)).controller(controller.clone()));
    assert_eq!(controller.page(), Some(0.0));

    controller.jump_to_page(2).expect("no build runs");
    assert_eq!(controller.page(), Some(2.0));

    controller
        .animate_to_page(
            1,
            Duration::from_millis(200),
            SharedCurve::new(curves::LINEAR),
        )
        .expect("no build runs");
    t.pump_for(Duration::from_millis(1));
    t.pump_for(Duration::from_millis(100));
    let midway = controller.page().expect("laid out");
    assert!(midway < 2.0 && midway > 1.0, "mid-flight at {midway}");
    t.settle();
    assert_eq!(controller.page(), Some(1.0));
    t.finish();
}

/// Each turn asked for during another goes on from the page that one goes to, and an animation to a
/// page is a turn like any.
#[test]
fn turns_in_a_row_each_turn_a_page() {
    let controller = PageController::new();
    let mut t = show(fractional_pager(5, true, &controller));
    let turn = Duration::from_millis(200);
    let curve = || SharedCurve::new(curves::LINEAR);
    controller.next_page(turn, curve()).expect("no build runs");
    controller.next_page(turn, curve()).expect("no build runs");
    t.pump_for(Duration::from_millis(1));
    t.pump_for(Duration::from_millis(50));
    let midway = controller.page().expect("laid out");
    assert!(
        midway > 0.0 && midway < 1.0,
        "premise: on the way at {midway}"
    );
    controller.next_page(turn, curve()).expect("no build runs");
    t.settle();
    assert_eq!(controller.page(), Some(3.0));

    controller
        .animate_to_page(1, turn, curve())
        .expect("no build runs");
    controller
        .previous_page(turn, curve())
        .expect("no build runs");
    t.settle();
    assert_eq!(controller.page(), Some(0.0));
    t.finish();
}

/// A pager of ten pages on its way from page 5 to page 6: by a drag let go when `dragged`, or else by a
/// turn.
fn between_pages(t: &mut Tester, controller: &PageController, dragged: bool) {
    let width = controller.position().viewport_dimension();
    if dragged {
        t.perform(&slow_drag(
            PointerDevice::Touch,
            at(0.9 * width, 150.0),
            at(0.2 * width, 150.0),
        ));
    } else {
        controller
            .next_page(TURN, SharedCurve::new(curves::LINEAR))
            .expect("no build runs");
    }
    t.pump_for(Duration::from_millis(1));
    t.pump_for(Duration::from_millis(60));
    let shown = controller.page().expect("laid out");
    assert!(
        shown > 5.0 && shown < 6.0,
        "premise: under way with dragged {dragged}: {shown}"
    );
}

const TURN: Duration = Duration::from_millis(400);

/// A window resized while a turn runs, or while a drag let go settles on a page, changes nothing of the
/// motion counted in pages: the pager shows at each frame the page it would show in a window left as it
/// was, and comes to rest on the page it was going to. The next turn goes on from there.
#[test]
fn a_pager_resized_between_pages_moves_on_to_the_page_it_was_going_to() {
    for dragged in [false, true] {
        let mut unchanged: Vec<f64> = Vec::new();
        for (times, turns) in [(1.0, 0), (2.0, 0), (0.5, 0), (2.0, 1), (0.5, 1)] {
            let controller = PageController::with_params(5, ViewportFraction::FULL);
            let mut t = Tester::mount(fractional_pager(10, true, &controller));
            between_pages(&mut t, &controller, dragged);
            let window = (times * controller.position().viewport_dimension()) as u32;
            t.resize(window, window, NonZeroU32::MIN);
            let case = format!("dragged {dragged}, {times} times as wide, {turns} more turns");
            if turns == 0 {
                let mut shown = Vec::new();
                for _ in 0..8 {
                    shown.push(controller.page().expect("laid out"));
                    t.pump_for(Duration::from_millis(16));
                }
                if times == 1.0 {
                    unchanged = shown;
                } else {
                    for (at, (page, as_it_was)) in shown.iter().zip(&unchanged).enumerate() {
                        assert!(
                            (page - as_it_was).abs() < 2e-3,
                            "{case}: page {page} at frame {at}, not {as_it_was}"
                        );
                    }
                }
            }
            for _ in 0..turns {
                controller
                    .next_page(TURN, SharedCurve::new(curves::LINEAR))
                    .expect("no build runs");
            }
            t.settle();
            assert_eq!(controller.page(), Some(6.0 + f64::from(turns)), "{case}");
            t.finish();
        }
    }
}

/// A pager squeezed to nothing between two pages, as in a panel that closes, is on the page it was going
/// to when it has room again, or on the page asked for meanwhile.
#[test]
fn a_pager_squeezed_to_nothing_between_pages_opens_on_a_page() {
    for dragged in [false, true] {
        for asked in [None, Some(2)] {
            let controller = PageController::with_params(5, ViewportFraction::FULL);
            let pager = |width: f64| {
                let pager =
                    SizedBox::new(width, PAGE).child(fractional_pager(10, true, &controller));
                Constrain::tight(Size::new(PAGE, PAGE)).child(Center::new().child(pager))
            };
            let mut t = Tester::mount(pager(PAGE));
            between_pages(&mut t, &controller, dragged);
            t.replace_root(pager(0.0));
            t.pump();
            if let Some(page) = asked {
                controller.jump_to_page(page).expect("no build runs");
            }
            t.pump_for(Duration::from_millis(100));
            t.replace_root(pager(PAGE));
            t.settle();
            let expected = asked.unwrap_or(6) as f64;
            assert_eq!(
                controller.page(),
                Some(expected),
                "dragged {dragged}, asked for {asked:?}"
            );
            t.finish();
        }
    }
}

/// A page asked for in the very frame that squeezes the pager to nothing, by a listener that hears of it
/// before the pager does, is the one it opens on.
#[test]
fn a_page_asked_for_as_a_pager_is_squeezed_to_nothing_is_the_one_it_opens_on() {
    let controller = PageController::with_params(5, ViewportFraction::FULL);
    let asked = Rc::new(Cell::new(false));
    let _listening = controller.position().listenable().listen(Rc::new({
        let (controller, asked) = (controller.clone(), Rc::clone(&asked));
        move || {
            if controller.position().cached_page().is_some() && !asked.replace(true) {
                controller.jump_to_page(2).expect("no build runs");
            }
        }
    }));
    let pager = |width: f64| {
        let pager = SizedBox::new(width, PAGE).child(fractional_pager(10, true, &controller));
        Constrain::tight(Size::new(PAGE, PAGE)).child(Center::new().child(pager))
    };
    let mut t = Tester::mount(pager(PAGE));
    between_pages(&mut t, &controller, false);
    t.replace_root(pager(0.0));
    t.pump();
    assert!(asked.get(), "premise: the squeeze is heard");
    t.replace_root(pager(PAGE));
    t.settle();
    assert_eq!(controller.page(), Some(2.0));
    t.finish();
}

/// Goes a fifth past the end and comes back, at rest at both ends.
#[derive(Debug, Clone, Copy, PartialEq)]
struct PastTheEnd;

impl Curve for PastTheEnd {
    fn transform(&self, t: f64) -> f64 {
        let smooth = |t: f64| t * t * (3.0 - 2.0 * t);
        if t < 0.6 {
            1.2 * smooth(t.max(0.0) / 0.6)
        } else {
            1.2 - 0.2 * smooth((t.min(1.0) - 0.6) / 0.4)
        }
    }
}

/// A turn on a curve that overshoots its page comes back to it also when the window is resized while it is
/// past the end of the pages, frame after frame: layout brings the pager to the end, and it waits there.
#[test]
fn a_turn_past_an_end_as_the_window_is_resized_comes_back_to_its_page() {
    let some = ViewportFraction::try_new(0.8).expect("a fraction");
    for (from, to, fraction) in [
        (1, 0, ViewportFraction::FULL),
        (3, 4, ViewportFraction::FULL),
        (1, 0, some),
        (3, 4, some),
    ] {
        let controller = PageController::with_params(from, fraction);
        let mut t = Tester::mount(fractional_pager(5, true, &controller));
        controller
            .animate_to_page(to, TURN, SharedCurve::new(PastTheEnd))
            .expect("no build runs");
        let position = controller.position();
        let is_past = || {
            position.pixels() < position.min_scroll_extent() - 1.0
                || position.pixels() > position.max_scroll_extent() + 1.0
        };
        for _ in 0..24 {
            if is_past() {
                break;
            }
            t.pump_for(Duration::from_millis(16));
        }
        assert!(is_past(), "premise: past the end on the way to {to}");
        for window in [1203, 1499, 304, 1301] {
            t.resize(window, window, NonZeroU32::MIN);
            assert!(!is_past(), "layout brings the pager to the end");
            t.pump_for(Duration::from_millis(16));
            assert!(!is_past(), "and it waits there for the turn to come back");
        }
        t.settle();
        assert_eq!(
            controller.page(),
            Some(to as f64),
            "from {from}, {fraction:?}"
        );
        t.finish();
    }
}

/// What an ancestor took of a turn is as much of a page in the window as it is after a resize: the pager
/// rests that much short of the page.
#[test]
fn a_turn_an_ancestor_took_of_is_as_far_short_of_its_page_after_a_resize() {
    use flui_widgets::NestedScroll;
    let controller = PageController::with_params(0, ViewportFraction::FULL);
    let ancestor = crate::nested_scroll::Probe::new();
    let left = Rc::new(Cell::new(0.0_f64));
    ancestor.set_pre({
        let left = Rc::clone(&left);
        move |step| {
            let taken = left.get().min(step.available.x.abs());
            left.set(left.get() - taken);
            Vec2::new(taken.copysign(step.available.x), 0.0)
        }
    });
    let mut t = Tester::mount(NestedScroll::new(
        ancestor.connection(),
        fractional_pager(5, true, &controller),
    ));
    let width = controller.position().viewport_dimension();
    left.set(0.1 * width);
    controller
        .animate_to_page(1, TURN, SharedCurve::new(curves::LINEAR))
        .expect("no build runs");
    t.pump_for(Duration::from_millis(1));
    t.pump_for(Duration::from_millis(100));
    assert_eq!(left.get(), 0.0, "premise: the ancestor took its part");
    let window = (0.5 * width) as u32;
    t.resize(window, window, NonZeroU32::MIN);
    t.settle();
    let page = controller.page().expect("laid out");
    assert!((page - 0.9).abs() < 1e-3, "rests at {page}");
    t.finish();
}

/// A second notch of the wheel goes on from where the first takes the pager, in the window as it is now.
#[test]
fn a_notch_of_the_wheel_after_a_resize_goes_on_from_where_the_last_one_goes() {
    let controller = PageController::with_params(5, ViewportFraction::FULL);
    let mut t = Tester::mount(fractional_pager(10, true, &controller));
    let width = controller.position().viewport_dimension();
    let notch = Gesture::new()
        .wheel(
            Wheel::at(LogicalPoint::new(50.0, 50.0))
                .notched()
                .scroll(100.0, 0.0),
        )
        .build();
    t.perform(&notch);
    t.pump_for(Duration::from_millis(16));
    let shown = controller.position().pixels();
    assert!(
        shown > 5.0 * width && shown < 5.0 * width + 100.0,
        "premise: under way at {shown}"
    );
    let window = (2.0 * width) as u32;
    t.resize(window, window, NonZeroU32::MIN);
    t.perform(&notch);
    t.settle();
    let expected = 2.0 * (5.0 * width + 100.0) + 100.0;
    assert_eq!(controller.position().pixels(), expected);
    t.finish();
}

/// A turn asked for by a listener that hears a turn being stopped goes on from the page showing, not from
/// the end of the turn that is no more.
#[test]
fn a_turn_asked_for_as_another_is_stopped_goes_on_from_the_page_showing() {
    let controller = PageController::with_params(5, ViewportFraction::FULL);
    let mut t = Tester::mount(fractional_pager(10, true, &controller));
    between_pages(&mut t, &controller, false);
    let shown = controller.page().expect("laid out");
    let asked = Rc::new(Cell::new(false));
    let position = controller.position();
    let _listening = position.add_activity_listener(Rc::new({
        let (controller, asked) = (controller.clone(), Rc::clone(&asked));
        move || {
            if !controller.position().is_scrolling() && !asked.replace(true) {
                controller
                    .next_page(TURN, SharedCurve::new(curves::LINEAR))
                    .expect("no build runs");
            }
        }
    }));
    controller.jump_to_page(1).expect("no build runs");
    assert!(asked.get(), "premise: the stop is heard");
    t.settle();
    assert_eq!(controller.page(), Some(shown.round() + 1.0), "from {shown}");
    t.finish();
}

#[test]
fn assistive_technology_reads_the_page_showing() {
    let controller = PageController::new();
    let mut t = show(PageView::new(pager_alternatives(), pages(3)).controller(controller.clone()));
    t.expect(&find::text("Page 1 of 3"), exists());

    controller.jump_to_page(2).expect("no build runs");
    t.pump();
    t.pump();
    t.expect(&find::text("Page 3 of 3"), exists());
    t.expect(&find::text("Page 1 of 3").all(), gone());
    t.finish();
}

#[test]
fn the_page_label_comes_from_the_widgets_localizations() {
    use flui_platform::Locale;
    use flui_widgets::{
        BoxedLocalizationsDelegate, BoxedWidgetsLocalizations, DefaultWidgetsLocalizations,
        Localizations, LocalizationsDelegate, WidgetsLocalizations,
    };

    #[derive(Debug)]
    struct German;
    impl WidgetsLocalizations for German {
        fn text_direction(&self) -> TextDirection {
            TextDirection::Ltr
        }
        fn reorder_item_to_start(&self) -> &'static str {
            DefaultWidgetsLocalizations.reorder_item_to_start()
        }
        fn reorder_item_to_end(&self) -> &'static str {
            DefaultWidgetsLocalizations.reorder_item_to_end()
        }
        fn reorder_item_up(&self) -> &'static str {
            DefaultWidgetsLocalizations.reorder_item_up()
        }
        fn reorder_item_down(&self) -> &'static str {
            DefaultWidgetsLocalizations.reorder_item_down()
        }
        fn reorder_item_left(&self) -> &'static str {
            DefaultWidgetsLocalizations.reorder_item_left()
        }
        fn reorder_item_right(&self) -> &'static str {
            DefaultWidgetsLocalizations.reorder_item_right()
        }
        fn copy_button_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.copy_button_label()
        }
        fn cut_button_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.cut_button_label()
        }
        fn paste_button_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.paste_button_label()
        }
        fn select_all_button_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.select_all_button_label()
        }
        fn add_to_dictionary_button_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.add_to_dictionary_button_label()
        }
        fn ignore_spelling_button_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.ignore_spelling_button_label()
        }
        fn look_up_button_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.look_up_button_label()
        }
        fn search_web_button_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.search_web_button_label()
        }
        fn share_button_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.share_button_label()
        }
        fn more_button_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.more_button_label()
        }
        fn back_button_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.back_button_label()
        }
        fn open_navigation_menu_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.open_navigation_menu_label()
        }
        fn delete_button_tooltip(&self) -> &'static str {
            DefaultWidgetsLocalizations.delete_button_tooltip()
        }
        fn radio_button_unselected_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.radio_button_unselected_label()
        }
        fn search_results_found(&self) -> &'static str {
            DefaultWidgetsLocalizations.search_results_found()
        }
        fn no_results_found(&self) -> &'static str {
            DefaultWidgetsLocalizations.no_results_found()
        }
        fn context_menu_button_label(&self, target: Option<&str>) -> String {
            DefaultWidgetsLocalizations.context_menu_button_label(target)
        }
        fn page_label(&self, page: usize, page_count: usize) -> String {
            format!("Seite {page} von {page_count}")
        }
        fn scroll_position_label(&self) -> &'static str {
            "Bildlaufposition"
        }
        fn autoplay_pause_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.autoplay_pause_label()
        }
        fn reorder_item_moved(&self, item: Option<&str>, position: usize, count: usize) -> String {
            DefaultWidgetsLocalizations.reorder_item_moved(item, position, count)
        }
        fn autoplay_resume_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.autoplay_resume_label()
        }
        fn minimize_window_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.minimize_window_label()
        }
        fn maximize_window_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.maximize_window_label()
        }
        fn restore_window_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.restore_window_label()
        }
        fn close_window_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.close_window_label()
        }
        fn modal_barrier_dismiss_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.modal_barrier_dismiss_label()
        }
        fn menu_dismiss_label(&self) -> &'static str {
            DefaultWidgetsLocalizations.menu_dismiss_label()
        }
        fn menu_title(&self, menu: flui_widgets::StandardMenu) -> &'static str {
            DefaultWidgetsLocalizations.menu_title(menu)
        }
        fn select_row_label(&self, row: usize) -> String {
            DefaultWidgetsLocalizations.select_row_label(row)
        }
    }
    #[derive(Debug)]
    struct GermanDelegate;
    impl LocalizationsDelegate for GermanDelegate {
        type Resources = BoxedWidgetsLocalizations;
        fn is_supported(&self, _locale: &Locale) -> bool {
            true
        }
        fn load(&self, _locale: &Locale) -> Self::Resources {
            BoxedWidgetsLocalizations::new(German)
        }
    }

    let mut t = show(Localizations::new(
        Locale::try_new("de", None::<&str>).expect("valid German locale"),
        vec![BoxedLocalizationsDelegate::new(GermanDelegate)],
        PageView::new(pager_alternatives(), pages(3)),
    ));
    t.expect(&find::text("Seite 1 von 3"), exists());
    t.expect(&find::text("Page 1 of 3").all(), gone());
    t.expect(&find::text("Bildlaufposition"), exists());
    t.expect(&find::text("Scroll position").all(), gone());
    t.finish();
}

/// The custom actions a page view's node offers, with the ids they are
/// published under.
fn offered_turns(laid: &LaidOut) -> Vec<(String, i32, flui_testing::a11y::NodeId)> {
    let tree = laid.a11y_tree().expect("published semantics");
    tree.nodes()
        .flat_map(|node| {
            let id = node.id();
            node.raw()
                .custom_actions()
                .iter()
                .map(|action| (action.description.clone(), action.id, id))
                .collect::<Vec<_>>()
        })
        .collect()
}

fn labels(offered: &[(String, i32, flui_testing::a11y::NodeId)]) -> Vec<&str> {
    offered.iter().map(|(label, ..)| label.as_str()).collect()
}

fn request_turn(
    laid: &LaidOut,
    (_, id, node): &(String, i32, flui_testing::a11y::NodeId),
) -> Result<flui_widgets::ActionOutcome, flui_testing::a11y::InvokeActionError> {
    laid.invoke_semantics_action(flui_testing::a11y::ActionRequest {
        action: flui_testing::a11y::Action::CustomAction,
        target_tree: flui_testing::a11y::TreeId::ROOT,
        target_node: *node,
        data: Some(flui_testing::a11y::ActionData::CustomAction(*id)),
    })
}

#[test]
fn assistive_technology_is_offered_only_the_turns_the_page_can_make() {
    let controller = PageController::new();
    let (mut laid, _vsync) =
        mount(PageView::new(pager_alternatives(), pages(3)).controller(controller.clone()));
    laid.enable_semantics();
    laid.tick();
    assert_eq!(
        labels(&offered_turns(&laid)),
        ["Next page"],
        "the first page has nothing before it"
    );

    controller.jump_to_page(1).expect("no build runs");
    laid.tick();
    laid.tick();
    assert_eq!(
        labels(&offered_turns(&laid)),
        ["Previous page", "Next page"],
        "a middle page turns both ways"
    );

    controller.jump_to_page(2).expect("no build runs");
    laid.tick();
    laid.tick();
    assert_eq!(
        labels(&offered_turns(&laid)),
        ["Previous page"],
        "the last page has nothing after it"
    );
}

/// What is offered follows the page shown: a turn stopped before it moved leaves no trace of the page it went to.
#[test]
fn a_turn_stopped_before_it_moved_leaves_the_offer_as_it_was() {
    let controller = PageController::new();
    let (mut laid, _vsync) =
        mount(PageView::new(pager_alternatives(), pages(2)).controller(controller.clone()));
    laid.enable_semantics();
    laid.tick();
    controller
        .animate_to_page(
            1,
            Duration::from_millis(200),
            SharedCurve::new(curves::LINEAR),
        )
        .expect("no build runs");
    laid.tick();
    laid.tick();
    assert_eq!(controller.page(), Some(0.0), "premise: it has not moved");
    assert_eq!(labels(&offered_turns(&laid)), ["Next page"]);
    controller.jump_to_page(0).expect("no build runs");
    laid.tick();
    laid.tick();
    assert_eq!(labels(&offered_turns(&laid)), ["Next page"]);
}
#[test]
fn a_turn_withdrawn_from_the_offer_is_refused_to_an_agent_too() {
    let controller = PageController::with_params(1, ViewportFraction::FULL);
    let (mut laid, _vsync) =
        mount(PageView::new(pager_alternatives(), pages(3)).controller(controller.clone()));
    laid.enable_semantics();
    laid.tick();
    let offered = offered_turns(&laid);
    let next = offered
        .iter()
        .find(|(label, ..)| label == "Next page")
        .expect("a middle page offers the way on")
        .clone();

    // The page moves; the platform has not been told yet, so the request
    // still names an action it was shown. The gate refuses it at delivery.
    controller.jump_to_page(2).expect("no build runs");
    let _ = request_turn(&laid, &next);
    assert_eq!(
        controller.page(),
        Some(2.0),
        "a turn on from the last page does nothing"
    );

    // Once the offer is republished, the request names nothing at all.
    laid.tick();
    laid.tick();
    assert!(
        request_turn(&laid, &next).is_err(),
        "an agent's request for a withdrawn turn does not resolve"
    );
    assert_eq!(controller.page(), Some(2.0));
}

/// Pages labelled `Page 0` to `Page {count - 1}`, each a button over its whole
/// page that counts its presses into `presses`.
fn labelled_pages(
    count: usize,
    presses: &std::rc::Rc<std::cell::RefCell<Vec<usize>>>,
) -> Vec<BoxedView> {
    (0..count)
        .map(|index| {
            let presses = std::rc::Rc::clone(presses);
            flui_widgets::SizedBox::expand()
                .child(
                    flui_widgets::RawButton::new(
                        flui_widgets::SizedBox::expand().child(
                            flui_widgets::Center::new()
                                .child(flui_widgets::Text::new(format!("Page {index}"))),
                        ),
                    )
                    .on_pressed(move |_ctx| presses.borrow_mut().push(index)),
                )
                .into_view()
                .boxed()
        })
        .collect()
}

/// A pager of `count` labelled pages, each the fraction `controller` names of the window,
/// under `controller`, padded at its ends or not.
fn fractional_pager(count: usize, pad_ends: bool, controller: &PageController) -> PageView {
    PageView::new(
        pager_alternatives(),
        labelled_pages(
            count,
            &std::rc::Rc::<std::cell::RefCell<Vec<usize>>>::default(),
        ),
    )
    .controller(controller.clone())
    .pad_ends(pad_ends)
}

/// Where page `index`'s label is centred along the horizontal axis.
fn page_centre(t: &mut Tester, index: usize) -> f64 {
    let rect = t.rect(&find::text(format!("Page {index}")));
    rect.x + rect.width / 2.0
}

/// Pages half as wide as the window rest centred at either end, padded by a
/// quarter of the window: the first page at the start, the last once the
/// pager has turned to it, and the last page sits at the end of the scroll
/// range.
#[test]
fn a_padded_page_view_centres_its_first_and_last_page() {
    let half = ViewportFraction::try_new(0.5).expect("a positive share");
    let controller = PageController::with_params(0, half);
    let mut t = show(fractional_pager(3, true, &controller));
    assert_eq!(page_centre(&mut t, 0), PAGE / 2.0, "the first page");
    assert_eq!(controller.page(), Some(0.0));

    controller.jump_to_page(2).expect("no build runs");
    t.pump();
    let extents = controller.position().extents_snapshot();
    assert_eq!(extents.max_scroll_extent, 2.0 * PAGE / 2.0, "two pages on");
    assert_eq!(extents.pixels, extents.max_scroll_extent);
    assert_eq!(page_centre(&mut t, 2), PAGE / 2.0, "the last page");
    assert_eq!(controller.page(), Some(2.0));
    t.finish();
}

/// Without the padding a pager adds no space of its own: its first page
/// starts at the leading edge, its scroll range ends where its last page meets
/// the trailing edge (Flutter #48252), and pages as long as the window or
/// longer are not padded either way.
#[test]
fn an_unpadded_page_view_leaves_no_blank_space() {
    let half = ViewportFraction::try_new(0.5).expect("a positive share");
    let controller = PageController::with_params(0, half);
    let mut t = show(fractional_pager(3, false, &controller));
    assert_eq!(
        page_centre(&mut t, 0),
        PAGE / 4.0,
        "the first page at the edge"
    );
    controller.jump_to_page(2).expect("no build runs");
    t.pump();
    let extents = controller.position().extents_snapshot();
    assert_eq!(
        extents.max_scroll_extent,
        3.0 * PAGE / 2.0 - PAGE,
        "the pages and nothing else"
    );
    assert_eq!(
        page_centre(&mut t, 2),
        3.0 * PAGE / 4.0,
        "the last page at the edge"
    );
    {
        let mut frame = t.frame();
        assert!(
            frame
                .render_all::<flui_objects::RenderSliverFractionalPadding>()
                .is_empty(),
            "nothing pads the pages"
        );
    }
    t.finish();

    // Pages as long as the window, or longer, with the padding asked for.
    for fraction in [1.0, 1.5] {
        let share = ViewportFraction::try_new(fraction).expect("a positive share");
        let controller = PageController::with_params(0, share);
        let mut t = show(fractional_pager(3, true, &controller));
        {
            let mut frame = t.frame();
            assert!(
                frame
                    .render_all::<flui_objects::RenderSliverFractionalPadding>()
                    .is_empty(),
                "pages of {fraction} of the window are not padded"
            );
        }
        controller.jump_to_page(2).expect("no build runs");
        t.pump();
        assert_eq!(
            controller.position().extents_snapshot().max_scroll_extent,
            3.0 * fraction * PAGE - PAGE,
            "{fraction}: the pages and nothing else"
        );
        t.finish();
    }
}

/// Unpadded pages of 0.6 of the window end their scroll range at 2.33 pages,
/// short of the last page's offset (Flutter #115755): a jump to the last page
/// stops at the end of the range, which is the last page and the page change
/// reported, and a release at rest there stays; a turn back leaves it, and a
/// turn on returns to it. A turn back from the first page stays there. Where
/// pages share the end's offset a turn back skips them. Pages that fit the
/// window, or overflow it by less than half a logical pixel, have no end.
#[test]
fn an_unpadded_page_view_reaches_its_last_page() {
    let fraction = ViewportFraction::try_new(0.6).expect("a positive share");
    let controller = PageController::with_params(0, fraction);
    let reported = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let pager = {
        let reported = std::rc::Rc::clone(&reported);
        fractional_pager(4, false, &controller)
            .on_page_changed(move |_ctx, page| reported.borrow_mut().push(page))
    };
    let mut t = show(pager);
    let curve = SharedCurve::new(curves::LINEAR);
    controller
        .previous_page(Duration::from_millis(100), curve.clone())
        .expect("no build runs");
    t.settle();
    assert_eq!(
        controller.page(),
        Some(0.0),
        "a turn back from the first page stays there"
    );

    controller.jump_to_page(3).expect("no build runs");
    t.pump();
    assert_eq!(
        reported.borrow().last(),
        Some(&3),
        "the page change reported is to the last page"
    );
    let extents = controller.position().extents_snapshot();
    assert!(
        (extents.max_scroll_extent - (4.0 * 0.6 * PAGE - PAGE)).abs() < 1e-9,
        "premise: the range ends short of the last page's offset"
    );
    assert_eq!(
        extents.pixels, extents.max_scroll_extent,
        "clamped to the range"
    );
    assert_eq!(
        controller.page(),
        Some(3.0),
        "the end of the range is the last page"
    );

    // A drag toward the end that comes to rest before it lifts leaves the
    // pager at the end: the release does not round it down to page 2.
    t.perform(&slow_drag(
        PointerDevice::Touch,
        at(250.0, 150.0),
        at(150.0, 150.0),
    ));
    t.settle();
    assert_eq!(
        controller.position().extents_snapshot().pixels,
        extents.max_scroll_extent,
        "a release at rest at the end stays there"
    );
    assert_eq!(controller.page(), Some(3.0), "on the last page");
    assert_eq!(reported.borrow().last(), Some(&3), "and no page change");

    controller
        .previous_page(Duration::from_millis(100), curve.clone())
        .expect("no build runs");
    t.settle();
    assert_eq!(
        controller.page().map(f64::round),
        Some(2.0),
        "a turn back leaves it"
    );

    controller
        .next_page(Duration::from_millis(100), curve)
        .expect("no build runs");
    t.settle();
    assert_eq!(controller.page(), Some(3.0), "a turn on reaches it again");
    t.finish();

    // Pages of half the window end the range at page 2's own offset, which
    // page 2 then shares with the last page: a turn back from the end skips
    // it, so the pager moves.
    let half = ViewportFraction::try_new(0.5).expect("a positive share");
    let controller = PageController::with_params(0, half);
    let mut t = show(fractional_pager(4, false, &controller));
    controller.jump_to_page(3).expect("no build runs");
    t.pump();
    assert_eq!(controller.page(), Some(3.0), "the end is the last page");
    controller
        .previous_page(Duration::from_millis(100), SharedCurve::new(curves::LINEAR))
        .expect("no build runs");
    t.settle();
    assert_eq!(
        controller.page(),
        Some(1.0),
        "a turn back from the end moves the pager"
    );
    t.finish();

    // Pages that fit the window have no end, and neither do pages that
    // overflow it by less than half a logical pixel: the first page is current.
    // Each row's range: zero, or above zero and within the half-pixel slop.
    for (fraction, case, has_range) in [
        (0.3, "no range", false),
        (0.3334, "a range inside half a logical pixel", true),
    ] {
        let share = ViewportFraction::try_new(fraction).expect("a positive share");
        let controller = PageController::with_params(0, share);
        let t = show(fractional_pager(3, false, &controller));
        let range = controller.position().extents_snapshot().max_scroll_extent;
        assert!(
            range < 0.5 && (range > 0.0) == has_range,
            "premise of {case}: a range of {range}"
        );
        assert_eq!(controller.page().map(f64::round), Some(0.0), "{case}");
        t.finish();
    }
}

/// A page that overlaps the window's edge is hit where it is painted: the
/// sliver of the next page showing past a centred page takes a tap there, and
/// so does the sliver of the previous one once the pager has turned (Flutter
/// PR #34608).
#[test]
fn a_page_overlapping_the_viewport_edge_is_hit_where_it_is_painted() {
    let fraction = ViewportFraction::try_new(0.8).expect("a positive share");
    let controller = PageController::with_params(0, fraction);
    let presses = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let pager = PageView::new(pager_alternatives(), labelled_pages(3, &presses))
        .controller(controller.clone());
    let mut t = show(pager);
    let tap = |t: &mut Tester, x: f64| {
        let contact = HeldPointer::named("tap", PointerDevice::Touch);
        contact.press(t, point(at(x, PAGE / 2.0)));
        contact.release(t);
        t.pump();
    };
    // Page 0 spans 30..270; page 1 shows from 270.
    tap(&mut t, 285.0);
    tap(&mut t, 255.0);
    assert_eq!(*presses.borrow(), [1, 0], "at page 0");

    controller.jump_to_page(1).expect("no build runs");
    t.pump();
    presses.borrow_mut().clear();
    // Page 1 spans 30..270; page 0 shows up to 30, page 2 from 270.
    tap(&mut t, 15.0);
    tap(&mut t, 45.0);
    tap(&mut t, 285.0);
    assert_eq!(*presses.borrow(), [0, 1, 2], "at page 1");
    t.finish();
}

/// A page controller reads the last-page rule from the pager attached to it
/// alone: handed from pager A of five unpadded pages to pager B of four, it
/// reports B's last page at the end of B's range, and handed on to a plain
/// scroll view of the same extent, the scroll offset in pages.
#[test]
fn a_page_controller_forgets_the_page_count_of_a_pager_it_left() {
    use flui_widgets::{CustomScrollView, ScrollView, SizedBox, SliverToBoxAdapter};

    let fraction = ViewportFraction::try_new(0.6).expect("a positive share");
    let controller = PageController::with_params(0, fraction);
    let mut t = show(fractional_pager(5, false, &controller));
    controller.jump_to_page(4).expect("no build runs");
    t.pump();
    assert_eq!(controller.page(), Some(4.0), "premise: pager A's last page");

    // Pager B, a new state in another place, takes the controller over.
    t.replace_root(
        Constrain::tight(Size::new(PAGE, PAGE))
            .child(SizedBox::new(PAGE, PAGE).child(fractional_pager(4, false, &controller))),
    );
    controller.jump_to_page(3).expect("no build runs");
    t.pump();
    assert_eq!(controller.page(), Some(3.0), "pager B's last page");

    let content = 4.0 * 0.6 * PAGE;
    t.replace_root(
        Constrain::tight(Size::new(PAGE, PAGE)).child(
            CustomScrollView::new((SliverToBoxAdapter::new().child(SizedBox::new(content, PAGE)),))
                .scroll_direction(Axis::Horizontal)
                .controller(controller.scroll_controller()),
        ),
    );
    let end = content - PAGE;
    controller
        .scroll_controller()
        .jump_to(end)
        .expect("not during a build");
    t.pump();
    let extents = controller.position().extents_snapshot();
    assert_eq!(
        (extents.max_scroll_extent, extents.pixels),
        (end, end),
        "premise: the scroll view rests at the end of the same range"
    );
    let page = controller.page().expect("laid out");
    assert!(
        (page - end / (0.6 * PAGE)).abs() < 1e-9,
        "the offset in pages, with no pager attached: {page}"
    );
    t.finish();
}

/// Two places for one controller's pager: five pages in a slot three boxes
/// deep until the "Move" button is pressed, then four pages in a shallow slot
/// above it.
#[derive(Clone, flui_view::StatefulView)]
struct MovingPager {
    controller: PageController,
}

struct MovingPagerState {
    moved: flui_view::Signal<bool>,
}

impl flui_view::StatefulView for MovingPager {
    type State = MovingPagerState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        MovingPagerState {
            moved: ctx.signal(false),
        }
    }
}

impl ViewState<MovingPager> for MovingPagerState {
    fn build(&self, view: &MovingPager, ctx: &dyn BuildContext) -> impl IntoView {
        use flui_widgets::{Column, RawButton, SizedBox, Text};

        let moved = self.moved;
        let slot = |pages: Option<usize>, depth: usize| -> BoxedView {
            let mut slot = match pages {
                Some(count) => SizedBox::new(PAGE, PAGE)
                    .child(fractional_pager(count, false, &view.controller))
                    .boxed(),
                None => SizedBox::new(PAGE, PAGE).boxed(),
            };
            for _ in 0..depth {
                slot = SizedBox::new(PAGE, PAGE).child(slot).boxed();
            }
            slot
        };
        let (shallow, deep) = if moved.get(ctx) {
            (Some(4), None)
        } else {
            (None, Some(5))
        };
        Column::new(vec![
            RawButton::new(Text::new("Move"))
                .on_pressed(move |ctx| moved.update(ctx, |moved| *moved = true))
                .boxed(),
            slot(shallow, 0),
            slot(deep, 3),
        ])
    }
}

/// A pager that takes a controller over in the frame its previous pager
/// leaves keeps its own page count when it attaches first. A build pass runs
/// shallow elements before deep ones, so pager B, mounted in a shallow slot,
/// attaches before pager A, three boxes deeper, is unmounted; A's detachment
/// then finds B's count in the controller and leaves it there.
#[test]
fn a_page_controller_keeps_the_page_count_of_a_pager_that_takes_it_over() {
    let fraction = ViewportFraction::try_new(0.6).expect("a positive share");
    let controller = PageController::with_params(0, fraction);
    let mut t = Tester::mount(
        Constrain::tight(Size::new(PAGE, 3.0 * PAGE)).child(MovingPager {
            controller: controller.clone(),
        }),
    );
    controller.jump_to_page(4).expect("no build runs");
    t.pump();
    assert_eq!(controller.page(), Some(4.0), "premise: pager A's last page");

    t.tap(&find::button("Move"));
    controller.jump_to_page(3).expect("no build runs");
    t.pump();
    assert_eq!(
        controller.page(),
        Some(3.0),
        "pager B's last page, after pager A was unmounted"
    );
    t.finish();
}

/// One pager of five unpadded pages, driven by `first` until the "Swap"
/// button is pressed and by `second` after, rebuilt in place.
#[derive(Clone, flui_view::StatefulView)]
struct SwappingPager {
    first: PageController,
    second: PageController,
}

struct SwappingPagerState {
    swapped: flui_view::Signal<bool>,
}

impl flui_view::StatefulView for SwappingPager {
    type State = SwappingPagerState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        SwappingPagerState {
            swapped: ctx.signal(false),
        }
    }
}

impl ViewState<SwappingPager> for SwappingPagerState {
    fn build(&self, view: &SwappingPager, ctx: &dyn BuildContext) -> impl IntoView {
        use flui_widgets::{Column, RawButton, SizedBox, Text};

        let swapped = self.swapped;
        let controller = if swapped.get(ctx) {
            &view.second
        } else {
            &view.first
        };
        Column::new(vec![
            RawButton::new(Text::new("Swap"))
                .on_pressed(move |ctx| swapped.update(ctx, |swapped| *swapped = true))
                .boxed(),
            SizedBox::new(PAGE, PAGE)
                .child(fractional_pager(5, false, controller))
                .boxed(),
        ])
    }
}

/// A mounted pager handed another controller lends its page count to the new
/// one and takes it back from the old: the new controller reports the last
/// page at the end of the range, and the old one, attached to no pager, the
/// scroll offset in pages.
#[test]
fn a_page_view_given_another_controller_lends_it_its_page_count() {
    let fraction = ViewportFraction::try_new(0.6).expect("a positive share");
    let first = PageController::with_params(0, fraction);
    let second = PageController::with_params(0, fraction);
    let mut t = Tester::mount(
        Constrain::tight(Size::new(PAGE, 2.0 * PAGE)).child(SwappingPager {
            first: first.clone(),
            second: second.clone(),
        }),
    );
    first.jump_to_page(4).expect("no build runs");
    t.pump();
    assert_eq!(
        first.page(),
        Some(4.0),
        "premise: the first controller's last page"
    );

    t.tap(&find::button("Swap"));
    second.jump_to_page(4).expect("no build runs");
    t.pump();
    let end = 5.0 * 0.6 * PAGE - PAGE;
    assert_eq!(
        second.position().extents_snapshot().pixels,
        end,
        "premise: the second controller rests at the end of the range"
    );
    assert_eq!(
        second.page(),
        Some(4.0),
        "the second controller's last page"
    );
    let first_page = first.page().expect("laid out");
    assert!(
        (first_page - end / (0.6 * PAGE)).abs() < 1e-9,
        "the first controller, attached to no pager: {first_page}"
    );
    t.finish();
}

/// What changes above a pager while a press holds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Above {
    /// Nothing.
    Same,
    /// The gesture settings: the pager's dependencies change, its arena stays.
    Settings,
    /// The enclosing pan claim: the pager gets another arena handle.
    Arena,
}

/// A pager under gesture settings and a pan claim that differ once `above` says so.
#[derive(Clone, flui_view::StatefulView)]
struct Reconfigured {
    controller: PageController,
    above: Rc<Cell<Above>>,
    rebuild: Rc<RefCell<Option<RebuildHandle>>>,
}

struct ReconfiguredState;

impl StatefulView for Reconfigured {
    type State = ReconfiguredState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        self.rebuild.replace(Some(ctx.rebuild_handle()));
        ReconfiguredState
    }
}

impl ViewState<Reconfigured> for ReconfiguredState {
    fn build(&self, view: &Reconfigured, _ctx: &dyn BuildContext) -> impl IntoView {
        let slop = match view.above.get() {
            Above::Settings => 30.0,
            _ => 18.0,
        };
        let claim = match view.above.get() {
            Above::Arena => PanClaim::PanX,
            _ => PanClaim::Auto,
        };
        SettingsScope::new(
            GestureSettings::default()
                .try_with_touch_slop(slop)
                .expect("a finite slop"),
            PanClaimRegion::new(
                claim,
                PageView::new(pager_alternatives(), pages(3))
                    .allowed_devices(PointerKindSet::all())
                    .controller(view.controller.clone()),
            ),
        )
    }
}

/// A press that stopped a moving pager settles it on a page once it ends, whatever changed above
/// the pager while the press was down.
///
/// Red-check: build the hold anew on every dependency change; after `Above::Settings` the press no
/// longer holds the pager.
/// ```diff
/// src/scroll/scrollable.rs
/// -            && current.admits_like(&arena)
/// +            && current.admits_like(&arena)
/// +            && false
/// ```
#[test]
fn a_held_pager_settles_whatever_changes_above_it() {
    for above in [Above::Same, Above::Settings, Above::Arena] {
        let view = Reconfigured {
            controller: PageController::new(),
            above: Rc::new(Cell::new(Above::Same)),
            rebuild: Rc::default(),
        };
        let mut t = show(view.clone());
        view.controller
            .animate_to_page(
                1,
                Duration::from_millis(1000),
                SharedCurve::new(curves::LINEAR),
            )
            .expect("no build runs");
        t.pump_for(Duration::from_millis(1));
        t.pump_for(Duration::from_millis(100));
        let mouse = HeldPointer::mouse();
        mouse.press(&mut t, LogicalPoint::new(150.0, 150.0));
        t.pump_for(Duration::from_millis(50));
        let held = view.controller.page().expect("laid out");
        assert!(held > 0.0 && held < 1.0, "premise: held at {held}");

        view.above.set(above);
        view.rebuild
            .borrow()
            .as_ref()
            .expect("mounted")
            .schedule(RebuildReason::StateChange);
        t.pump_for(Duration::from_millis(16));
        if above == Above::Arena {
            t.settle();
            let page = view.controller.page();
            assert_eq!(page, Some(0.0), "the replaced hold let it go");
        } else {
            // Past the start of the motion a cancelled hold would begin.
            t.pump_for(Duration::from_millis(200));
            let page = view.controller.page();
            assert_eq!(page, Some(held), "{above:?}: the press still holds it");
        }

        mouse.release(&mut t);
        t.settle();
        t.finish();
        assert_eq!(view.controller.page(), Some(0.0), "{above:?}");
    }
}
