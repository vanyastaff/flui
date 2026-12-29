//! Whose a pointer is, the interface's or the application's under it.

use std::cell::Cell;
use std::rc::Rc;

use flui_embed::InputHandled::{self, No, Yes};
use flui_foundation::geometry::Offset;
use flui_interaction::events::{
    PointerEvent, PointerId, PointerKind, make_cancel_event_for_id, make_down_event_for_id,
    make_move_event_for_id, make_up_event_for_id,
};
use flui_interaction::pointer::HitTestBehavior;
use flui_painting::styling::Color;
use flui_platform::PlatformInput;
use flui_platform::input::pointer::PointerFrame;
use flui_widgets::{ColoredBox, Listener, Positioned, SizedBox, Stack, Text};

use crate::support::{Application, Panel};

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
    let hover = |at| make_move_event_for_id(finger(1), at, PointerKind::Mouse).expect("a place");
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

/// A hidden interface takes no pointer, and has let go of the contact that was on it.
#[test]
fn a_hidden_interface_takes_no_pointer() {
    let mut app = Application::new(Panel::default());
    app.settle();
    assert_eq!(heard(&mut app, down(1, ON)), Yes);
    app.ui.set_visible(false);
    assert_eq!(heard(&mut app, moved(1, ON)), No);
    assert_eq!(heard(&mut app, down(2, ON)), No);
    app.ui.set_visible(true);
    app.settle();
    assert_eq!(heard(&mut app, moved(1, OFF)), No);
}
