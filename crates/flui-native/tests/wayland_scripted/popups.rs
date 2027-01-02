//! A window's popups on surfaces of their own (ADR-0536): what the host asks of the compositor for
//! each, and what of the compositor's answers reaches the window's handler.

use crate::hold::hold_for;
use std::num::NonZeroU64;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::{DeviceSize, Offset, Point, Rect, Size};
use flui_foundation::{PopupId, PressId};
use flui_native::Platform as _;
use flui_native::testing::wayland::{present_popup, run_for, text_store_host};
use flui_native::testing::wayland_compositor::{AskedPopup, Ended, KEY_A, Offer, Step};
use flui_platform::input::keyboard::{KeyPress, KeyState};
use flui_platform::input::pointer::PointerEvent;

use flui_platform::popup::{
    NoFit, PlacementAlignment, PlacementSide, PopupArea, PopupCommand, PopupDismissal, PopupEvent,
    PopupGeneration, PopupPage, PopupPlacement, PopupShow, PopupSurface, PopupSurfaceChange,
};
use flui_platform::text::store::TextStore;
use flui_platform::{
    CloseDecision, DragDropEvent, PlatformInput, WindowCapability, WindowCommand, WindowExtent,
    WindowOptions,
};
use flui_testing::text_store_kit::InMemoryTextStore;
use flui_testing::window_commands::AdmitAndApply as _;
use flui_testing::window_handler::{HandlerCall, RecordingWindowHandler};

use crate::cases::{Session, apply};

/// The room around a page on its surface for its shadow.
const SHADOW: i32 = 32;
const ANCHOR: Rect = Rect::from_ltrb(20.0, 30.0, 120.0, 54.0);

/// A pointer event as a case compares it: the popup it was on, what it was, and where a press was.
type Pointed = (Option<PopupId>, &'static str, Option<Point<f64>>);

fn popup(raw: u64) -> PopupId {
    PopupId::from_wire(NonZeroU64::new(raw).expect("counted from one"))
}

/// A menu below [`ANCHOR`], or above it.
fn menu(width: f64, height: f64) -> PopupPage {
    let placement = PopupPlacement::new(PlacementSide::Below)
        .alignment(PlacementAlignment::Start)
        .fallback(PlacementSide::Above)
        .no_fit(NoFit::Shrink)
        .gap(4.0);
    let size = WindowExtent::try_new(Size::new(width, height)).expect("an extent");
    PopupPage::new(size, ANCHOR, placement)
}

fn generation(count: u32) -> PopupGeneration {
    (1..count).fold(PopupGeneration::FIRST, |last, _| last.next())
}

fn show(session: &Session, id: u64, count: u32, page: PopupPage) {
    let show = PopupShow::new(popup(id), page).generation(generation(count));
    let command = PopupCommand::Show(Box::new(show));
    apply(session, WindowCommand::Popup(command));
}

/// A window the compositor shows on its output.
fn open(offer: Offer) -> Session {
    let session = Session::open(offer, WindowOptions::default().title("with popups"));
    session.compositor.play(Step::Enter(0));
    session.turn_until("the window on the screen", |session| {
        session.compositor.client_activity().frames > 0
            && matches!(
                session.window.state().popup_area,
                PopupArea::Compositor { .. }
            )
    });
    session
}

/// The popup of this number, once `ready`.
fn asked(session: &Session, number: u32, ready: impl Fn(&AskedPopup) -> bool) -> AskedPopup {
    let of = |client_activity: &flui_native::testing::wayland_compositor::ClientActivity| {
        let mut popups = client_activity.popups.iter();
        popups.find(|asked| asked.number == number).cloned()
    };
    let client_activity = session.heard_until("the popup", |client_activity| {
        of(client_activity).is_some_and(|it| ready(&it))
    });
    of(&client_activity).expect("just heard")
}

/// What the handler heard of the popups, in order.
fn heard_of_popups(session: &Session) -> Vec<HandlerCall> {
    let of_popups = |call: &HandlerCall| {
        matches!(
            call,
            HandlerCall::Popup(..) | HandlerCall::PopupSurfaceChanged(..) | HandlerCall::Closed
        )
    };
    session
        .handler
        .calls()
        .into_iter()
        .filter(of_popups)
        .collect()
}

fn events(session: &Session) -> Vec<(PopupId, PopupEvent)> {
    (heard_of_popups(session).into_iter())
        .filter_map(|call| match call {
            HandlerCall::Popup(id, event) => Some((id, event)),
            _ => None,
        })
        .collect()
}

/// The surfaces the handler was given for popups, in order.
fn surfaces(session: &Session) -> Vec<PopupSurface> {
    (heard_of_popups(session).into_iter())
        .filter_map(|call| match call {
            HandlerCall::PopupSurfaceChanged(_, PopupSurfaceChange::Shown(surface)) => {
                Some(surface)
            }
            _ => None,
        })
        .collect()
}

fn place(session: &Session, number: u32, placed: (i32, i32, i32, i32)) {
    session.compositor.play(Step::ConfigurePopup {
        popup: number,
        placed,
    });
}

fn no_errors(session: &Session) {
    run_for(&session.platform, Duration::from_millis(50)).expect("the loop turns");
    assert_eq!(session.compositor.client_activity().errors, []);
}

/// The compositor is asked to place the page by its anchor, side, gap and what may give; where it
/// puts it, and each time it moves it, reaches the handler, which was given a surface with room for
/// the shadow first. A page that asks for another place while the compositor owes an answer is
/// asked for once that came, and an answer names the request it is to.
///
/// Red-check: answer every configure with the newest request asked for, or send a request while
/// one is on its way.
/// ```diff linux
/// src/window/linux/wayland/toplevel/popups.rs
/// -                generation: shown_popup.show.generation,
/// +generation: self.popups.asked.borrow().as_slice().iter().find(|show| show.id == shown_popup.id()).map_or(shown_popup.show.generation, |show| show.generation),
/// ```
/// ```diff linux
/// src/window/linux/wayland/toplevel/popups.rs
/// -                if shown_popup.awaited.is_none() && moved {
/// +if moved {
/// ```
pub(crate) fn a_reactive_configure_moves_the_page() {
    let session = open(Offer::default());
    show(&session, 1, 1, menu(180.0, 90.5));
    let first = asked(&session, 0, |_| true);
    let place_asked = first.place;
    assert_eq!(place_asked.size, (180, 91), "whole pixels, none cut off");
    assert_eq!(
        place_asked.anchor_rect,
        (20, 26, 100, 32),
        "the gap on both sides, which a flip keeps"
    );
    // Bottom left and bottom right of the anchor; flip and resize up and down, slide along.
    assert_eq!((place_asked.anchor, place_asked.gravity), (6, 8));
    assert_eq!(place_asked.adjustment, 1 | 8 | 16 | 32);
    assert_eq!(place_asked.offset, (0, 0));
    assert!(place_asked.reactive);
    assert_eq!(events(&session), [], "the compositor did not answer yet");

    place(&session, 0, (20, 58, 180, 91));
    session.turn_until("the place", |session| events(session).len() == 1);
    let placed = |count, rect, side| {
        let event = PopupEvent::Placed {
            generation: generation(count),
            rect,
            side,
        };
        (popup(1), event)
    };
    let below = Rect::from_ltwh(20.0, 58.0, 180.0, 91.0);
    assert_eq!(events(&session), [placed(1, below, PlacementSide::Below)]);
    let given = surfaces(&session);
    assert_eq!(given.len(), 1);
    assert_eq!(given[0].size, with_shadow(180, 91));
    let corner = f64::from(SHADOW);
    assert_eq!(given[0].corner, Point::new(corner, corner));
    assert!(
        matches!(
            heard_of_popups(&session)[0],
            HandlerCall::PopupSurfaceChanged(..)
        ),
        "the surface is there before the page is shown on it"
    );
    assert!(present_popup(session.window.as_ref(), popup(1)));
    let page = Some((SHADOW, SHADOW, 180, 91));
    let drawn = asked(&session, 0, |asked| asked.buffer.is_some());
    assert_eq!((drawn.geometry, drawn.input), (page, page));
    assert_eq!(drawn.buffer, Some((180 + 2 * SHADOW, 91 + 2 * SHADOW)));

    // The compositor moves it by itself, across the anchor and with less room.
    place(&session, 0, (20, 0, 180, 26));
    session.turn_until("the move", |session| events(session).len() == 2);
    let above = Rect::from_ltwh(20.0, 0.0, 180.0, 26.0);
    assert_eq!(
        events(&session)[1],
        placed(1, above, PlacementSide::Above),
        "it answers no request"
    );
    assert_eq!(surfaces(&session)[1].size, with_shadow(180, 26));

    show(&session, 1, 2, menu(200.0, 40.0));
    asked(&session, 0, |asked| asked.repositions == 1);
    show(&session, 1, 3, menu(220.0, 40.0));
    run_for(&session.platform, Duration::from_millis(50)).expect("the loop turns");
    let waiting = asked(&session, 0, |_| true);
    assert_eq!((waiting.repositions, waiting.place.size), (1, (200, 40)));
    place(&session, 0, (20, 58, 200, 40));
    session.turn_until("the answer", |session| events(session).len() == 3);
    let answered = Rect::from_ltwh(20.0, 58.0, 200.0, 40.0);
    assert_eq!(
        events(&session)[2],
        placed(2, answered, PlacementSide::Below)
    );
    let newest = asked(&session, 0, |asked| asked.repositions == 2);
    assert_eq!(newest.place.size, (220, 40));

    // One that only moves it is applied with no frame of the renderer.
    place(&session, 0, (20, 58, 220, 40));
    session.turn_until("the newest place", |session| events(session).len() == 4);
    assert!(present_popup(session.window.as_ref(), popup(1)));
    let applied = asked(&session, 0, |asked| asked.buffer == Some((284, 104))).applied;
    place(&session, 0, (30, 58, 220, 40));
    asked(&session, 0, |asked| asked.applied == applied + 1);
    no_errors(&session);
}

fn with_shadow(width: i32, height: i32) -> DeviceSize {
    DeviceSize::new(width + 2 * SHADOW, height + 2 * SHADOW)
}

/// The compositor took a popup away: the renderer lets go of its surface, then its owner hears why,
/// and nothing of it is left at the compositor. Its owner may show it again.
///
/// Red-check: report the popup dismissed before its surface went, or keep its objects.
/// ```diff linux
/// src/window/linux/wayland/toplevel/popups.rs
/// -self.take_popup(id, failure);
///  let event = PopupEvent::Dismissed(PopupDismissal::System);
///  if self.popups.asked.borrow_mut().report(id, &event) {
///      failure.contain(|| self.delivery.dispatch_popup(id, event));
///  }
/// +self.take_popup(id, failure);
/// ```
/// ```diff linux
/// src/window/linux/wayland/toplevel/popups.rs
/// -self.popup.destroy();
/// -self.xdg_surface.destroy();
/// ```
pub(crate) fn popup_done_reaches_the_route() {
    let session = open(Offer::default());
    show(&session, 1, 1, menu(100.0, 50.0));
    asked(&session, 0, |_| true);
    place(&session, 0, (20, 58, 100, 50));
    session.turn_until("the place", |session| events(session).len() == 1);
    session.compositor.play(Step::DismissPopup(0));
    session.heard_until("the end of the popup", |client_activity| {
        client_activity.ended == [Ended::Popup(0)]
    });
    let gone = PopupEvent::Dismissed(PopupDismissal::System);
    assert_eq!(
        heard_of_popups(&session)[2..],
        [
            HandlerCall::PopupSurfaceChanged(popup(1), PopupSurfaceChange::Release),
            HandlerCall::Popup(popup(1), gone),
        ]
    );
    show(&session, 1, 2, menu(100.0, 50.0));
    asked(&session, 1, |_| true);
    no_errors(&session);
}

/// A submenu stands on its menu's popup: the compositor is asked for it once the menu is on the
/// screen, to place it from the menu's page, and both answers reach the handler in the window's
/// coordinates, the submenu's again as the menu moves. The menu taken away takes the submenu first,
/// as the protocol has it.
///
/// Red-check: make it a popup of the window, ask before the menu is shown, or destroy the menu
/// first.
/// ```diff linux
/// src/window/linux/wayland/toplevel/popups.rs
/// -            Some(parent) => {
/// -                &held
/// -                    .iter()
/// -                    .find(|shown_popup| shown_popup.id() == parent)?
/// -                    .xdg_surface
/// +Some(_) => &roles.as_ref()?.xdg_surface,
/// ```
/// ```diff linux
/// src/window/linux/wayland/toplevel/popups.rs
/// -is_mapped.then(|| client_frame::Rect {
/// +true.then(|| client_frame::Rect {
/// ```
/// ```diff linux
/// src/window/linux/wayland/toplevel/popups.rs
/// -loop {
/// -    let child = self.popups.last_on(id);
/// -    let Some(child) = child else { break };
/// -    self.take_popup(child, failure);
/// -}
/// @@
/// +self.take_popup(id, failure);
///  loop {
///      let child = self.popups.asked.borrow().last_on(id);
/// ```
pub(crate) fn a_submenu_is_a_popup_of_its_menu() {
    let session = open(Offer::default());
    show(&session, 1, 1, menu(100.0, 50.0));
    let page = PopupPage::new(
        WindowExtent::try_new(Size::new(80.0, 30.0)).expect("an extent"),
        Rect::from_ltrb(0.0, 10.0, 100.0, 30.0),
        PopupPlacement::new(PlacementSide::End).fallback(PlacementSide::Start),
    );
    let submenu = PopupShow::new(popup(2), page).child_of(popup(1));
    let command = PopupCommand::Show(Box::new(submenu));
    apply(&session, WindowCommand::Popup(command));
    asked(&session, 0, |_| true);
    place(&session, 0, (20, 58, 100, 50));
    session.turn_until("the menu's place", |session| events(session).len() == 1);
    run_for(&session.platform, Duration::from_millis(50)).expect("the loop turns");
    assert_eq!(
        session.compositor.client_activity().popups.len(),
        1,
        "no frame of the menu is on the screen"
    );
    assert!(present_popup(session.window.as_ref(), popup(1)));

    let of_menu = asked(&session, 1, |_| true);
    assert_eq!(of_menu.parent, Some(0));
    assert_eq!(of_menu.place.anchor_rect, (0, 10, 100, 20));
    place(&session, 1, (100, 10, 80, 30));
    session.turn_until("the submenu's place", |session| events(session).len() == 2);
    let placed = |id, rect, side| {
        let event = PopupEvent::Placed {
            generation: generation(1),
            rect,
            side,
        };
        (popup(id), event)
    };
    let beside = Rect::from_ltwh(120.0, 68.0, 80.0, 30.0);
    assert_eq!(events(&session)[1], placed(2, beside, PlacementSide::End));

    place(&session, 0, (0, 58, 100, 50));
    session.turn_until("both moved", |session| events(session).len() == 4);
    let moved = Rect::from_ltwh(100.0, 68.0, 80.0, 30.0);
    assert!(events(&session)[2..].contains(&placed(2, moved, PlacementSide::End)));

    session.compositor.play(Step::DismissPopup(0));
    session.heard_until("the end of both", |client_activity| {
        client_activity.ended == [Ended::Popup(1), Ended::Popup(0)]
    });
    let gone = PopupEvent::Dismissed(PopupDismissal::System);
    session.turn_until("both dismissed", |session| events(session).len() == 6);
    assert_eq!(events(&session)[4..], [(popup(2), gone), (popup(1), gone)]);
    no_errors(&session);
}

/// A window takes its popups with it as it hides and as it closes, the one on top first and each
/// before the window's own toplevel. The owner of a popup hears that the window took it, unless the
/// window closed.
///
/// Red-check: take the popups after the toplevel, or in the order they opened.
/// ```diff linux
/// src/window/linux/wayland/toplevel/role.rs
/// -self.take_popups(&mut failure);
///  // The handler lets go of its swap chain before this returns, a
/// @@
///  self.take_role();
/// +self.take_popups(&mut failure);
/// ```
/// ```diff linux
/// src/window/linux/wayland/toplevel/popups.rs
/// -            let Some(popup) = self.popups.shown_popups.borrow().last().map(ShownPopup::id) else {
/// +let Some(popup) = self.popups.shown_popups.borrow().first().map(ShownPopup::id) else {
/// ```
pub(crate) fn a_window_closes_its_popups_before_itself() {
    let two = |session: &Session, count: u32, numbers: [u32; 2]| {
        for (id, number) in [1, 2].into_iter().zip(numbers) {
            show(session, id, count, menu(100.0, 50.0));
            asked(session, number, |_| true);
            place(session, number, (20, 58, 100, 50));
            asked(session, number, |asked| asked.acknowledged == 1);
        }
    };
    let release = |id| HandlerCall::PopupSurfaceChanged(popup(id), PopupSurfaceChange::Release);
    let session = open(Offer::default());
    two(&session, 1, [0, 1]);
    let before = heard_of_popups(&session).len();
    apply(&session, WindowCommand::Hide);
    session.heard_until("the hidden toplevel's end", |client_activity| {
        client_activity.ended == [Ended::Popup(1), Ended::Popup(0), Ended::Toplevel]
    });
    let left = |id| {
        let gone = PopupEvent::Dismissed(PopupDismissal::WindowChanged);
        HandlerCall::Popup(popup(id), gone)
    };
    assert_eq!(
        heard_of_popups(&session)[before..],
        [release(2), release(1), left(1), left(2)]
    );
    // Asked for on a window off the screen, a popup is refused rather than kept for later.
    show(&session, 1, 2, menu(100.0, 50.0));
    session.turn_until("the refusal", |session| {
        events(session).last()
            == Some(&(
                popup(1),
                PopupEvent::Dismissed(PopupDismissal::WindowChanged),
            ))
            && events(session).len() == 5
    });

    apply(&session, WindowCommand::Show);
    let frames = session.compositor.client_activity().frames;
    session.turn_until("the window shown again", |session| {
        session.compositor.client_activity().frames > frames + 1
    });
    two(&session, 3, [2, 3]);
    let before = heard_of_popups(&session).len();
    apply(&session, WindowCommand::Close);
    session.heard_until("the closed toplevel's end", |client_activity| {
        client_activity.ended[3..] == [Ended::Popup(3), Ended::Popup(2), Ended::Toplevel]
    });
    assert_eq!(
        heard_of_popups(&session)[before..],
        [release(2), release(1), HandlerCall::Closed]
    );
    no_errors(&session);
}

/// What the pointer does on the surface of a popup is the popup's input, at the point of its page,
/// and none of the window's; once the popup is gone its surface reports nothing.
///
/// Red-check: count from the corner of the surface, or deliver it to the window.
/// ```diff linux
/// src/window/linux/wayland/toplevel/popups.rs
/// -corner: (f64::from(SHADOW), f64::from(SHADOW)),
/// +corner: (0.0, 0.0),
/// ```
/// ```diff linux
/// src/input/linux/wayland/dispatch.rs
/// -Some(popups.find(|popup| popup.key == surface)?.id)
/// +popups.find(|popup| popup.key == surface)?;
/// +None
/// ```
pub(crate) fn a_press_on_the_surface_of_a_popup_is_its_input() {
    let session = open(Offer::default().seat(5));
    show(&session, 7, 1, menu(100.0, 50.0));
    asked(&session, 0, |_| true);
    place(&session, 0, (20, 58, 100, 50));
    session.turn_until("the place", |session| events(session).len() == 1);
    session
        .compositor
        .play(Step::PointerEnter { x: 5.0, y: 6.0 });
    let pointer = |session: &Session| -> Vec<Pointed> {
        (session.handler.calls().into_iter())
            .filter_map(|call| match call {
                HandlerCall::Input(PlatformInput::Pointer(event)) => Some((None, event)),
                HandlerCall::PopupInput(id, PlatformInput::Pointer(event)) => {
                    Some((Some(id), event))
                }
                _ => None,
            })
            .filter_map(|(on, event)| match event {
                PointerEvent::Enter(_) => Some((on, "enter", None)),
                PointerEvent::Leave(_) => Some((on, "leave", None)),
                PointerEvent::Down(down) => {
                    let at = down.sample.position.get();
                    Some((on, "down", Some(at)))
                }
                PointerEvent::Up(_) => Some((on, "up", None)),
                _ => None,
            })
            .collect()
    };
    session.turn_until("the pointer on the window", |session| {
        pointer(session).len() == 1
    });
    let corner = f64::from(SHADOW);
    session.compositor.play(Step::PointerEnterPopup {
        popup: 0,
        x: corner + 10.0,
        y: corner + 5.0,
    });
    session.compositor.play(Step::PointerButton { down: true });
    session.compositor.play(Step::PointerButton { down: false });
    session.turn_until("the press on the popup", |session| {
        pointer(session).len() == 5
    });
    let on = Some(popup(7));
    assert_eq!(
        pointer(&session),
        [
            (None, "enter", None),
            (None, "leave", None),
            (on, "enter", None),
            (on, "down", Some(Point::new(10.0, 5.0))),
            (on, "up", None),
        ]
    );
    apply(
        &session,
        WindowCommand::Popup(PopupCommand::Close(popup(7))),
    );
    session.heard_until("the end of the popup", |client_activity| {
        client_activity.ended == [Ended::Popup(0)]
    });
    session.compositor.play(Step::PointerButton { down: true });
    no_errors(&session);
    assert_eq!(pointer(&session).len(), 5, "it is gone");
}

/// A drag over a popup is told to its window, at the point of the window's content it is over; one
/// over a popup that goes leaves the window, and is told nothing more of it.
///
/// Red-check: leave out the call of `WaylandDrag::popup_placed`, or of `popup_gone`.
/// ```diff linux
/// src/window/linux/wayland/toplevel/popups.rs
/// -failure.contain(|| self.drag.popup_placed(self.id, &surface, corner));
/// ```
/// ```diff linux
/// src/window/linux/wayland/toplevel/popups.rs
/// -failure.contain(|| self.drag.popup_gone(&taken.surface.0));
/// ```
pub(crate) fn a_drag_over_a_popup_is_its_windows() {
    let session = open(Offer::default().seat(5).drags());
    show(&session, 7, 1, menu(100.0, 50.0));
    asked(&session, 0, |_| true);
    place(&session, 0, (20, 58, 100, 50));
    session.turn_until("the place", |session| events(session).len() == 1);
    let drags = |session: &Session| -> Vec<(&'static str, Option<Point<f64>>)> {
        (session.handler.calls().into_iter())
            .filter_map(|call| match call {
                HandlerCall::Input(PlatformInput::DragDrop(event)) => Some(event),
                _ => None,
            })
            .filter_map(|event| match event {
                DragDropEvent::Entered { position, .. } => Some(("entered", position)),
                DragDropEvent::Moved { position, .. } => Some(("moved", Some(position))),
                DragDropEvent::Exited { .. } => Some(("exited", None)),
                DragDropEvent::Dropped { .. } => None,
            })
            .collect()
    };
    let corner = f64::from(SHADOW);
    for step in [
        Step::DragEnter {
            popup: None,
            x: 5.0,
            y: 6.0,
        },
        Step::DragEnter {
            popup: Some(0),
            x: corner + 10.0,
            y: corner + 5.0,
        },
        Step::DragMotion {
            x: corner + 90.0,
            y: corner + 40.0,
        },
    ] {
        session.compositor.play(step);
    }
    session.turn_until("the drag on the popup", |session| drags(session).len() == 4);
    let mut heard = vec![
        ("entered", Some(Point::new(5.0, 6.0))),
        ("exited", None),
        ("entered", Some(Point::new(30.0, 63.0))),
        ("moved", Some(Point::new(110.0, 98.0))),
    ];
    assert_eq!(drags(&session), heard);
    apply(
        &session,
        WindowCommand::Popup(PopupCommand::Close(popup(7))),
    );
    session.heard_until("the end of the popup", |client_activity| {
        client_activity.ended == [Ended::Popup(0)]
    });
    heard.push(("exited", None));
    session.turn_until("the drag to leave", |session| drags(session).len() == 5);
    // What the compositor said before it heard of the end, and the drag back on the window.
    for step in [
        Step::DragMotion { x: 50.0, y: 50.0 },
        Step::DragEnter {
            popup: None,
            x: 7.0,
            y: 8.0,
        },
    ] {
        session.compositor.play(step);
    }
    heard.push(("entered", Some(Point::new(7.0, 8.0))));
    session.turn_until("the drag on the window", |session| {
        drags(session).len() == 6
    });
    assert_eq!(drags(&session), heard);
    no_errors(&session);
}

/// A popup is drawn at its window's scale, and again as that changes.
///
/// Red-check: draw it at one, or tell the renderer of a surface once alone.
/// ```diff linux
/// src/window/linux/wayland/toplevel/popups.rs
/// -let metrics = scale::metrics(size, window.fitted(size));
/// +let metrics = scale::metrics(size, scale::BufferScale::ONE);
/// ```
/// ```diff linux
/// src/window/linux/wayland/toplevel/popups.rs
/// -            let Some(metrics) = metrics.filter(|metrics| shown_popup.told != Some(*metrics)) else {
/// +let Some(metrics) = metrics.filter(|_| shown_popup.told.is_none()) else {
/// ```
pub(crate) fn a_popup_is_drawn_at_the_scale_of_its_window() {
    let session = open(Offer::default().fractional_scale());
    show(&session, 1, 1, menu(100.0, 50.0));
    asked(&session, 0, |_| true);
    place(&session, 0, (20, 58, 100, 50));
    session.turn_until("the surface", |session| surfaces(session).len() == 1);
    session.compositor.play(Step::PreferFractionalScale(180));
    session.turn_until("the surface at another scale", |session| {
        surfaces(session).len() == 2
    });
    let given: Vec<_> = (surfaces(&session).iter())
        .map(|surface| (surface.size, surface.scale.get()))
        .collect();
    assert_eq!(
        given,
        [
            (DeviceSize::new(164, 114), 1.0),
            (DeviceSize::new(246, 171), 1.5),
        ]
    );
    assert!(present_popup(session.window.as_ref(), popup(1)));
    let drawn = asked(&session, 0, |asked| asked.buffer == Some((246, 171)));
    assert_eq!(
        drawn.destination,
        Some((164, 114)),
        "shown at its logical size"
    );
    no_errors(&session);
}

/// What the user chose on a popup is carried out after it closed: the press is still the input a
/// request names, here the one to bring a window forward.
///
/// Red-check: record an input on a popup under the surface of the popup.
/// ```diff linux
/// src/input/linux/wayland/dispatch.rs
/// -let surface = self.window_surface(&surface).unwrap_or(surface);
/// ```
pub(crate) fn a_press_on_a_popup_outlives_it() {
    let session = open(Offer::default().seat(5).activation());
    show(&session, 1, 1, menu(100.0, 50.0));
    asked(&session, 0, |_| true);
    place(&session, 0, (20, 58, 100, 50));
    session.turn_until("the place", |session| events(session).len() == 1);
    let at = f64::from(SHADOW) + 5.0;
    session.compositor.play(Step::PointerEnterPopup {
        popup: 0,
        x: at,
        y: at,
    });
    session.compositor.play(Step::PointerButton { down: true });
    session.compositor.play(Step::PointerButton { down: false });
    session.turn_until("the release", |session| {
        session.handler.calls().iter().any(|call| {
            matches!(
                call,
                HandlerCall::PopupInput(_, PlatformInput::Pointer(PointerEvent::Up(_)))
            )
        })
    });
    let close = PopupCommand::Close(popup(1));
    apply(&session, WindowCommand::Popup(close));
    session.heard_until("the end of the popup", |client_activity| {
        client_activity.ended == [Ended::Popup(0)]
    });
    apply(&session, WindowCommand::Activate);
    session.heard_until("the request with its input", |client_activity| {
        client_activity.activations == [true]
    });
    no_errors(&session);
}

/// A popup's owner that panics costs the user nothing else they asked for: the window is still
/// asked whether it closes, in the turn that took the request.
///
/// Red-check: let the panic leave the turn before the request is answered.
/// ```diff linux
/// src/window/linux/wayland/toplevel.rs
/// -failure.contain(|| self.settle_popups());
/// +self.settle_popups();
/// ```
pub(crate) fn a_popup_that_panics_keeps_the_request_to_close() {
    let session = open(Offer::default());
    session
        .handler
        .react_to_close_request(|| CloseDecision::KeepOpen);
    session
        .handler
        .react_to_popup(|_, _| panic!("the popup's owner"));
    show(&session, 1, 1, menu(100.0, 50.0));
    asked(&session, 0, |_| true);
    // Both are read in one turn: the loop does not run until both were sent.
    session.compositor.play(Step::CloseToplevel);
    place(&session, 0, (20, 58, 100, 50));
    hold_for(Duration::from_millis(50));
    let turns = || run_for(&session.platform, Duration::from_millis(200));
    drop(flui_foundation::panic::catch(turns).expect_err("the panic is raised"));
    let calls = session.handler.calls();
    assert!(calls.contains(&HandlerCall::CloseRequested), "{calls:?}");
    no_errors(&session);
}

/// On a shell too old to place a popup again, a window's popups stay inside it, and it says so.
pub(crate) fn an_old_shell_keeps_popups_in_the_window() {
    let session = Session::open(Offer::default().shell(2), WindowOptions::default());
    session.compositor.play(Step::Enter(0));
    session.turn_until("the window on its display", |session| {
        session.window.state().display.is_some()
    });
    let state = session.window.state();
    assert_eq!(state.popup_area, PopupArea::Inside);
    assert!(matches!(
        state.capabilities.popups(),
        WindowCapability::Absent(_)
    ));
    no_errors(&session);
}

/// The press of each pointer event that began one, in order.
fn presses(session: &Session) -> Vec<PressId> {
    (session.handler.calls().into_iter())
        .filter_map(|call| match call {
            HandlerCall::Input(PlatformInput::Pointer(PointerEvent::Down(down))) => down.press(),
            _ => None,
        })
        .collect()
}

/// Show popup `id`, which `press` opened.
fn show_opened_by(session: &Session, id: u64, press: PressId) {
    let show = PopupShow::new(popup(id), menu(100.0, 50.0)).opened_by(press);
    let command = PopupCommand::Show(Box::new(show));
    apply(session, WindowCommand::Popup(command));
}

/// A menu takes the seat with the serial of the press that opened it, though that press ended and
/// another came since. One menu of the application does: the compositor would end it for a second
/// grab beside the first. One no press opened takes nothing.
///
/// Red-check: grab with the seat's latest serial, after the first commit, or for each popup.
/// ```diff linux
/// src/window/linux/wayland/toplevel/popups.rs
/// -if let Some((seat, serial)) = &named {
/// -    popup.grab(seat, *serial);
/// +if let Some(input) = self.last_input.latest().filter(|_| named.is_some()) {
/// +    popup.grab(&input.seat, input.serial);
/// ```
/// ```diff linux
/// src/window/linux/wayland/toplevel/popups.rs
/// -if let Some((seat, serial)) = &named {
/// -    popup.grab(seat, *serial);
/// -}
/// -// With no buffer: the compositor answers with the first configure.
/// -surface.commit();
/// +surface.commit();
/// +if let Some((seat, serial)) = &named {
/// +    popup.grab(seat, *serial);
/// +}
/// ```
/// ```diff linux
/// src/window/linux/wayland/toplevel/popups.rs
/// -let press = show.opened_by.filter(|_| !self.input.popup_grabs());
/// +let press = show.opened_by;
/// ```
pub(crate) fn a_wayland_menu_grabs_with_the_serial_of_its_press() {
    let session = open(Offer::default().seat(5));
    let enter = Step::PointerEnter { x: 5.0, y: 6.0 };
    session.compositor.play(enter);
    for down in [true, false, true, false] {
        session.compositor.play(Step::PointerButton { down });
    }
    session.turn_until("two presses", |session| presses(session).len() == 2);
    let pressed = presses(&session);
    let serials = session.compositor.client_activity().presses;
    let grab = |number| asked(&session, number, |_| true).grab;

    show(&session, 1, 1, menu(100.0, 50.0));
    assert_eq!(grab(0), None, "no press opened it");
    show_opened_by(&session, 2, pressed[0]);
    assert_eq!(grab(1), Some(serials[0]));
    show_opened_by(&session, 3, pressed[1]);
    assert_eq!(grab(2), None, "beside one that has the seat");

    apply(
        &session,
        WindowCommand::Popup(PopupCommand::Close(popup(3))),
    );
    apply(
        &session,
        WindowCommand::Popup(PopupCommand::Close(popup(2))),
    );
    session.heard_until("the end of both", |client_activity| {
        client_activity.ended.len() == 2
    });
    show_opened_by(&session, 4, pressed[1]);
    assert_eq!(grab(3), Some(serials[1]), "the seat is free again");
    no_errors(&session);
}

/// A key that opens a menu is a press too: the menu takes the seat with the serial of the key-down
/// while the key is held, and of its release after, the newest event of the keyboard: Weston takes
/// that one alone.
///
/// Red-check: keep the serial of the key-down, or give the key no press.
/// ```diff linux
/// src/input/presses.rs
/// -*known = named;
/// ```
/// ```diff linux
/// src/input/linux/wayland/dispatch.rs
/// -let event = self.assembly.press_of_key((seat, code), serial, event);
/// ```
pub(crate) fn a_wayland_menu_a_key_opened_grabs_with_its_serial() {
    let session = open(Offer::default().seat(5));
    session.compositor.play(Step::KeyboardEnter);
    session
        .compositor
        .play(Step::PointerEnter { x: 5.0, y: 6.0 });
    for down in [true, false] {
        session.compositor.play(Step::PointerButton { down });
    }
    let of_the_key = |session: &Session| -> Vec<_> {
        (session.handler.calls().into_iter())
            .filter_map(|call| match call {
                HandlerCall::Input(PlatformInput::Keyboard(key)) => Some(key.press()),
                _ => None,
            })
            .collect()
    };
    for (number, down) in [(0, true), (1, false)] {
        let step = number as usize;
        session.compositor.play(Step::Key { code: KEY_A, down });
        session.turn_until("the key", |session| of_the_key(session).len() > step);
        let named = of_the_key(&session);
        let press = named[0].expect("a key names its press");
        assert_eq!(named[step], Some(press), "one press, down and up");
        assert_ne!(presses(&session), [press], "a click is another");
        let id = u64::from(down) + 1;
        show_opened_by(&session, id, press);
        // After the click's.
        let serial = session.compositor.client_activity().presses[1 + step];
        assert_eq!(asked(&session, number, |_| true).grab, Some(serial));
        let close = PopupCommand::Close(popup(id));
        apply(&session, WindowCommand::Popup(close));
        session.heard_until("the end", |client_activity| {
            client_activity.ended.len() > step
        });
    }
    no_errors(&session);
}

/// Two windows of one application with a menu each, both opened by presses that came before either
/// did: the second grabs nothing, since the compositor would end the connection of both.
///
/// Red-check: count the grabs of one window alone.
/// ```diff linux
/// src/input/linux/wayland/dispatch.rs
/// -(windows.iter()).any(|window| window.popups.iter().any(|popup| popup.grabs))
/// +(windows.iter()).skip(1).any(|window| window.popups.iter().any(|popup| popup.grabs))
/// ```
pub(crate) fn one_menu_of_the_application_grabs() {
    let session = open(Offer::default().seat(5));
    session
        .compositor
        .play(Step::PointerEnter { x: 5.0, y: 6.0 });
    for down in [true, false, true, false] {
        session.compositor.play(Step::PointerButton { down });
    }
    session.turn_until("two presses", |session| presses(session).len() == 2);
    let pressed = presses(&session);
    show_opened_by(&session, 1, pressed[0]);
    assert!(asked(&session, 0, |_| true).grab.is_some());

    let handler = RecordingWindowHandler::new();
    let window = session
        .platform
        .open_window(
            WindowOptions::default().title("another"),
            Rc::clone(&handler) as _,
        )
        .expect("a window opens");
    let other = Session {
        window,
        handler,
        ..session
    };
    other.compositor.play(Step::Enter(0));
    other.turn_until("the other window on the screen", |other| {
        matches!(
            other.window.state().popup_area,
            PopupArea::Compositor { .. }
        )
    });
    show_opened_by(&other, 2, pressed[1]);
    assert_eq!(asked(&other, 1, |_| true).grab, None);
    no_errors(&other);
}

/// A menu that grabs has the keyboard of the seat: its keys are its window's, which has them as it
/// had before.
///
/// Red-check: take the keyboard on a popup for one on no window.
/// ```diff linux
/// src/input/linux/wayland/dispatch/objects.rs
/// -let surface = shared.window_surface(&surface).unwrap_or(surface);
///  let focus = shared.surface_of(&surface);
/// ```
pub(crate) fn the_keys_of_a_menu_that_grabs_are_its_windows() {
    let session = open(Offer::default().seat(5));
    let enter = Step::PointerEnter { x: 5.0, y: 6.0 };
    session.compositor.play(Step::KeyboardEnter);
    session.compositor.play(enter);
    session.compositor.play(Step::PointerButton { down: true });
    session.turn_until("the press", |session| presses(session).len() == 1);
    show_opened_by(&session, 1, presses(&session)[0]);
    asked(&session, 0, |asked| asked.grab.is_some());
    session
        .compositor
        .play(Step::KeyboardEnterPopup { popup: 0 });
    for down in [true, false] {
        session.compositor.play(Step::Key { code: KEY_A, down });
    }
    session.turn_until("the key", |session| session.keys().len() == 2);
    assert_eq!(
        session.keys(),
        [KeyState::Down(KeyPress::First), KeyState::Up]
    );
    no_errors(&session);
}

/// The seat's text input goes with the keyboard to a menu that grabs: what the input method writes
/// there reaches the window's field, and the caret is told from the corner of the popup's surface once
/// that has a place.
///
/// Red-check: tell the text inputs of no popup, or not where it is.
/// ```diff linux
/// src/input/linux/wayland/dispatch.rs
/// -self.texts.attach_popup(popup.window, &popup.surface);
/// ```
/// ```diff linux
/// src/input/linux/wayland/dispatch.rs
/// -self.texts.popup_placed(surface, corner);
/// ```
pub(crate) fn an_input_method_writes_on_a_popup() {
    let session = open(Offer::default().seat(5).text_input());
    let store = InMemoryTextStore::new("");
    let host = text_store_host(session.window.as_ref());
    let host = host.expect("the compositor offers text input");
    host.focus_store(Some(Rc::clone(&store) as Rc<dyn TextStore>));
    show(&session, 1, 1, menu(100.0, 50.0));
    asked(&session, 0, |_| true);
    // A compositor may move the text input at the grab, before it says where the popup is.
    let enter = Step::TextInputEnterPopup { popup: 0 };
    session.compositor.play(enter);
    session.heard_until("the caret", |client_activity| {
        !client_activity.carets.is_empty()
    });
    place(&session, 0, (20, 58, 100, 50));
    session.turn_until("its place", |session| !events(session).is_empty());
    let Some((_, PopupEvent::Placed { rect, .. })) = events(&session).pop() else {
        panic!("the popup has a place");
    };
    let from_the_corner =
        Offset::new(f64::from(SHADOW), f64::from(SHADOW)) - Offset::from(rect.origin());
    session.heard_until("the caret at the place", |client_activity| {
        let told = client_activity.carets.last();
        told.map(|&(x, y)| Offset::new(f64::from(x), f64::from(y))) == Some(from_the_corner)
    });
    session.compositor.play(Step::InputMethodWrites("a"));
    session.turn_until("the text", |_| store.text() == "a");
    no_errors(&session);
}

/// What takes a popup away ends what is said of it: a popup the compositor made larger than a
/// surface can be is dismissed and has no place, nor has one that the report of another closed.
///
/// Red-check: report each place that came whether or not its popup is still there.
/// ```diff linux
/// src/window/linux/wayland/toplevel/popups.rs
/// -let stands = self.popups.asked.borrow_mut().report(popup, &event);
/// +let stands = true;
/// ```
pub(crate) fn a_popup_that_went_has_no_place() {
    let session = open(Offer::default());
    show(&session, 1, 1, menu(100.0, 50.0));
    asked(&session, 0, |_| true);
    place(&session, 0, (20, 58, 1_000_000, 50));
    session.turn_until("the end of the popup", |session| {
        !events(session).is_empty()
    });
    no_errors(&session);
    let dismissed = PopupEvent::Dismissed(PopupDismissal::System);
    assert_eq!(events(&session), [(popup(1), dismissed)]);

    let window = Rc::downgrade(&session.window);
    session.handler.react_to_popup(move |id, _| {
        if id == popup(3) {
            let window = window.upgrade().expect("the window is open");
            let close = PopupCommand::Close(popup(2));
            window
                .admit_and_apply(WindowCommand::Popup(close))
                .expect("taken by the window");
        }
    });
    show(&session, 2, 1, menu(100.0, 50.0));
    show(&session, 3, 1, menu(100.0, 50.0));
    asked(&session, 2, |_| true);
    // Both are read in one turn: the loop does not run until both were sent.
    place(&session, 1, (20, 58, 100, 50));
    place(&session, 2, (20, 58, 100, 50));
    hold_for(Duration::from_millis(50));
    session.heard_until("the end of the one below", |client_activity| {
        client_activity.ended.len() == 2
    });
    no_errors(&session);
    let of: Vec<_> = events(&session).iter().map(|(id, _)| *id).collect();
    assert_eq!(of, [popup(1), popup(3)]);
}

/// A window that leaves the screen takes every popup before its own role, one it is asked for
/// again, with the window itself, as another lets go of its surface included.
///
/// Red-check: stop at the first popup the window is asked for.
/// ```diff linux
/// src/window/linux/wayland/toplevel/popups.rs
/// -            let Some(popup) = self.popups.shown_popups.borrow().last().map(ShownPopup::id) else {
/// +let Some(popup) = self.popups.shown_popups.borrow().last().map(ShownPopup::id).filter(|id| !self.popups.asked.borrow().as_slice().iter().any(|show| show.id == *id)) else {
/// ```
pub(crate) fn a_hidden_window_keeps_no_popup_asked_for_meanwhile() {
    let session = open(Offer::default());
    for id in [1, 2] {
        show(&session, id, 1, menu(100.0, 50.0));
    }
    asked(&session, 1, |_| true);
    place(&session, 0, (20, 58, 100, 50));
    place(&session, 1, (20, 58, 100, 50));
    session.turn_until("both surfaces", |session| surfaces(session).len() == 2);
    let window = Rc::downgrade(&session.window);
    session.handler.react_to_popup_surface(move |id, change| {
        if id == popup(2) && matches!(change, PopupSurfaceChange::Release) {
            let window = window.upgrade().expect("the window is open");
            let commands = [
                WindowCommand::Show,
                WindowCommand::Popup(PopupCommand::Show(Box::new(
                    PopupShow::new(popup(1), menu(90.0, 50.0)).generation(generation(2)),
                ))),
            ];
            for command in commands {
                window
                    .admit_and_apply(command)
                    .expect("taken by the window");
            }
        }
    });
    apply(&session, WindowCommand::Hide);
    session.heard_until("the end of all", |client_activity| {
        client_activity.ended.len() == 3
    });
    let ended = session.compositor.client_activity().ended;
    assert_eq!(ended, [Ended::Popup(1), Ended::Popup(0), Ended::Toplevel]);
    no_errors(&session);
}

/// A drag over a window whose seat the compositor removes leaves the window, which no `leave`
/// tells it of: the drop area it lit goes dark.
///
/// Red-check: keep the drag until the next one enters.
/// ```diff linux
/// src/drag/linux/wayland.rs
/// -failure.contain(|| self.leave_with_the_seat());
/// ```
pub(crate) fn a_drag_ends_with_its_seat() {
    let session = open(Offer::default().seat(7).drags());
    let drags = |session: &Session| -> Vec<&'static str> {
        (session.handler.calls().into_iter())
            .filter_map(|call| match call {
                HandlerCall::Input(PlatformInput::DragDrop(event)) => Some(event),
                _ => None,
            })
            .map(|event| match event {
                DragDropEvent::Entered { .. } => "entered",
                DragDropEvent::Moved { .. } => "moved",
                DragDropEvent::Exited { .. } => "exited",
                DragDropEvent::Dropped { .. } => "dropped",
            })
            .collect()
    };
    session.compositor.play(Step::DragEnter {
        popup: None,
        x: 5.0,
        y: 6.0,
    });
    session.turn_until("the drag", |session| drags(session) == ["entered"]);
    session.compositor.play(Step::RemoveSeat);
    session.turn_until("the drag to leave", |session| {
        drags(session) == ["entered", "exited"]
    });
    no_errors(&session);
}
