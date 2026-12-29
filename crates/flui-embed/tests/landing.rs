//! Whose a pointer is, the interface's or the application's under it.

use std::cell::Cell;
use std::num::NonZeroU8;
use std::rc::Rc;
use std::time::Duration;

use flui_embed::InputHandled::{self, No, Yes};
use flui_foundation::geometry::{Offset, Point};
use flui_interaction::events::{
    DeviceId, PanZoomEvent, PanZoomPhase, PanZoomTransform, PointerButtons, PointerEvent,
    PointerId, PointerKind, PointerPosition, PointerSource, SwipeOffset, TouchpadHoldEvent,
    TouchpadHoldPhase, TouchpadSwipeEvent, TouchpadSwipePhase, make_cancel_event_for_id,
    make_down_event_for_id, make_move_event_for_id, make_scroll_event, make_up_event_for_id,
};
use flui_interaction::pointer::HitTestBehavior;
use flui_painting::styling::Color;
use flui_platform::input::pointer::{MotionAcceleration, MotionDelta, RawMotion, ScrollPhase};
use flui_platform::{EventTime, PlatformInput, PointerFrame};

use flui_widgets::{
    ColoredBox, Listener, Positioned, SingleChildScrollView, SizedBox, Stack, Text,
};

use crate::support::{Application, FRAME, Panel, draw};

/// On the panel, which is 100 pixels wide and high in the corner.
const ON: Offset<f64> = Offset::new(50.0, 50.0);
/// Where the interface shows nothing.
const OFF: Offset<f64> = Offset::new(300.0, 200.0);

fn finger(id: u64) -> PointerId {
    PointerId::try_from(id).expect("an id above zero")
}

fn down(id: u64, at: Offset<f64>) -> PointerEvent {
    make_down_event_for_id(finger(id), at, PointerKind::Touch).expect("a place")
}

fn moved(id: u64, at: Offset<f64>) -> PointerEvent {
    make_move_event_for_id(finger(id), at, PointerKind::Touch).expect("a place")
}

/// A mouse that moves to `at` with no button held.
fn hovered(id: u64, at: Offset<f64>) -> PointerEvent {
    let mut event = make_move_event_for_id(finger(id), at, PointerKind::Mouse).expect("a place");
    if let PointerEvent::Move(motion) = &mut event {
        motion.buttons = PointerButtons::default();
    }
    event
}

fn up(id: u64, at: Offset<f64>) -> PointerEvent {
    make_up_event_for_id(finger(id), at, PointerKind::Touch).expect("a place")
}

fn heard(app: &mut Application, event: PointerEvent) -> InputHandled {
    app.ui.input(PlatformInput::Pointer(event))
}

/// A contact belongs until it ends to whichever it began on: a drag off the interface stays the
/// interface's, and one of the application's stays that over the panel. The next is asked anew.
#[test]
fn a_contact_is_whose_it_began_on() {
    let mut app = Application::new(Panel::default());
    app.settle();
    for (began, went, whose) in [(ON, OFF, Yes), (OFF, ON, No)] {
        assert_eq!(heard(&mut app, down(1, began)), whose);
        assert_eq!(heard(&mut app, moved(1, went)), whose);
        assert_eq!(heard(&mut app, up(1, went)), whose);
    }
    assert_eq!(heard(&mut app, down(1, ON)), Yes);
    let cancel = make_cancel_event_for_id(finger(1), PointerKind::Touch);
    assert_eq!(heard(&mut app, cancel), Yes);
    assert_eq!(heard(&mut app, down(1, OFF)), No);
}

/// Two contacts are answered for apart, and a frame of both is the interface's.
#[test]
fn two_contacts_are_answered_for_apart() {
    let mut app = Application::new(Panel::default());
    app.settle();
    assert_eq!(heard(&mut app, down(1, ON)), Yes);
    assert_eq!(heard(&mut app, down(2, OFF)), No);
    assert_eq!(heard(&mut app, moved(1, OFF)), Yes);
    assert_eq!(heard(&mut app, moved(2, ON)), No);
    let both = PointerFrame::try_new(vec![moved(2, ON), moved(1, OFF)]).expect("two contacts");
    assert_eq!(app.ui.input(PlatformInput::PointerFrame(both)), Yes);
}

/// A mouse that hovers is the interface's where something of it is, and what lets a pointer
/// through hears it and leaves it to the application.
#[test]
fn a_hover_is_whose_it_is_over() {
    let heard_by_the_veil = Rc::new(Cell::new(0));
    let hears = Rc::clone(&heard_by_the_veil);
    let mut app = Application::new(Stack::new((
        Positioned::new(ColoredBox::new(Color::RED).child(SizedBox::new(100.0, 100.0)))
            .left(0.0)
            .top(0.0),
        Positioned::new(Text::new("a label")).left(0.0).top(150.0),
        Listener::new()
            .behavior(HitTestBehavior::Translucent)
            .on_pointer_down(move |_, _| hears.set(hears.get() + 1))
            .child(SizedBox::expand()),
    )));
    let hover = |at| hovered(1, at);
    assert_eq!(heard(&mut app, hover(ON)), No, "nothing is laid out yet");
    app.settle();
    assert_eq!(heard(&mut app, hover(ON)), Yes);
    assert_eq!(
        heard(&mut app, hover(Offset::new(5.0, 155.0))),
        Yes,
        "a text"
    );
    assert_eq!(heard(&mut app, hover(OFF)), No);
    assert_eq!(heard(&mut app, down(1, OFF)), No);
    assert_eq!(heard_by_the_veil.get(), 1);
}

/// A hidden interface takes no press. The contacts of before keep to whom they were: the
/// application never had the press of the interface's, and has not lifted its own.
#[test]
fn a_hidden_interface_takes_no_press() {
    let mut app = Application::new(Panel::default());
    app.settle();
    assert_eq!(heard(&mut app, down(1, ON)), Yes);
    assert_eq!(heard(&mut app, down(2, OFF)), No);
    app.ui.set_visible(false);
    assert_eq!(heard(&mut app, down(3, ON)), No);
    app.ui.set_visible(true);
    app.settle();
    for (id, whose) in [(1, Yes), (2, No), (3, No)] {
        assert_eq!(heard(&mut app, moved(id, ON)), whose, "contact {id}");
        assert_eq!(heard(&mut app, up(id, OFF)), whose, "contact {id}");
        assert_eq!(heard(&mut app, down(id, ON)), Yes, "contact {id}");
    }
}

/// A mouse that comes back with no button held hovers, though its release was told to another
/// window.
#[test]
fn a_mouse_released_elsewhere_hovers_again() {
    let mut app = Application::new(Panel::default());
    app.settle();
    let mouse = |at| make_down_event_for_id(finger(1), at, PointerKind::Mouse).expect("a place");
    let hover = |at| hovered(1, at);
    for (began, back, whose) in [(ON, OFF, No), (OFF, ON, Yes)] {
        heard(&mut app, mouse(began));
        app.ui.set_focused(false);
        app.ui.set_focused(true);
        assert_eq!(heard(&mut app, hover(back)), whose);
    }
}

/// A pinch belongs to whichever it began on, as a contact does.
#[test]
fn a_pinch_is_whose_it_began_on() {
    let mut app = Application::new(Panel::default());
    app.settle();
    for (began, went, whose) in [(ON, OFF, Yes), (OFF, ON, No)] {
        for (at, phase) in [
            (began, PanZoomPhase::Start),
            (went, PanZoomPhase::Update(PanZoomTransform::IDENTITY)),
            (went, PanZoomPhase::End),
        ] {
            let pointer = PointerSource::new(finger(9), PointerKind::Trackpad);
            let at = PointerPosition::try_new(Point::new(at.dx, at.dy)).expect("a place");
            let pinch = PanZoomEvent::new(pointer, EventTime::from_nanos(0), at, phase);
            assert_eq!(heard(&mut app, PointerEvent::PanZoom(pinch)), whose);
        }
    }
}

/// A wheel is whose it is over, whoever has the button that is held; the one that turns a list
/// goes on turning it where the pointer has left it, and is the interface's until it rests.
#[test]
fn a_wheel_is_of_what_it_turns() {
    let long = ColoredBox::new(Color::RED).child(SizedBox::new(100.0, 1000.0));
    let list = SizedBox::new(100.0, 100.0).child(SingleChildScrollView::new().child(long));
    let mut app = Application::new(Stack::new((Positioned::new(list).left(0.0).top(0.0),)));
    app.settle();
    let wheel = |at| make_scroll_event(at, Offset::new(0.0, 20.0)).expect("a place");
    assert_eq!(heard(&mut app, down(1, OFF)), No);
    assert_eq!(heard(&mut app, wheel(OFF)), No);
    drop(app.turn_after(Duration::from_secs(5)));
    app.settle();
    assert_eq!(
        heard(&mut app, wheel(ON)),
        Yes,
        "under the application's drag"
    );
    assert_eq!(heard(&mut app, wheel(OFF)), Yes, "the list turns on");
    drop(app.turn_after(Duration::from_secs(5)));
    app.settle();
    assert_eq!(heard(&mut app, wheel(OFF)), No, "the wheel had rested");
}

/// Before the first picture there is nothing to press: a press then is the application's alone.
#[test]
fn a_press_before_the_first_picture_is_not_heard_later() {
    let panel = Panel::default();
    let mut app = Application::new(panel.clone());
    assert_eq!(heard(&mut app, down(1, ON)), No);
    app.settle();
    assert_eq!(panel.presses.get(), 0);
    assert_eq!(heard(&mut app, up(1, ON)), No);
    assert_eq!(heard(&mut app, down(1, ON)), Yes);
    app.settle();
    assert_eq!(panel.presses.get(), 1);
}

/// So is one that waits for a frame that is not drawn yet, and what follows it.
#[test]
fn a_wheel_heard_later_keeps_what_follows_it() {
    let long = ColoredBox::new(Color::RED).child(SizedBox::new(100.0, 1000.0));
    let list = SizedBox::new(100.0, 100.0).child(SingleChildScrollView::new().child(long));
    let panel = Panel::default();
    let mut app = Application::new(Stack::new((
        Positioned::new(list).left(0.0).top(0.0),
        Positioned::new(panel.clone()).left(0.0).top(200.0),
    )));
    app.settle();
    app.begin_widening(&panel);
    let undrawn = app.turn_after(FRAME).frame.expect("the panel widens");
    let wheel = |at| make_scroll_event(at, Offset::new(0.0, 20.0)).expect("a place");
    let off = Offset::new(350.0, 100.0);
    assert_eq!(heard(&mut app, wheel(off)), No);
    assert_eq!(heard(&mut app, wheel(ON)), Yes);
    assert_eq!(heard(&mut app, wheel(off)), Yes, "the list will turn on");
    draw(undrawn);
}

/// A swipe of a touchpad belongs to whichever it began on.
#[test]
fn a_swipe_is_whose_it_began_on() {
    let mut app = Application::new(Panel::default());
    app.settle();
    for (began, went, whose) in [(ON, OFF, Yes), (OFF, ON, No)] {
        for (at, phase) in [
            (began, TouchpadSwipePhase::Start),
            (went, TouchpadSwipePhase::Update(SwipeOffset::ZERO)),
            (went, TouchpadSwipePhase::End),
        ] {
            let pointer = PointerSource::new(finger(9), PointerKind::Trackpad);
            let at = PointerPosition::try_new(Point::new(at.dx, at.dy)).expect("a place");
            let fingers = NonZeroU8::new(3).expect("three");
            let swipe =
                TouchpadSwipeEvent::new(pointer, EventTime::from_nanos(0), at, fingers, phase);
            assert_eq!(heard(&mut app, PointerEvent::TouchpadSwipe(swipe)), whose);
        }
    }
}

/// A pointer the application locked reports how its device moved, and a drag goes on by it as by a
/// move; so does a rest of the fingers on a touchpad.
#[test]
fn a_locked_pointer_moves_whose_drag_it_is() {
    let mut app = Application::new(Panel::default());
    app.settle();
    let source = PointerSource::new(finger(1), PointerKind::Mouse);
    let place = |at: Offset<f64>| PointerPosition::try_new(Point::new(at.dx, at.dy)).ok();
    let time = EventTime::from_nanos(0);
    let locked = |rests: Option<Offset<f64>>| {
        let delta = MotionDelta::try_new(4.0, 0.0).expect("finite");
        let mut motion = RawMotion::new(source, time, delta, MotionAcceleration::None);
        motion.position = rests.and_then(place);
        PointerEvent::RawMotion(motion)
    };
    let rest = |at| {
        let at = place(at).expect("a place");
        let phase = TouchpadHoldPhase::Begin;
        PointerEvent::TouchpadHold(TouchpadHoldEvent::new(source, time, at, phase))
    };
    assert_eq!(heard(&mut app, locked(Some(ON))), Yes, "nothing is held");
    assert_eq!(heard(&mut app, locked(None)), No);
    for (began, other, whose) in [(ON, OFF, Yes), (OFF, ON, No)] {
        heard(&mut app, down(1, began));
        for event in [locked(None), locked(Some(other)), rest(other)] {
            assert_eq!(heard(&mut app, event), whose);
        }
        heard(&mut app, up(1, began));
    }
}

/// A wheel that waits takes what follows it only where it may turn something: not over a panel
/// that does not scroll, nor once its own gesture ended.
#[test]
fn a_wheel_that_waits_keeps_only_what_it_will_turn() {
    let long = ColoredBox::new(Color::RED).child(SizedBox::new(100.0, 1000.0));
    let list = SizedBox::new(100.0, 100.0).child(SingleChildScrollView::new().child(long));
    let panel = Panel::default();
    let mut app = Application::new(Stack::new((
        Positioned::new(list).left(0.0).top(0.0),
        Positioned::new(panel.clone()).left(0.0).top(200.0),
    )));
    app.settle();
    app.begin_widening(&panel);
    let undrawn = app.turn_after(FRAME).frame.expect("the panel widens");
    let off = Offset::new(350.0, 100.0);
    let wheel = |id, device, at, phase: Option<ScrollPhase>| {
        let event = make_scroll_event(at, Offset::new(0.0, 20.0)).expect("a place");
        let PointerEvent::Scroll(mut scroll) = event else {
            unreachable!("a scroll")
        };
        scroll.pointer.id = finger(id);
        scroll.pointer.device = device;
        scroll.phase = phase;
        PointerEvent::Scroll(scroll)
    };
    let on_the_panel = Offset::new(50.0, 250.0);
    assert_eq!(heard(&mut app, wheel(1, None, on_the_panel, None)), Yes);
    assert_eq!(heard(&mut app, wheel(1, None, off, None)), No, "no list");

    let (began, goes_on) = (Some(ScrollPhase::Began), Some(ScrollPhase::Changed));
    assert_eq!(heard(&mut app, wheel(2, None, ON, began)), Yes);
    assert_eq!(heard(&mut app, wheel(2, None, off, goes_on)), Yes);
    let ended = Some(ScrollPhase::Ended);
    assert_eq!(heard(&mut app, wheel(2, None, off, ended)), Yes, "its end");
    assert_eq!(heard(&mut app, wheel(2, None, off, goes_on)), No, "ended");

    // The device tells whose a scroll is, whatever pointer it names.
    let device = |id| DeviceId::try_from(id).ok();
    let (one, other) = (device(7), device(8));
    assert_eq!(heard(&mut app, wheel(3, one, ON, None)), Yes);
    assert_eq!(heard(&mut app, wheel(4, one, off, None)), Yes, "one wheel");
    assert_eq!(heard(&mut app, wheel(3, other, off, None)), No, "another");
    let pressed = make_down_event_for_id(finger(5), off, PointerKind::Mouse).expect("a place");
    heard(&mut app, pressed);
    let cancelled = make_cancel_event_for_id(finger(5), PointerKind::Mouse);
    assert_eq!(heard(&mut app, wheel(5, None, ON, None)), Yes);
    heard(&mut app, cancelled);
    assert_eq!(heard(&mut app, wheel(5, None, off, None)), No, "cancelled");
    draw(undrawn);
}
