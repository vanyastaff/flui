//! A snap policy that counts in targets (`SnapPolicy::step`, `SnapPolicy::travel`, ADR-0544 §4):
//! one notch, one arrow and one assistive step are one target, a stream of pixels settles on one
//! once it falls quiet, and a fling coasts to its target.
//!
//! The tests that turn a wheel by detents or parts of one keep the widget harness: the tester's
//! wheel scrolls in pixels or lines (the `lay_out` entry of `docs/gaps.md`).

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::time::Duration;

use flui_animation::{SharedCurve, Vsync, curves};
use flui_foundation::geometry::{Axis, Point, Vec2};
use flui_interaction::pointer::HitTestBehavior;
use flui_platform::EventTime;
use flui_platform::input::keyboard::Modifiers;
use flui_platform::input::pointer::{
    PointerEvent, PointerId, PointerKind, PointerPosition, PointerSource, ScrollDelta, ScrollEvent,
    ScrollPrecision, ScrollUnit,
};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::{ActionSequence, ScrollPhase};
use flui_semantics::ActionOutcome;
use flui_testing::a11y::{Action, ActionData, ActionRequest, ScrollUnit as A11yUnit, TreeId};
use flui_testing::scenario::gesture::{Gesture, Keys, Wheel, tap_at};
use flui_testing::scenario::{FRAME, HeldPointer, Tester};
use flui_view::ViewExt;
use flui_view::environment::VsyncScope;
use flui_widgets::{
    Column, Focus, GestureDetector, NestedScroll, NestedScrollConnection, OverscrollBehavior,
    PageSnap, ScrollController, ScrollMetrics, ScrollStep, ScrollView, SharedSnapPolicy,
    SingleChildScrollView, SizedBox, SnapPolicy, SnapTravel, ViewportFraction,
};

use crate::common::LaidOut;
use crate::nested_scroll::{framed, mounted, show};

/// The length of the viewport along the scroll axis.
const VIEW: f64 = 300.0;
/// How many items the content has.
const ITEMS: u32 = 100;
/// The friction of a fling: the share of its speed left after a second.
const DRAG: f64 = 0.135;
/// How long a stream of pixels is quiet before it settles.
const QUIET: Duration = Duration::from_millis(150);
/// Long enough for some frames, and short of [`QUIET`].
const SHORT_OF_QUIET: Duration = Duration::from_millis(115);

/// Rests on whole items, as a list wheel does.
#[derive(Debug)]
struct Items {
    extent: f64,
    travel: SnapTravel,
}

impl Items {
    fn of(extent: f64) -> SharedSnapPolicy {
        Rc::new(Self {
            extent,
            travel: SnapTravel::Coast,
        })
    }

    fn nearest(&self, metrics: &ScrollMetrics, offset: f64) -> f64 {
        ((offset / self.extent).round() * self.extent)
            .clamp(metrics.min_scroll_extent, metrics.max_scroll_extent)
    }
}

impl SnapPolicy for Items {
    fn target(&self, metrics: &ScrollMetrics, velocity: f64) -> f64 {
        self.nearest(metrics, metrics.pixels - velocity / DRAG.ln())
    }

    fn step(&self, metrics: &ScrollMetrics, from: f64, steps: i32) -> Option<f64> {
        let item = (from / self.extent).round() + f64::from(steps);
        Some(self.nearest(metrics, item * self.extent))
    }

    fn travel(&self, _metrics: &ScrollMetrics, _velocity: f64, _target: f64) -> SnapTravel {
        self.travel
    }
}

/// A view of `VIEW` over [`ITEMS`] items of `extent`, whose last item can stand at its start.
fn items(controller: &ScrollController, extent: f64) -> SingleChildScrollView {
    view(controller, extent, Items::of(extent))
}

fn view(
    controller: &ScrollController,
    extent: f64,
    policy: SharedSnapPolicy,
) -> SingleChildScrollView {
    SingleChildScrollView::new()
        .controller(controller.clone())
        .snap_policy(policy)
        .child(
            Focus::new(SizedBox::new(VIEW, extent * f64::from(ITEMS - 1) + VIEW)).autofocus(true),
        )
}

fn pt(x: f64, y: f64) -> LogicalPoint {
    LogicalPoint::new(x, y)
}

fn wheel() -> Wheel {
    Wheel::at(pt(150.0, 100.0))
}

/// One notch of a mouse wheel, `pixels` long with the host's acceleration.
fn notch(pixels: f64) -> ActionSequence {
    Gesture::new()
        .wheel(wheel().notched().scroll(0.0, pixels))
        .build()
}

/// One packet of a stream without phases.
fn stream(pixels: f64) -> ActionSequence {
    Gesture::new().wheel(wheel().scroll(0.0, pixels)).build()
}

fn arrow(key: &str) -> ActionSequence {
    Gesture::new().keys(Keys::new().down(key).up(key)).build()
}

/// A notch and a key that come before the next frame, in this order.
fn notch_and_arrow(pixels: f64, key: &str) -> ActionSequence {
    Gesture::new()
        .wheel(wheel().notched().scroll(0.0, pixels))
        .keys(Keys::new().down(key).up(key))
        .build()
}

/// A packet of `(x, y)` in `unit`, on the widget harness.
fn packet(
    laid: &LaidOut,
    unit: ScrollUnit,
    precision: ScrollPrecision,
    (x, y): (f64, f64),
    modifiers: Modifiers,
) {
    laid.dispatch_pointer_event(&PointerEvent::Scroll(
        ScrollEvent::new(
            PointerSource::new(
                PointerId::try_from(1_u64).expect("a pointer id"),
                PointerKind::Mouse,
            ),
            EventTime::from_nanos(1),
            PointerPosition::try_new(Point::new(150.0, 100.0)).expect("a finite place"),
            ScrollDelta::try_new(unit, x, y).expect("a finite distance"),
        )
        .with_precision(precision)
        .with_modifiers(modifiers),
    ));
}

/// A turn of `detents` of a wheel that counts them.
fn turn(laid: &LaidOut, detents: f64) {
    packet(
        laid,
        ScrollUnit::Detents,
        ScrollPrecision::Precise,
        (0.0, detents),
        Modifiers::NONE,
    );
}

fn laid(view: SingleChildScrollView) -> LaidOut {
    let vsync = Vsync::new();
    let mut laid = mounted(VsyncScope::new(vsync.clone(), view).boxed(), vsync);
    laid.enable_semantics();
    laid.pump();
    laid
}

fn run(laid: &mut LaidOut, span: Duration) {
    let mut left = span;
    while left > Duration::ZERO {
        let frame = left.min(FRAME);
        laid.pump_for(frame);
        left -= frame;
    }
}

/// A finger's stroke up the view that lifts at `speed`, and what the lift left the content at.
fn fling(t: &mut Tester, speed: f64) {
    let step = speed * FRAME.as_secs_f64();
    let finger = HeldPointer::touch();
    finger.press(t, pt(150.0, 290.0));
    let points: Vec<_> = (1..=5)
        .map(|frame| pt(150.0, 290.0 - step * f64::from(frame)))
        .collect();
    finger.flick(t, &points);
}

#[test]
fn one_notch_moves_one_item_and_two_quick_ones_two() {
    let scroll = ScrollController::new();
    let mut t = show(VIEW, VIEW, items(&scroll, 32.0));
    t.perform(&notch(100.0));
    t.pump_for(Duration::from_millis(150));
    assert_eq!(
        scroll.pixels(),
        32.0,
        "the distance of a notch is no matter"
    );
    t.perform(&notch(100.0));
    t.pump_for(Duration::from_millis(50));
    let midway = scroll.pixels();
    assert!(midway > 32.0 && midway < 64.0, "it eases: {midway}");
    t.perform(&notch(400.0));
    t.pump_for(Duration::from_millis(150));
    assert_eq!(
        scroll.pixels(),
        96.0,
        "the second counts from the first one's item"
    );
    t.perform(&notch(-100.0));
    t.pump_for(Duration::from_millis(150));
    assert_eq!(scroll.pixels(), 64.0);
    assert!(!scroll.position().is_scrolling(), "the wheel is at rest");
    t.finish();
}

#[test]
fn a_wheel_packet_steps_or_scrolls_by_its_unit_and_precision() {
    use ScrollPrecision::{Notched, Precise, Unknown};
    use ScrollUnit::{Detents, Lines, Pages, Pixels};
    // Over items of 32, what a packet of 70 pixels, 2 detents or lines, or half a page comes to:
    // at once, and once the wheel is quiet.
    for (unit, precision, amount, at_once, quiet) in [
        (Detents, Unknown, 2.0, 0.0, 64.0),
        (Detents, Precise, 2.0, 0.0, 64.0),
        (Detents, Notched, 2.0, 0.0, 64.0),
        (Lines, Notched, 2.0, 0.0, 32.0),
        (Pixels, Notched, 70.0, 0.0, 32.0),
        (Pixels, Notched, -70.0, 0.0, 0.0),
        (Pixels, Unknown, 70.0, 70.0, 64.0),
        (Pixels, Precise, 70.0, 70.0, 64.0),
        (Lines, Unknown, 2.0, 106.0, 96.0),
        (Pages, Notched, 0.5, 150.0, 160.0),
    ] {
        let scroll = ScrollController::new();
        let mut laid = laid(items(&scroll, 32.0));
        packet(&laid, unit, precision, (0.0, amount), Modifiers::NONE);
        assert_eq!(
            scroll.pixels(),
            at_once,
            "{amount} {unit:?}, {precision:?}: at once"
        );
        run(&mut laid, Duration::from_millis(1400));
        assert_eq!(
            scroll.pixels(),
            quiet,
            "{amount} {unit:?}, {precision:?}: once quiet"
        );
    }
}

#[test]
fn a_high_resolution_wheel_steps_once_per_whole_detent() {
    let part = 1.0 / 120.0;
    let ms = Duration::from_millis;
    let scroll = ScrollController::new();
    let mut laid = laid(items(&scroll, 32.0));
    for _ in 0..119 {
        turn(&laid, part);
    }
    run(&mut laid, ms(200));
    assert_eq!(scroll.pixels(), 0.0, "119 parts are no detent");
    turn(&laid, part);
    run(&mut laid, ms(200));
    assert_eq!(scroll.pixels(), 32.0, "120 are one");
    for _ in 0..240 {
        turn(&laid, part);
    }
    run(&mut laid, ms(200));
    assert_eq!(scroll.pixels(), 96.0, "240 more are two");

    turn(&laid, 0.75);
    turn(&laid, -0.5);
    turn(&laid, 0.5);
    run(&mut laid, ms(200));
    assert_eq!(scroll.pixels(), 96.0, "a reversal drops what was carried");
    turn(&laid, 0.25);
    run(&mut laid, ms(100));
    assert_eq!(scroll.pixels(), 96.0, "0.75 since the last reversal");
    turn(&laid, 0.25);
    run(&mut laid, ms(200));
    assert_eq!(scroll.pixels(), 128.0);

    turn(&laid, 0.75);
    run(&mut laid, Duration::from_secs(2));
    turn(&laid, 0.75);
    run(&mut laid, ms(200));
    assert_eq!(
        scroll.pixels(),
        128.0,
        "the end of the latch drops it, as does the next one's first part"
    );
    scroll.jump_to(320.0).expect("it is laid out");
    run(&mut laid, ms(20));
    turn(&laid, 0.75);
    run(&mut laid, ms(200));
    assert_eq!(
        scroll.pixels(),
        320.0,
        "so does a move of the item under it"
    );
}

#[test]
fn a_shifted_notch_steps_a_horizontal_wheel() {
    let content = |controller: &ScrollController, axis| {
        SingleChildScrollView::new()
            .controller(controller.clone())
            .scroll_direction(axis)
            .snap_policy(Items::of(32.0))
            .child(SizedBox::new(2000.0, 2000.0))
    };
    for (axis, shifted, expected) in [
        (Axis::Horizontal, true, 32.0),
        (Axis::Horizontal, false, 0.0),
        (Axis::Vertical, true, 0.0),
        (Axis::Vertical, false, 32.0),
    ] {
        let scroll = ScrollController::new();
        let mut laid = laid(content(&scroll, axis));
        let modifiers = if shifted {
            Modifiers::SHIFT
        } else {
            Modifiers::NONE
        };
        packet(
            &laid,
            ScrollUnit::Detents,
            ScrollPrecision::Unknown,
            (0.0, 1.0),
            modifiers,
        );
        run(&mut laid, Duration::from_millis(200));
        assert_eq!(scroll.pixels(), expected, "{axis:?}, Shift {shifted}");
    }
}

#[test]
fn a_scrollable_whose_policy_has_no_step_scrolls_a_notch_as_before() {
    let scroll = ScrollController::new();
    let pages: SharedSnapPolicy = Rc::new(PageSnap::new(ViewportFraction::FULL));
    let mut t = show(VIEW, VIEW, view(&scroll, 32.0, pages));
    t.perform(&notch(50.0));
    t.perform(&notch(50.0));
    t.pump_for(Duration::from_millis(150));
    assert_eq!(scroll.pixels(), 100.0, "two notches are 100 pixels");
    t.perform(&stream(30.0));
    t.pump_for(Duration::from_secs(2));
    assert_eq!(
        scroll.pixels(),
        130.0,
        "and a stream stays where it left off"
    );
    t.finish();
}

#[test]
fn at_its_last_item_a_wheel_leaves_a_notch_to_the_scrollable_around_it() {
    let (outer, inner) = (ScrollController::new(), ScrollController::new());
    let mut t = show(
        VIEW,
        VIEW,
        SingleChildScrollView::new()
            .controller(outer.clone())
            .child(Column::new(vec![
                SizedBox::new(VIEW, VIEW).child(items(&inner, 32.0)).boxed(),
                SizedBox::new(VIEW, 1000.0).boxed(),
            ])),
    );
    let last = 32.0 * f64::from(ITEMS - 1);
    inner.jump_to(last - 32.0).expect("it is laid out");
    t.pump();
    t.perform(&notch(50.0));
    t.pump_for(Duration::from_millis(150));
    assert_eq!((inner.pixels(), outer.pixels()), (last, 0.0));
    // A new latch: the wheel's own burst stays with it.
    t.pump_for(Duration::from_secs(2));
    t.perform(&notch(50.0));
    t.pump_for(Duration::from_millis(150));
    assert_eq!((inner.pixels(), outer.pixels()), (last, 50.0));
    t.finish();
}

/// Answers `step` as told.
struct StepBy(Box<dyn Fn() -> f64>);

impl std::fmt::Debug for StepBy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StepBy").finish_non_exhaustive()
    }
}

impl SnapPolicy for StepBy {
    fn target(&self, metrics: &ScrollMetrics, _velocity: f64) -> f64 {
        (metrics.pixels / 32.0).round() * 32.0
    }

    fn step(&self, _metrics: &ScrollMetrics, from: f64, steps: i32) -> Option<f64> {
        let answer = (self.0)();
        Some(if steps == 0 && answer.is_finite() {
            from
        } else {
            answer
        })
    }
}

#[test]
fn a_step_that_panics_or_is_not_finite_leaves_the_wheel_where_it_stands() {
    for broken in [f64::NAN, f64::INFINITY] {
        let answer = Rc::new(Cell::new(broken));
        let scroll = ScrollController::new();
        let told = Rc::clone(&answer);
        let policy: SharedSnapPolicy = Rc::new(StepBy(Box::new(move || told.get())));
        let mut t = show(VIEW, VIEW, view(&scroll, 32.0, policy));
        t.perform(&notch(50.0));
        t.perform(&arrow("ArrowDown"));
        t.perform(&stream(70.0));
        t.pump_for(Duration::from_millis(400));
        assert_eq!(scroll.pixels(), 0.0, "{broken} is nowhere");
        answer.set(32.0);
        t.perform(&notch(50.0));
        t.pump_for(Duration::from_millis(150));
        assert_eq!(scroll.pixels(), 32.0, "the next notch works");
        t.finish();
    }

    let armed = Rc::new(Cell::new(true));
    let scroll = ScrollController::new();
    let fails = Rc::clone(&armed);
    let policy: SharedSnapPolicy = Rc::new(StepBy(Box::new(move || {
        assert!(!fails.get(), "the policy fails");
        32.0
    })));
    let mut laid = laid(view(&scroll, 32.0, policy));
    let _ = catch_unwind(AssertUnwindSafe(|| turn(&laid, 1.0)));
    run(&mut laid, Duration::from_millis(400));
    assert_eq!(scroll.pixels(), 0.0, "a policy that panics moves nothing");
    armed.set(false);
    turn(&laid, 1.0);
    run(&mut laid, Duration::from_millis(200));
    assert_eq!(scroll.pixels(), 32.0, "and the next detent works");
}

/// What moves the wheel when a step is asked of it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum InFlight {
    Nothing,
    Notch,
    Fling,
    Programmatic,
    QuietSettle,
}

#[test]
fn a_step_counts_from_the_notches_target_and_else_from_the_item_shown() {
    let extent = 32.0;
    let from = 640.0;
    for state in [
        InFlight::Nothing,
        InFlight::Notch,
        InFlight::Fling,
        InFlight::Programmatic,
        InFlight::QuietSettle,
    ] {
        for asked in ["a notch", "an arrow"] {
            let scroll = ScrollController::new();
            let mut t = show(VIEW, VIEW, items(&scroll, extent));
            scroll.jump_to(from).expect("it is laid out");
            t.pump();
            match state {
                InFlight::Nothing => {}
                InFlight::Notch => {
                    t.perform(&notch(50.0));
                    t.pump_for(FRAME * 2);
                }
                InFlight::Fling => {
                    fling(&mut t, 3000.0);
                    t.pump_for(FRAME * 10);
                }
                InFlight::Programmatic => {
                    let _ = scroll.animate_to(
                        from + 1000.0,
                        Duration::from_secs(1),
                        SharedCurve::new(curves::LINEAR),
                    );
                    t.pump_for(FRAME * 10);
                }
                InFlight::QuietSettle => {
                    t.perform(&stream(10.0));
                    t.pump_for(QUIET + FRAME * 3);
                }
            }
            let shown = scroll.pixels();
            let base = match state {
                InFlight::Notch => from + extent,
                _ => (shown / extent).round() * extent,
            };
            if state != InFlight::Nothing {
                assert_ne!(shown, base, "premise: {state:?} is on its way at {shown}");
            }
            match asked {
                "a notch" => t.perform(&notch(50.0)),
                _ => t.perform(&arrow("ArrowDown")),
            }
            t.pump_for(Duration::from_millis(200));
            assert_eq!(
                scroll.pixels(),
                base + extent,
                "{asked} during {state:?}, asked at {shown}"
            );
            t.pump_for(Duration::from_secs(2));
            assert_eq!(scroll.pixels(), base + extent, "{asked} ends {state:?}");
            t.finish();
        }
    }
}

#[test]
fn an_arrow_moves_one_item_and_a_page_key_a_page_and_at_least_one() {
    for (extent, page) in [(40.0, 240.0), (500.0, 500.0)] {
        let scroll = ScrollController::new();
        let mut t = show(VIEW, VIEW, items(&scroll, extent));
        for (key, expected) in [
            ("ArrowUp", 0.0),
            ("ArrowDown", extent),
            ("ArrowDown", 2.0 * extent),
            ("ArrowUp", extent),
            ("PageDown", extent + page),
            ("PageUp", extent),
            ("End", extent * f64::from(ITEMS - 1)),
            ("ArrowDown", extent * f64::from(ITEMS - 1)),
            ("Home", 0.0),
        ] {
            t.perform(&arrow(key));
            t.pump();
            assert_eq!(scroll.pixels(), expected, "{key} over items of {extent}");
        }
        t.finish();
    }
}

#[test]
fn an_arrow_back_at_the_start_of_a_notch_keeps_the_item() {
    for has_moved in [false, true] {
        let scroll = ScrollController::new();
        let mut t = show(VIEW, VIEW, items(&scroll, 32.0));
        if has_moved {
            t.perform(&notch(50.0));
            assert!(scroll.pixels() > 0.0, "premise: a frame has shown it move");
            t.perform(&arrow("ArrowUp"));
        } else {
            t.perform(&notch_and_arrow(50.0, "ArrowUp"));
        }
        t.pump_for(Duration::from_millis(400));
        assert_eq!(
            scroll.pixels(),
            0.0,
            "one forward and one back: {has_moved}"
        );
        t.finish();
    }
}

/// Ask the scroll view for `action`, as assistive technology does.
fn ask(laid: &mut LaidOut, action: Action, data: Option<ActionData>) -> ActionOutcome {
    let target_node = {
        let tree = laid.a11y_tree().expect("semantics are on");
        let mut offering = tree
            .nodes()
            .filter(|node| node.supports_action(action))
            .map(|node| node.id());
        offering.next().expect("the view offers it")
    };
    let did = laid
        .invoke_semantics_action(ActionRequest {
            action,
            target_tree: TreeId::ROOT,
            target_node,
            data,
        })
        .expect("it is offered");
    laid.pump();
    did
}

#[test]
fn an_assistive_step_counts_from_the_same_item_as_an_arrow() {
    let line = || Some(ActionData::ScrollUnit(A11yUnit::Item));
    let page = || Some(ActionData::ScrollUnit(A11yUnit::Page));
    for state in [
        InFlight::Nothing,
        InFlight::Notch,
        InFlight::Programmatic,
        InFlight::QuietSettle,
    ] {
        for (action, data, distance) in [
            (Action::Increment, None, 40.0),
            (Action::ScrollDown, line(), 40.0),
            (Action::ScrollDown, page(), 240.0),
            (Action::Decrement, None, -40.0),
            (Action::ScrollUp, page(), -240.0),
        ] {
            let scroll = ScrollController::new();
            let mut laid = laid(items(&scroll, 40.0));
            scroll.jump_to(640.0).expect("it is laid out");
            laid.pump();
            match state {
                InFlight::Notch => {
                    turn(&laid, 1.0);
                    run(&mut laid, FRAME * 2);
                }
                InFlight::Programmatic => {
                    let _ = scroll.animate_to(
                        1640.0,
                        Duration::from_secs(1),
                        SharedCurve::new(curves::LINEAR),
                    );
                    run(&mut laid, FRAME * 10);
                }
                InFlight::QuietSettle => {
                    packet(
                        &laid,
                        ScrollUnit::Pixels,
                        ScrollPrecision::Unknown,
                        (0.0, 10.0),
                        Modifiers::NONE,
                    );
                    run(&mut laid, QUIET + FRAME * 3);
                }
                InFlight::Nothing | InFlight::Fling => {}
            }
            let shown = scroll.pixels();
            let base = match state {
                InFlight::Notch => 680.0,
                _ => (shown / 40.0).round() * 40.0,
            };
            assert_eq!(ask(&mut laid, action, data), ActionOutcome::Performed);
            run(&mut laid, Duration::from_secs(2));
            assert_eq!(
                scroll.pixels(),
                base + distance,
                "{action:?} during {state:?}, asked at {shown}"
            );
        }
    }
}

#[test]
fn an_assistive_step_past_the_last_item_is_not_performed() {
    let scroll = ScrollController::new();
    let mut laid = laid(items(&scroll, 32.0));
    let last = 32.0 * f64::from(ITEMS - 1);
    scroll.jump_to(last - 32.0).expect("it is laid out");
    laid.pump();
    let request = |laid: &LaidOut| {
        let tree = laid.a11y_tree().expect("semantics are on");
        let target_node = tree
            .nodes()
            .find(|node| node.supports_action(Action::Increment))
            .map(|node| node.id())
            .expect("the position is adjustable");
        ActionRequest {
            action: Action::Increment,
            target_tree: TreeId::ROOT,
            target_node,
            data: None,
        }
    };
    let further = request(&laid);
    assert_eq!(
        laid.invoke_semantics_action(further.clone()).ok(),
        Some(ActionOutcome::Performed)
    );
    assert_eq!(scroll.pixels(), last);
    // Asked again before a frame tells the platform that nothing is left.
    assert_ne!(
        laid.invoke_semantics_action(further).ok(),
        Some(ActionOutcome::Performed)
    );
    assert_eq!(scroll.pixels(), last);
}

#[test]
fn a_quiet_stream_settles_a_wheel_before_its_latch_ends() {
    let scroll = ScrollController::new();
    let mut t = show(VIEW, VIEW, items(&scroll, 32.0));
    for shown in [10.0, 20.0, 30.0, 40.0] {
        t.perform(&stream(10.0));
        t.pump_for(SHORT_OF_QUIET);
        assert_eq!(
            scroll.pixels(),
            shown,
            "a packet before the quiet holds it off"
        );
    }
    t.pump_for(FRAME * 4);
    assert!(scroll.pixels() < 40.0, "quiet for 150 ms it sets off");
    t.pump_for(Duration::from_millis(900));
    assert_eq!(scroll.pixels(), 32.0, "for the nearest item");
    assert!(!scroll.position().is_scrolling(), "and rests there");
    t.finish();
}

#[test]
fn a_packet_after_a_quiet_settle_scrolls_from_what_is_shown() {
    let scroll = ScrollController::new();
    let mut t = show(VIEW, VIEW, items(&scroll, 32.0));
    t.perform(&stream(12.0));
    t.pump_for(QUIET + FRAME * 5);
    let shown = scroll.pixels();
    assert!(shown > 0.0 && shown < 12.0, "premise: it settles: {shown}");
    t.perform(&stream(30.0));
    assert_eq!(scroll.pixels(), shown + 30.0);
    t.pump_for(SHORT_OF_QUIET);
    assert_eq!(scroll.pixels(), shown + 30.0, "the settle stopped");
    t.pump_for(Duration::from_secs(1));
    assert_eq!(scroll.pixels(), 32.0, "and the new quiet settles it");
    t.finish();
}

#[test]
fn a_contact_before_a_quiet_settle_cancels_it() {
    let scroll = ScrollController::new();
    let mut t = show(VIEW, VIEW, items(&scroll, 32.0));
    t.perform(&stream(12.0));
    let finger = HeldPointer::touch();
    finger.press(&mut t, pt(150.0, 250.0));
    finger.move_to(&mut t, pt(150.0, 200.0));
    finger.move_to(&mut t, pt(150.0, 190.0));
    let dragged = scroll.pixels();
    assert!(dragged > 12.0, "premise: the finger drags it: {dragged}");
    t.pump_for(Duration::from_secs(2));
    assert_eq!(scroll.pixels(), dragged, "the finger holds it");
    finger.release(&mut t);
    t.pump_for(Duration::from_secs(1));
    assert_eq!(scroll.pixels(), (dragged / 32.0).round() * 32.0);
    t.finish();
}

#[test]
fn a_phased_stream_settles_when_it_ends() {
    let scroll = ScrollController::new();
    let mut t = show(VIEW, VIEW, items(&scroll, 32.0));
    let phase = |phase, dy| {
        Gesture::new()
            .wheel(wheel().precise().in_phase(phase, 0.0, dy))
            .build()
    };
    t.perform(&phase(ScrollPhase::Began, 20.0));
    t.perform(&phase(ScrollPhase::Changed, 20.0));
    let shown = scroll.pixels();
    t.pump_for(Duration::from_secs(1));
    assert_eq!(scroll.pixels(), shown, "fingers that rest keep it");
    t.perform(&phase(ScrollPhase::Ended, 0.0));
    t.pump_for(Duration::from_secs(1));
    assert_eq!(scroll.pixels(), (shown / 32.0).round() * 32.0);

    t.perform(&phase(ScrollPhase::Began, 20.0));
    let shown = scroll.pixels();
    t.pump_for(Duration::from_secs(4));
    assert_eq!(
        scroll.pixels(),
        (shown / 32.0).round() * 32.0,
        "one that never says its end settles with its latch"
    );
    t.finish();
}

#[test]
fn a_part_of_a_detent_stops_a_fling_and_the_wheel_settles() {
    let scroll = ScrollController::new();
    let mut laid = laid(items(&scroll, 32.0));
    let _ = scroll.animate_to(
        1000.0,
        Duration::from_secs(1),
        SharedCurve::new(curves::LINEAR),
    );
    run(&mut laid, FRAME * 13);
    turn(&laid, 0.25);
    let shown = scroll.pixels();
    assert_ne!(shown % 32.0, 0.0, "premise: caught between items: {shown}");
    run(&mut laid, FRAME * 3);
    assert_eq!(scroll.pixels(), shown, "the wheel stopped it");
    run(&mut laid, Duration::from_secs(1));
    assert_eq!(scroll.pixels(), (shown / 32.0).round() * 32.0);
}

#[test]
fn a_fling_coasts_to_its_target_never_faster_than_it_was_let_go() {
    for (extent, speed) in [
        (32.0, 600.0),
        (32.0, 3000.0),
        (150.0, 1500.0),
        (150.0, 3000.0),
        (300.0, 3000.0),
    ] {
        let scroll = ScrollController::new();
        let mut t = show(VIEW, VIEW, items(&scroll, extent));
        fling(&mut t, speed);
        let mut last = scroll.pixels();
        let mut rested = None;
        let mut speeds = Vec::new();
        for frame in 1..=300_u32 {
            t.pump();
            let now = scroll.pixels();
            speeds.push((now - last) / FRAME.as_secs_f64());
            if !scroll.position().is_scrolling() {
                rested = Some(FRAME * frame);
                break;
            }
            last = now;
        }
        let rested = rested.expect("it comes to rest");
        assert!(
            rested < Duration::from_millis(3200),
            "items of {extent} at {speed}: rests after {rested:?}"
        );
        assert_eq!(
            scroll.pixels() % extent,
            0.0,
            "items of {extent} at {speed}: rests on one"
        );
        assert!(scroll.pixels() >= extent, "it went somewhere");
        let fastest = speeds.iter().copied().fold(0.0_f64, f64::max);
        assert!(
            fastest <= speed * 1.05,
            "items of {extent} at {speed}: moved at {fastest}"
        );
        assert!(
            speeds.windows(2).all(|pair| pair[1] <= pair[0] + 1e-6),
            "items of {extent} at {speed}: it only slows down: {speeds:?}"
        );
        t.finish();
    }
}

/// Friction only slows a scroll down, so it cannot reach a target behind the release: the spring
/// turns the scroll round and brings it there.
#[test]
fn a_fling_whose_policy_coasts_to_a_target_behind_it_settles_there() {
    #[derive(Debug)]
    struct Back;
    impl SnapPolicy for Back {
        fn target(&self, _metrics: &ScrollMetrics, _velocity: f64) -> f64 {
            32.0
        }
        fn travel(&self, _metrics: &ScrollMetrics, _velocity: f64, _target: f64) -> SnapTravel {
            SnapTravel::Coast
        }
    }
    let scroll = ScrollController::new();
    let mut t = show(VIEW, VIEW, view(&scroll, 32.0, Rc::new(Back)));
    fling(&mut t, 1200.0);
    let released = scroll.pixels();
    assert!(
        released > 32.0,
        "premise: let go past the target, at {released}"
    );
    t.settle();
    assert_eq!(scroll.pixels(), 32.0);
    t.finish();
}

/// A policy whose `travel` fails still settles on the target it chose, on the spring.
#[test]
fn a_travel_that_panics_settles_by_the_spring() {
    #[derive(Debug)]
    struct Fails(Rc<RefCell<u32>>);
    impl SnapPolicy for Fails {
        fn target(&self, metrics: &ScrollMetrics, _velocity: f64) -> f64 {
            (metrics.pixels / 32.0).ceil() * 32.0
        }
        fn travel(&self, _metrics: &ScrollMetrics, _velocity: f64, _target: f64) -> SnapTravel {
            *self.0.borrow_mut() += 1;
            panic!("the policy fails");
        }
    }
    let asked = Rc::new(RefCell::new(0));
    let scroll = ScrollController::new();
    let mut t = show(
        VIEW,
        VIEW,
        view(&scroll, 32.0, Rc::new(Fails(Rc::clone(&asked)))),
    );
    let lift = catch_unwind(AssertUnwindSafe(|| fling(&mut t, 600.0)));
    assert!(lift.is_err(), "the policy's panic is the lift's");
    t.pump_for(Duration::from_secs(2));
    assert_eq!(*asked.borrow(), 1);
    assert!(scroll.pixels() > 0.0);
    assert_eq!(scroll.pixels() % 32.0, 0.0, "at {}", scroll.pixels());
    t.finish_unchecked("the policy's panic unwound the lift, which poisons the tester");
}

/// Takes the first pixels of the steps it is offered, as a collapsing header does.
struct Takes(Cell<f64>);

impl NestedScrollConnection for Takes {
    fn pre_scroll(&self, step: &ScrollStep) -> Vec2 {
        let taken = step.available.y.clamp(0.0, self.0.get());
        self.0.set(self.0.get() - taken);
        Vec2::new(0.0, taken)
    }
}

#[test]
fn a_notch_a_participant_cuts_short_settles_on_an_item() {
    let scroll = ScrollController::new();
    let mut t = show(
        VIEW,
        VIEW,
        NestedScroll::new(Rc::new(Takes(Cell::new(20.0))), items(&scroll, 32.0)),
    );
    t.perform(&notch(50.0));
    let mut furthest = 0.0_f64;
    for _ in 0..90 {
        t.pump();
        furthest = furthest.max(scroll.pixels());
    }
    assert!(
        furthest > 0.0 && furthest <= 12.5,
        "premise: the header took 20 pixels of 32, at {furthest}"
    );
    assert_eq!(scroll.pixels(), 0.0, "the nearest item to 12");
    t.pump_for(Duration::from_secs(2));
    assert_eq!(scroll.pixels(), 0.0);
    t.finish();
}

#[test]
fn a_listener_that_panics_on_a_packet_leaves_the_settle_owed() {
    let scroll = ScrollController::new();
    let mut laid = laid(items(&scroll, 32.0));
    let armed = Rc::new(Cell::new(true));
    let fails = Rc::clone(&armed);
    let listener = scroll.listenable().listen(Rc::new(move || {
        assert!(!fails.replace(false), "the listener fails");
    }));
    let pixels = |laid: &LaidOut| {
        packet(
            laid,
            ScrollUnit::Pixels,
            ScrollPrecision::Unknown,
            (0.0, 70.0),
            Modifiers::NONE,
        );
    };
    let _ = catch_unwind(AssertUnwindSafe(|| pixels(&laid)));
    assert!(!armed.get(), "premise: it failed");
    assert_eq!(scroll.pixels(), 70.0, "premise: after the packet moved it");
    run(&mut laid, Duration::from_secs(1));
    assert_eq!(scroll.pixels(), 64.0, "and the wheel settles");
    drop(listener);
}

#[test]
fn a_press_in_the_quiet_holds_the_wheel_until_it_lifts() {
    let scroll = ScrollController::new();
    let mut t = show(VIEW, VIEW, items(&scroll, 32.0));
    t.perform(&stream(12.0));
    t.pump_for(FRAME * 3);
    let finger = HeldPointer::touch();
    finger.press(&mut t, pt(150.0, 150.0));
    t.pump_for(Duration::from_secs(2));
    assert_eq!(scroll.pixels(), 12.0, "a still finger holds it");
    finger.release(&mut t);
    t.pump_for(Duration::from_secs(1));
    assert_eq!(scroll.pixels(), 0.0, "and its lift settles it");
    t.finish();
}

#[test]
fn a_rebuild_before_a_quiet_settle_keeps_it() {
    let scroll = ScrollController::new();
    let content = |overscroll| {
        framed(
            VIEW,
            VIEW,
            items(&scroll, 32.0).overscroll_behavior(overscroll),
        )
    };
    let mut t = Tester::mount(content(OverscrollBehavior::Auto));
    t.perform(&stream(12.0));
    // Another overscroll behaviour is another owner of the same position.
    t.replace_root(content(OverscrollBehavior::Contain));
    assert_eq!(scroll.pixels(), 12.0);
    t.pump_for(Duration::from_secs(1));
    assert_eq!(
        scroll.pixels(),
        0.0,
        "the owner that serves it now settles it"
    );
    t.finish();
}

#[test]
fn a_reversed_wheel_steps_the_way_the_packet_points() {
    let scroll = ScrollController::new();
    let mut t = show(VIEW, VIEW, items(&scroll, 32.0).reverse(true));
    t.perform(&notch(-50.0));
    t.pump_for(Duration::from_millis(150));
    assert_eq!(scroll.pixels(), 32.0, "up is further along it");
    t.perform(&arrow("ArrowUp"));
    t.pump();
    assert_eq!(scroll.pixels(), 64.0);
    t.perform(&notch(50.0));
    t.pump_for(Duration::from_millis(150));
    assert_eq!(scroll.pixels(), 32.0);
    t.finish();
}

#[test]
fn an_arrow_on_the_way_of_a_notch_leaves_a_plain_list_as_it_was() {
    let scroll = ScrollController::new();
    let content = SingleChildScrollView::new()
        .controller(scroll.clone())
        .child(Focus::new(SizedBox::new(VIEW, 2000.0)).autofocus(true));
    let mut t = show(VIEW, VIEW, content);
    t.perform(&notch_and_arrow(50.0, "ArrowUp"));
    t.pump_for(Duration::from_millis(400));
    assert_eq!(
        scroll.pixels(),
        50.0,
        "the list is at its start, and the notch goes on"
    );
    t.finish();
}

#[test]
fn what_is_left_of_a_detent_counts_from_the_item_it_stepped_to() {
    let ms = Duration::from_millis;
    let scroll = ScrollController::new();
    let mut laid = laid(items(&scroll, 32.0));
    turn(&laid, 1.25);
    run(&mut laid, ms(200));
    assert_eq!(scroll.pixels(), 32.0);
    turn(&laid, 0.75);
    run(&mut laid, ms(200));
    assert_eq!(
        scroll.pixels(),
        64.0,
        "a quarter was left of the first turn"
    );

    let last = 32.0 * f64::from(ITEMS - 1);
    scroll.jump_to(last).expect("it is laid out");
    run(&mut laid, ms(20));
    turn(&laid, -0.75);
    turn(&laid, 1.0);
    turn(&laid, -0.25);
    run(&mut laid, ms(200));
    assert_eq!(
        scroll.pixels(),
        last,
        "a turn past the last item drops what was carried back from it"
    );
    turn(&laid, -0.75);
    run(&mut laid, ms(200));
    assert_eq!(scroll.pixels(), last - 32.0);
}

#[test]
fn a_policy_that_asks_for_the_spring_gets_it() {
    let scroll = ScrollController::new();
    let policy: SharedSnapPolicy = Rc::new(Items {
        extent: 32.0,
        travel: SnapTravel::Spring,
    });
    let mut t = show(VIEW, VIEW, view(&scroll, 32.0, policy));
    fling(&mut t, 3000.0);
    let mut last = scroll.pixels();
    let mut fastest = 0.0_f64;
    for _ in 0..180 {
        t.pump();
        fastest = fastest.max((scroll.pixels() - last) / FRAME.as_secs_f64());
        last = scroll.pixels();
    }
    assert!(
        fastest > 4000.0,
        "a spring over 47 items outruns the finger, at {fastest}"
    );
    assert_eq!(scroll.pixels() % 32.0, 0.0);
    t.finish();
}

#[test]
fn a_packet_that_failed_leaves_no_target_for_the_next_notch() {
    let scroll = ScrollController::new();
    let mut laid = laid(items(&scroll, 32.0));
    let armed = Rc::new(Cell::new(true));
    let fails = Rc::clone(&armed);
    let listener = scroll.listenable().listen(Rc::new(move || {
        assert!(!fails.replace(false), "the listener fails");
    }));
    let _ = catch_unwind(AssertUnwindSafe(|| {
        packet(
            &laid,
            ScrollUnit::Pixels,
            ScrollPrecision::Unknown,
            (0.0, 70.0),
            Modifiers::NONE,
        );
    }));
    assert!(!armed.get(), "premise: it failed");
    scroll.jump_to(320.0).expect("it is laid out");
    run(&mut laid, FRAME * 2);
    turn(&laid, 1.0);
    run(&mut laid, Duration::from_millis(200));
    assert_eq!(scroll.pixels(), 352.0, "one item from the one shown");
    drop(listener);
}

#[test]
fn a_phased_packet_after_one_without_a_phase_waits_for_the_latch() {
    let scroll = ScrollController::new();
    let mut t = show(VIEW, VIEW, items(&scroll, 32.0));
    t.perform(&stream(6.0));
    t.perform(
        &Gesture::new()
            .wheel(wheel().precise().in_phase(ScrollPhase::Changed, 0.0, 6.0))
            .build(),
    );
    t.pump_for(Duration::from_secs(1));
    assert_eq!(scroll.pixels(), 12.0, "fingers still rest on the pad");
    t.pump_for(Duration::from_secs(4));
    assert_eq!(scroll.pixels(), 0.0);
    t.finish();
}

#[test]
fn a_click_in_the_quiet_on_an_item_reaches_it() {
    let scroll = ScrollController::new();
    let taps = Rc::new(Cell::new(0));
    let tapped = Rc::clone(&taps);
    let content = SingleChildScrollView::new()
        .controller(scroll.clone())
        .snap_policy(Items::of(32.0))
        .child(
            GestureDetector::new()
                .behavior(HitTestBehavior::Opaque)
                .on_tap(move |_| tapped.set(tapped.get() + 1))
                .child(SizedBox::new(VIEW, 3000.0)),
        );
    let mut t = show(VIEW, VIEW, content);
    t.perform(&stream(32.0));
    t.perform(&tap_at(pt(150.0, 150.0)));
    t.pump();
    assert_eq!(taps.get(), 1, "the wheel stands on its item");
    t.pump_for(Duration::from_secs(1));
    t.perform(&stream(12.0));
    t.perform(&tap_at(pt(150.0, 150.0)));
    t.pump_for(Duration::from_secs(1));
    assert_eq!(taps.get(), 1, "between two, the press catches the wheel");
    assert_eq!(scroll.pixels(), 32.0);
    t.finish();
}

/// Whole items, until its steps fail.
#[derive(Debug)]
struct Failing {
    items: Items,
    is_broken: Rc<Cell<bool>>,
}

impl SnapPolicy for Failing {
    fn target(&self, metrics: &ScrollMetrics, velocity: f64) -> f64 {
        self.items.target(metrics, velocity)
    }

    fn step(&self, metrics: &ScrollMetrics, from: f64, steps: i32) -> Option<f64> {
        if self.is_broken.get() {
            return Some(f64::NAN);
        }
        self.items.step(metrics, from, steps)
    }
}

#[test]
fn a_step_that_fails_costs_no_settle_owed_before_it() {
    let failing = || {
        let is_broken = Rc::new(Cell::new(false));
        let policy: SharedSnapPolicy = Rc::new(Failing {
            items: Items {
                extent: 32.0,
                travel: SnapTravel::Coast,
            },
            is_broken: Rc::clone(&is_broken),
        });
        let scroll = ScrollController::new();
        let t = show(VIEW, VIEW, view(&scroll, 32.0, policy));
        (is_broken, scroll, t)
    };

    let (is_broken, scroll, mut t) = failing();
    t.perform(&stream(12.0));
    is_broken.set(true);
    t.perform(&stream(5.0));
    assert_eq!(scroll.pixels(), 12.0, "premise: the packet is refused");
    t.pump_for(Duration::from_secs(1));
    assert_eq!(scroll.pixels(), 0.0, "the quiet after the first settles it");
    t.finish();

    let (is_broken, scroll, mut t) = failing();
    let phase = |phase, dy| {
        Gesture::new()
            .wheel(wheel().precise().in_phase(phase, 0.0, dy))
            .build()
    };
    t.perform(&phase(ScrollPhase::Began, 12.0));
    is_broken.set(true);
    t.perform(&phase(ScrollPhase::Ended, 5.0));
    // The latch ended in this frame, which is the first of the settle.
    let settling = scroll.pixels();
    assert!(
        settling > 0.0 && settling < 12.0,
        "premise: the packet is refused, {settling}"
    );
    t.pump_for(Duration::from_secs(1));
    assert_eq!(scroll.pixels(), 0.0, "the latch ended with the packet");
    t.finish();
}
