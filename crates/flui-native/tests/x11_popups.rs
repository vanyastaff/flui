//! The X11 host's popups on the harness's X server (ADR-0536): where the server has a menu, what
//! XTest's pointer and keys on it reach, and what takes it away.

use std::cell::RefCell;
use std::num::NonZeroU64;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use flui_foundation::geometry::{Point, Rect, Size};
use flui_foundation::{DragSessionId, IdMint, PopupId, PressId, UiRuntimeId};
use flui_native::testing::x11::run_for;
use flui_platform::input::keyboard::KeyState;
use flui_platform::input::pointer::PointerEvent;
use flui_platform::input::regions::{InputRegion, InputRegionKind};
use flui_platform::popup::{
    PlacementSide, PopupArea, PopupCommand, PopupDismissal, PopupEvent, PopupGeneration, PopupPage,
    PopupPlacement, PopupShow, PopupSurface, PopupSurfaceChange,
};
use flui_platform::transfer::drag::{
    DragSessionKey, OsDragEnd, OsDragRequest, OsDragTerms, ProcessNonce,
};
use flui_platform::transfer::{
    DropFeedback, RepresentationDescriptor, TransferActions, TransferFormat, TransferPayload,
};
use flui_platform::{
    AppTitleBar, CursorGrab, DragDropEvent, PlatformInput, WindowCommand, WindowExtent,
    WindowFrame, WindowOptions,
};
use flui_testing::window_commands::AdmitAndApply as _;
use flui_testing::window_conformance::WindowFixture as _;
use flui_testing::window_handler::{HandlerCall, RecordingWindowHandler};
use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{
    Allow, AtomEnum, BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, ButtonIndex, ConnectionExt as _,
    CreateWindowAux, EventMask, GrabMode, GrabStatus, InputFocus, MapState, ModMask, WindowClass,
};
use x11rb::rust_connection::RustConnection;

use crate::cases::{X11Fixture, atom, until};
use crate::x11_input::{Xtest, keycode, park_pointer};

pub(crate) const CASES: &[(&str, fn())] = &[
    (
        "the_x11_menu_grabs_and_is_dismissed_outside",
        the_x11_menu_grabs_and_is_dismissed_outside,
    ),
    (
        "an_x11_menu_a_key_opened_grabs",
        an_x11_menu_a_key_opened_grabs,
    ),
    (
        "an_x11_popup_no_press_opened_grabs_nothing",
        an_x11_popup_no_press_opened_grabs_nothing,
    ),
    (
        "an_x11_popup_stands_by_its_window",
        an_x11_popup_stands_by_its_window,
    ),
    (
        "an_x11_menu_refused_its_grab_is_dismissed",
        an_x11_menu_refused_its_grab_is_dismissed,
    ),
    (
        "a_newer_x11_menu_takes_the_grab_over",
        a_newer_x11_menu_takes_the_grab_over,
    ),
    (
        "an_x11_window_closes_its_popups_before_itself",
        an_x11_window_closes_its_popups_before_itself,
    ),
    (
        "a_press_on_the_shadow_of_an_x11_popup_falls_through",
        a_press_on_the_shadow_of_an_x11_popup_falls_through,
    ),
    (
        "a_press_under_an_x11_menu_ends_where_it_began",
        a_press_under_an_x11_menu_ends_where_it_began,
    ),
    (
        "an_x11_menu_opens_by_a_press_a_window_manager_held_back",
        an_x11_menu_opens_by_a_press_a_window_manager_held_back,
    ),
    (
        "an_x11_menu_refused_the_keyboard_keeps_no_pointer",
        an_x11_menu_refused_the_keyboard_keeps_no_pointer,
    ),
    (
        "an_older_x11_menu_has_the_grab_back",
        an_older_x11_menu_has_the_grab_back,
    ),
    (
        "the_focus_that_leaves_under_an_x11_menu_ends_the_keys",
        the_focus_that_leaves_under_an_x11_menu_ends_the_keys,
    ),
    (
        "a_press_on_the_title_bar_takes_an_x11_menu_away",
        a_press_on_the_title_bar_takes_an_x11_menu_away,
    ),
    (
        "the_press_that_closed_an_x11_menu_opens_the_next",
        the_press_that_closed_an_x11_menu_opens_the_next,
    ),
    (
        "the_hover_follows_a_press_across_an_x11_menu",
        the_hover_follows_a_press_across_an_x11_menu,
    ),
    (
        "a_drag_begun_under_an_x11_menu_drops",
        a_drag_begun_under_an_x11_menu_drops,
    ),
    (
        "an_os_drag_over_an_x11_popup_is_its_windows",
        an_os_drag_over_an_x11_popup_is_its_windows,
    ),
];

fn popup(raw: u64) -> PopupId {
    PopupId::from_wire(NonZeroU64::new(raw).expect("counted from one"))
}

/// A page of `size` at `at` of the window's content.
fn page(at: (f64, f64), size: (f64, f64)) -> PopupPage {
    let size = WindowExtent::try_new(Size::new(size.0, size.1)).expect("an extent");
    let anchor = Rect::from_ltrb(20.0, 30.0, 120.0, 54.0);
    PopupPage::new(size, anchor, PopupPlacement::new(PlacementSide::Below))
        .at(Point::new(at.0, at.1))
}

fn apply(fixture: &X11Fixture, command: PopupCommand) {
    (fixture.window)
        .admit_and_apply(WindowCommand::Popup(command))
        .expect("admitted");
    run_for(&fixture.platform, Duration::from_millis(40)).expect("the loop turns");
}

fn show(fixture: &X11Fixture, show: PopupShow) {
    apply(fixture, PopupCommand::Show(Box::new(show)));
}

/// What the handler heard of popups, in order.
fn of_popups(handler: &RecordingWindowHandler) -> Vec<HandlerCall> {
    let of_popups = |call: &HandlerCall| {
        matches!(
            call,
            HandlerCall::Popup(..) | HandlerCall::PopupSurfaceChanged(..) | HandlerCall::Closed
        )
    };
    handler.calls().into_iter().filter(of_popups).collect()
}

fn dismissed(id: u64, why: PopupDismissal) -> HandlerCall {
    HandlerCall::Popup(popup(id), PopupEvent::Dismissed(why))
}

fn released(id: u64) -> HandlerCall {
    HandlerCall::PopupSurfaceChanged(popup(id), PopupSurfaceChange::Release)
}

/// The surface the handler was last given for popup `id`.
fn surface(handler: &RecordingWindowHandler, id: u64) -> PopupSurface {
    let shown = |call| match call {
        HandlerCall::PopupSurfaceChanged(on, PopupSurfaceChange::Shown(surface))
            if on == popup(id) =>
        {
            Some(surface)
        }
        _ => None,
    };
    (handler.calls().into_iter().rev().find_map(shown)).expect("the popup has a surface")
}

fn xid(surface: &PopupSurface) -> u32 {
    let handle = surface
        .target
        .window_handle()
        .expect("a popup on the screen");
    match handle.as_raw() {
        RawWindowHandle::Xcb(handle) => handle.window.get(),
        other => panic!("an XCB handle, not {other:?}"),
    }
}

/// The X window `xid`, from the corner of the window's content: left, top, width and height.
fn place(fixture: &X11Fixture, xid: u32) -> (i16, i16, u16, u16) {
    let server = &fixture.server;
    let at = (server.translate_coordinates(xid, fixture.xid, 0, 0))
        .expect("request")
        .reply()
        .expect("the popup's place");
    let size = (server.get_geometry(xid).expect("request").reply()).expect("the popup's size");
    (at.dst_x, at.dst_y, size.width, size.height)
}

fn viewable(server: &RustConnection, xid: u32) -> bool {
    let attributes = server.get_window_attributes(xid).expect("request").reply();
    attributes.is_ok_and(|it| it.map_state == MapState::VIEWABLE)
}

/// What the pointer did: the popup it was on, whether it pressed or released, and where.
type Pointed = (Option<PopupId>, &'static str, Point<f64>);

fn pressed(handler: &RecordingWindowHandler) -> Vec<Pointed> {
    (handler.calls().into_iter())
        .filter_map(|call| match call {
            HandlerCall::Input(PlatformInput::Pointer(event)) => Some((None, event)),
            HandlerCall::PopupInput(id, PlatformInput::Pointer(event)) => Some((Some(id), event)),
            _ => None,
        })
        .filter_map(|(on, event)| match event {
            PointerEvent::Down(down) => Some((on, "down", down.sample.position.get())),
            PointerEvent::Up(up) => Some((on, "up", up.sample.position.get())),
            _ => None,
        })
        .collect()
}

/// The keys the window's own input heard pressed.
fn keys(handler: &RecordingWindowHandler) -> usize {
    let down = |call: &HandlerCall| {
        matches!(call, HandlerCall::Input(PlatformInput::Keyboard(key))
            if matches!(key.state, KeyState::Down(_)))
    };
    handler.calls().iter().filter(|call| down(call)).count()
}

/// The window, 400 by 300 with the focus, and the pointer away from it.
fn focused(title: &str) -> (X11Fixture, Rc<RecordingWindowHandler>) {
    park_pointer();
    let handler = RecordingWindowHandler::new();
    let mut fixture = X11Fixture::open_with(title, Rc::clone(&handler));
    (fixture.window)
        .admit_and_apply(WindowCommand::Activate)
        .expect("the window activates");
    fixture.settle();
    assert!(fixture.window.state().focus.is_focused());
    (fixture, handler)
}

/// The press of a click at `(30, 40)` of the window.
fn click(xtest: &Xtest<'_>, handler: &RecordingWindowHandler) -> PressId {
    handler.take_calls();
    xtest.move_to(30, 40);
    xtest.click(1);
    let press = |call| match call {
        HandlerCall::Input(PlatformInput::Pointer(PointerEvent::Down(down))) => down.press(),
        _ => None,
    };
    let press = handler.take_calls().into_iter().find_map(press);
    press.expect("the press of the click")
}

/// A menu goes past its window's edge as an override-redirect window of the menu type, transient
/// for the window. Opened by a click, it holds the pointer and the keyboard: what is pressed on it
/// is its input, in the coordinates of its page, a key is its window's, a press on its window
/// reaches that, and one past both takes the menu away with nothing else told, and lets go of the
/// pointer.
///
/// Red-check: open it with no grab.
/// ```diff linux
/// src/input/linux/x11/live/popups.rs
/// -press.map_or(Ok(()), |press| self.grab_for_popup(xid, press))
/// +let _ = press;
/// +Ok(())
/// ```
fn the_x11_menu_grabs_and_is_dismissed_outside() {
    let (fixture, handler) = focused("with a menu");
    let PopupArea::Screen(areas) = fixture.window.state().popup_area else {
        panic!("a window that knows where it is places its popups itself");
    };
    assert_eq!(areas.areas().len(), 1);
    let xtest = Xtest::new(&fixture);
    let press = click(&xtest, &handler);
    let menu = PopupShow::new(popup(7), page((300.0, 250.0), (180.0, 90.0))).opened_by(press);
    show(&fixture, menu);
    let on = surface(&handler, 7);
    let (xid, corner) = (xid(&on), on.corner);
    assert_eq!(
        (on.size, corner),
        (Size::new(180, 90), Point::new(0.0, 0.0))
    );
    assert_eq!(place(&fixture, xid), (300, 250, 180, 90));
    let server = &fixture.server;
    let attributes = (server.get_window_attributes(xid).expect("request").reply())
        .expect("the menu's attributes");
    assert!(attributes.override_redirect && attributes.map_state == MapState::VIEWABLE);
    let property = |property: u32, kind: AtomEnum| -> Vec<u32> {
        (server.get_property(false, xid, property, kind, 0, 4))
            .expect("request")
            .reply()
            .expect("the property")
            .value32()
            .map_or_default(Iterator::collect)
    };
    assert_eq!(
        property(atom(server, "_NET_WM_WINDOW_TYPE"), AtomEnum::ATOM),
        [atom(server, "_NET_WM_WINDOW_TYPE_POPUP_MENU")]
    );
    assert_eq!(
        property(AtomEnum::WM_TRANSIENT_FOR.into(), AtomEnum::WINDOW),
        [fixture.xid]
    );
    assert!(fixture.pointer_grabbed_elsewhere(), "the menu holds it");

    handler.take_calls();
    // Past the window's edge, on the menu.
    xtest.move_to(430, 320);
    xtest.click(1);
    xtest.tap(keycode::A);
    // The wheel turns past both, and the menu stays.
    xtest.move_to_root(1000, 900);
    xtest.click(5);
    xtest.move_to(50, 60);
    xtest.click(1);
    let on = Some(popup(7));
    assert_eq!(
        pressed(&handler),
        [
            (on, "down", Point::new(130.0, 70.0)),
            (on, "up", Point::new(130.0, 70.0)),
            (None, "down", Point::new(50.0, 60.0)),
            (None, "up", Point::new(50.0, 60.0)),
        ]
    );
    assert_eq!(keys(&handler), 1, "the window has the keys");
    assert!(fixture.window.state().focus.is_focused());
    assert_eq!(of_popups(&handler), []);

    handler.take_calls();
    xtest.move_to_root(1000, 900);
    xtest.click(1);
    assert_eq!(
        of_popups(&handler),
        [released(7), dismissed(7, PopupDismissal::PressOutside)]
    );
    assert_eq!(pressed(&handler), [], "the press is nobody's");
    assert!(!viewable(server, xid));
    assert!(!fixture.pointer_grabbed_elsewhere(), "let go of");
    xtest.tap(keycode::A);
    assert_eq!(keys(&handler), 1, "the window has the focus as before");
}

/// A key that opened a menu is a press as a click is: the menu holds the pointer paired with that
/// keyboard, and one past every window takes it away.
///
/// Red-check: give the key no press, or take its keyboard for a pointer.
/// ```diff linux
/// src/input/linux/x11/live/popups.rs
/// -let minted = || self.pointers.key_pressed();
/// +let minted = || None;
/// ```
/// ```diff linux
/// src/input/linux/x11/live/popups.rs
/// -xinput::DeviceType::MASTER_KEYBOARD => (paired.attachment, paired.deviceid),
/// +xinput::DeviceType::MASTER_KEYBOARD => (paired.deviceid, paired.attachment),
/// ```
fn an_x11_menu_a_key_opened_grabs() {
    let (fixture, handler) = focused("with a menu of the keyboard");
    let xtest = Xtest::new(&fixture);
    handler.take_calls();
    xtest.tap(keycode::A);
    let of_the_key: Vec<_> = (handler.take_calls().into_iter())
        .filter_map(|call| match call {
            HandlerCall::Input(PlatformInput::Keyboard(key)) => Some(key.press()),
            _ => None,
        })
        .collect();
    let [Some(down), Some(up)] = of_the_key[..] else {
        panic!("a key names its press: {of_the_key:?}");
    };
    assert_eq!(down, up, "one press, down and up");
    let menu = PopupShow::new(popup(7), page((300.0, 250.0), (180.0, 90.0))).opened_by(up);
    show(&fixture, menu);
    let xid = xid(&surface(&handler, 7));
    assert!(viewable(&fixture.server, xid));
    assert!(fixture.pointer_grabbed_elsewhere(), "the menu holds it");
    handler.take_calls();
    xtest.tap(keycode::A);
    assert_eq!(keys(&handler), 1, "the window has the keys");
    xtest.move_to_root(1000, 900);
    xtest.click(1);
    assert_eq!(
        of_popups(&handler),
        [released(7), dismissed(7, PopupDismissal::PressOutside)]
    );
    assert!(!fixture.pointer_grabbed_elsewhere(), "let go of");
}

/// Red-check: grab at the server's time when no press is named.
/// ```diff linux
/// src/input/linux/x11/live/popups.rs
/// -press.map_or(Ok(()), |press| self.grab_for_popup(xid, press))
/// +self.grab_for_popup(xid, press.unwrap_or(ServerPress { time: x11rb::CURRENT_TIME, master: XiMaster(2) }))
/// ```
fn an_x11_popup_no_press_opened_grabs_nothing() {
    let (fixture, handler) = focused("with a popup");
    handler.take_calls();
    show(
        &fixture,
        PopupShow::new(popup(1), page((420.0, 10.0), (100.0, 60.0))),
    );
    let xid = xid(&surface(&handler, 1));
    assert!(viewable(&fixture.server, xid));
    assert!(!fixture.pointer_grabbed_elsewhere());
    let xtest = Xtest::new(&fixture);
    xtest.move_to(425, 15);
    xtest.click(1);
    let on = Some(popup(1));
    let at = Point::new(5.0, 5.0);
    assert_eq!(pressed(&handler), [(on, "down", at), (on, "up", at)]);
    xtest.move_to_root(1000, 900);
    xtest.click(1);
    assert!(viewable(&fixture.server, xid), "it heard of no press");
    apply(&fixture, PopupCommand::Close(popup(1)));
    assert!(!viewable(&fixture.server, xid));
    assert_eq!(of_popups(&handler).last(), Some(&released(1)));
}

/// Waits until `window`, whose last holder let go, is gone from the server. The host destroys it on
/// a connection of its own, which the server need not serve before a question of the test's.
fn until_destroyed(server: &RustConnection, window: u32) {
    until("the window let go to be destroyed", || {
        (server.get_geometry(window).expect("request"))
            .reply()
            .is_err()
    });
}

/// A popup goes with its window's content, takes another size where it is, and leaves the screen
/// with its window, which reports it. One with no place, or past the server's numbers, is refused.
///
/// Red-check: place it at its opening alone, or let it outlive a hidden window.
/// ```diff linux
/// src/window/linux/x11/window/popups.rs
/// -        popup.window.place(place, position.page);
/// +let _ = place;
/// ```
/// ```diff linux
/// src/window/popups.rs
///  take_unasked(host, failure);
///  } else {
/// -    leave(host, failure);
/// @@
/// -leave(host, failure);
///  if !host.is_closed() {
/// ```
fn an_x11_popup_stands_by_its_window() {
    let (mut fixture, handler) = focused("that moves");
    let first = PopupShow::new(popup(1), page((420.0, 10.0), (100.0, 60.0)));
    show(&fixture, first.clone());
    let on = surface(&handler, 1);
    let native = xid(&on);
    assert_eq!(place(&fixture, native), (420, 10, 100, 60));

    let origin = Xtest::new(&fixture).origin();
    let state = fixture.window.state();
    let at = state.outer.position().expect("a window on a display");
    let moved = Point::new(at.at().x + 40.0, at.at().y + 25.0);
    let to = flui_platform::WindowPosition::try_new(at.display(), moved).expect("a position");
    (fixture.window)
        .admit_and_apply(WindowCommand::SetPosition(to))
        .expect("moved");
    fixture.settle();
    assert_ne!(Xtest::new(&fixture).origin(), origin, "it moved");
    assert_eq!(place(&fixture, native), (420, 10, 100, 60), "with it");

    let mut larger = first.generation(PopupGeneration::FIRST.next());
    larger.page = page((410.0, 5.0), (150.0, 80.0));
    show(&fixture, larger);
    let resized = surface(&handler, 1);
    assert_eq!((xid(&resized), resized.size), (native, Size::new(150, 80)));
    assert_eq!(place(&fixture, native), (410, 5, 150, 80));

    handler.take_calls();
    show(
        &fixture,
        PopupShow::new(popup(2), page((1.0e9, 0.0), (10.0, 10.0))),
    );
    assert_eq!(of_popups(&handler), [dismissed(2, PopupDismissal::System)]);

    handler.take_calls();
    (fixture.window)
        .admit_and_apply(WindowCommand::Hide)
        .expect("hidden");
    fixture.settle();
    assert_eq!(
        of_popups(&handler),
        [released(1), dismissed(1, PopupDismissal::WindowChanged)]
    );
    assert!(!viewable(&fixture.server, native));
    assert!(on.target.window_handle().is_err(), "it is gone");
    drop((on, resized));
    until_destroyed(&fixture.server, native);
    // One asked for while the window is away is reported, and never shown.
    handler.take_calls();
    show(
        &fixture,
        PopupShow::new(popup(3), page((0.0, 0.0), (10.0, 10.0))),
    );
    assert_eq!(
        of_popups(&handler),
        [dismissed(3, PopupDismissal::WindowChanged)]
    );
}

/// The pointer is another client's: the menu goes again rather than stand with nothing to take it
/// away.
///
/// Red-check: keep a popup whose grab failed.
/// ```diff linux
/// src/window/linux/x11/window/popups.rs
/// -let stays = self.input.popup_opened(heard, show.opened_by).is_ok();
/// +let _ = self.input.popup_opened(heard, show.opened_by);
/// +let stays = true;
/// ```
fn an_x11_menu_refused_its_grab_is_dismissed() {
    let (fixture, handler) = focused("beside a grab");
    let xtest = Xtest::new(&fixture);
    let press = click(&xtest, &handler);
    let (other, _) = RustConnection::connect(None).expect("the X server answers");
    let grabbed = other
        .grab_pointer(
            false,
            fixture.root(),
            EventMask::NO_EVENT,
            GrabMode::ASYNC,
            GrabMode::ASYNC,
            x11rb::NONE,
            x11rb::NONE,
            x11rb::CURRENT_TIME,
        )
        .expect("request")
        .reply()
        .expect("the grab's answer");
    assert_eq!(grabbed.status, GrabStatus::SUCCESS);
    let menu = PopupShow::new(popup(1), page((300.0, 250.0), (180.0, 90.0))).opened_by(press);
    show(&fixture, menu);
    assert_eq!(of_popups(&handler), [dismissed(1, PopupDismissal::System)]);
}

/// Red-check: let go of the grab as any popup closes, or leave it with the older.
/// ```diff linux
/// src/input/linux/x11/live/popups.rs
/// -(!taken_over).then_some(gone)
/// +if taken_over {
/// +    state.popup_grabs.clear();
/// +}
/// +Some(gone)
/// ```
/// ```diff linux
/// src/input/linux/x11/live/popups.rs
/// -press.map_or(Ok(()), |press| self.grab_for_popup(xid, press))
/// +press
/// +    .filter(|_| self.with_state(|state| state.popup_grabs.is_empty()))
/// +    .map_or(Ok(()), |press| self.grab_for_popup(xid, press))
/// ```
fn a_newer_x11_menu_takes_the_grab_over() {
    let (fixture, handler) = focused("with two menus");
    let xtest = Xtest::new(&fixture);
    let press = click(&xtest, &handler);
    let menu =
        |id, top| PopupShow::new(popup(id), page((420.0, top), (100.0, 60.0))).opened_by(press);
    show(&fixture, menu(1, 0.0));
    show(&fixture, menu(2, 100.0));
    apply(&fixture, PopupCommand::Close(popup(1)));
    assert!(fixture.pointer_grabbed_elsewhere(), "the newer holds it");
    handler.take_calls();
    xtest.move_to_root(1000, 900);
    xtest.click(1);
    assert_eq!(
        of_popups(&handler),
        [released(2), dismissed(2, PopupDismissal::PressOutside)]
    );
    assert!(!fixture.pointer_grabbed_elsewhere());
}

/// Red-check: let the popups go with the window's handler.
/// ```diff linux
/// src/window/linux/x11/window.rs
///  // Before the window they belong to.
/// -self.take_popups(&mut failure);
/// @@
///  let mut failure = FirstPanic::new();
/// -self.take_popups(&mut failure);
///  failure.contain(|| self.input.window_closed(self.window_ref()));
/// ```
fn an_x11_window_closes_its_popups_before_itself() {
    let (mut fixture, handler) = focused("that closes");
    for id in [1, 2] {
        let at = (420.0, 100.0 * f64::from(u32::try_from(id).expect("small")));
        show(&fixture, PopupShow::new(popup(id), page(at, (100.0, 60.0))));
    }
    let kept = surface(&handler, 1);
    let native = xid(&kept);
    handler.take_calls();
    (fixture.window)
        .admit_and_apply(WindowCommand::Close)
        .expect("closed");
    fixture.settle();
    assert_eq!(
        of_popups(&handler),
        [released(2), released(1), HandlerCall::Closed]
    );
    // A renderer that did not let go in time presents on a window that is still there.
    assert!(!viewable(&fixture.server, native));
    let size = |xid| {
        let geometry = fixture.server.get_geometry(xid).expect("request").reply();
        geometry.map(|it| it.width)
    };
    assert_eq!(size(native).ok(), Some(100));
    drop(Arc::clone(&kept.target));
    drop(kept);
    until_destroyed(&fixture.server, native);
}

/// Under a compositing manager a popup has room for its shadow, which is seen through and takes no
/// press. It goes as that manager does.
///
/// Red-check: leave out the input region, or the room for the shadow from its place, or keep the popup
/// as the manager goes.
/// ```diff linux
/// src/window/linux/x11/window/popups.rs
/// -native.take_input_on(page);
/// ```
/// ```diff linux
/// src/window/popups.rs
/// -let corner = f64::from(origin) + snap(scale.to_device(at)) - f64::from(shadow);
/// +let corner = f64::from(origin) + snap(scale.to_device(at));
/// ```
/// ```diff linux
/// src/window/popups.rs
/// -        .map(|shown_popup| {
/// -            (
/// -                shown_popup.id,
/// -                shown_popup.native.clone(),
/// -                room != Some(shown_popup.shadow),
/// -            )
/// -        })
/// +.map(|shown_popup| (shown_popup.id, shown_popup.native.clone(), false))
/// ```
fn a_press_on_the_shadow_of_an_x11_popup_falls_through() {
    let (server, _) = RustConnection::connect(None).expect("the X server answers");
    let owner = server.generate_id().expect("an id");
    server
        .create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            owner,
            server.setup().roots[0].root,
            -10,
            -10,
            1,
            1,
            0,
            WindowClass::INPUT_OUTPUT,
            x11rb::COPY_FROM_PARENT,
            &CreateWindowAux::new(),
        )
        .expect("request");
    let selection = atom(&server, "_NET_WM_CM_S0");
    server
        .set_selection_owner(owner, selection, x11rb::CURRENT_TIME)
        .expect("request")
        .check()
        .expect("the selection is taken");
    let (fixture, handler) = focused("under a compositing manager");
    show(
        &fixture,
        PopupShow::new(popup(1), page((100.0, 100.0), (120.0, 80.0))),
    );
    let on = surface(&handler, 1);
    assert_eq!(
        (on.size, on.corner),
        (Size::new(184, 144), Point::new(32.0, 32.0))
    );
    let native = xid(&on);
    assert_eq!(place(&fixture, native), (68, 68, 184, 144));
    let geometry = fixture
        .server
        .get_geometry(native)
        .expect("request")
        .reply();
    assert_eq!(geometry.expect("the popup").depth, 32);
    let xtest = Xtest::new(&fixture);
    handler.take_calls();
    xtest.move_to(90, 90);
    xtest.click(1);
    xtest.move_to(101, 102);
    xtest.send(BUTTON_PRESS_EVENT, 1, (0, 0));
    // A press on the page stays its own past the page.
    xtest.move_to(90, 90);
    xtest.send(BUTTON_RELEASE_EVENT, 1, (0, 0));
    let on = Some(popup(1));
    assert_eq!(
        pressed(&handler),
        [
            (None, "down", Point::new(90.0, 90.0)),
            (None, "up", Point::new(90.0, 90.0)),
            (on, "down", Point::new(1.0, 2.0)),
            (on, "up", Point::new(-10.0, -10.0)),
        ]
    );
    assert_eq!(of_popups(&handler), []);

    // The compositing manager goes: nothing blends the room for the shadow any more.
    let gone = server.set_selection_owner(x11rb::NONE, selection, x11rb::CURRENT_TIME);
    gone.expect("request").check().expect("given up");
    run_for(&fixture.platform, Duration::from_millis(100)).expect("the loop turns");
    assert_eq!(
        of_popups(&handler),
        [released(1), dismissed(1, PopupDismissal::System)]
    );
}

/// The menu the click at `(30, 40)` opened, as popup 7, past the edge of the window.
fn open_menu(fixture: &X11Fixture, xtest: &Xtest<'_>, handler: &RecordingWindowHandler) {
    let press = click(xtest, handler);
    let menu = PopupShow::new(popup(7), page((420.0, 10.0), (100.0, 60.0))).opened_by(press);
    show(fixture, menu);
    assert!(fixture.pointer_grabbed_elsewhere(), "the menu holds it");
    handler.take_calls();
}

/// Under a menu the server starts no grab of its own for a press, so the host keeps each to the
/// surface it was made on, as it is elsewhere: the release is that surface's wherever the pointer
/// went, and one still down as the menu goes keeps the pointer until it is up.
///
/// Red-check: deliver each event where the server reports it, or let go of the pointer with the
/// menu.
/// ```diff linux
/// src/input/linux/x11/live/popups.rs
/// -let Some(held) = held.filter(|held| held.xid != xid && self.is_held(held, &event)) else {
/// +let Some(held) = held.filter(|_| false) else {
/// ```
/// ```diff linux
/// src/input/linux/x11/live/popups.rs
/// -let kept = pressed.is_some_and(|(xid, press)| self.hold_press(xid, gone, press));
/// +let kept = false;
/// ```
fn a_press_under_an_x11_menu_ends_where_it_began() {
    let (fixture, handler) = focused("dragged under a menu");
    let xtest = Xtest::new(&fixture);
    let origin = xtest.origin();
    open_menu(&fixture, &xtest, &handler);
    let past = Point::new(1000.0 - f64::from(origin.0), 900.0 - f64::from(origin.1));
    let on = Some(popup(7));

    xtest.move_to(50, 60);
    xtest.send(BUTTON_PRESS_EVENT, 1, (0, 0));
    xtest.move_to(430, 30);
    xtest.move_to_root(1000, 900);
    xtest.send(BUTTON_RELEASE_EVENT, 1, (0, 0));
    assert_eq!(
        pressed(&handler),
        [(None, "down", Point::new(50.0, 60.0)), (None, "up", past)]
    );
    handler.take_calls();
    xtest.move_to(430, 30);
    xtest.send(BUTTON_PRESS_EVENT, 1, (0, 0));
    xtest.move_to(50, 60);
    xtest.send(BUTTON_RELEASE_EVENT, 1, (0, 0));
    assert_eq!(
        pressed(&handler),
        [
            (on, "down", Point::new(10.0, 20.0)),
            (on, "up", Point::new(-370.0, 50.0)),
        ]
    );
    assert_eq!(of_popups(&handler), []);

    handler.take_calls();
    xtest.send(BUTTON_PRESS_EVENT, 1, (0, 0));
    apply(&fixture, PopupCommand::Close(popup(7)));
    xtest.move_to_root(1000, 900);
    xtest.send(BUTTON_RELEASE_EVENT, 1, (0, 0));
    assert_eq!(
        pressed(&handler),
        [(None, "down", Point::new(50.0, 60.0)), (None, "up", past)]
    );
    assert!(!fixture.pointer_grabbed_elsewhere(), "let go of at the end");
}

/// A window manager that focuses a window by its click holds the press back and lets it through
/// later. The server grabs for the window at the time of the press all the same, so that time opens
/// the menu.
///
/// Red-check: take the press for older than the grab, as a time before it is.
/// ```diff linux
/// src/input/linux/x11/live/popups.rs
/// -time: press.time,
/// +time: press.time.wrapping_sub(1000),
/// ```
fn an_x11_menu_opens_by_a_press_a_window_manager_held_back() {
    let (fixture, handler) = focused("clicked to focus");
    let (other, _) = RustConnection::connect(None).expect("the X server answers");
    other
        .grab_button(
            true,
            fixture.root(),
            EventMask::BUTTON_PRESS,
            GrabMode::SYNC,
            GrabMode::ASYNC,
            x11rb::NONE,
            x11rb::NONE,
            ButtonIndex::M1,
            ModMask::ANY,
        )
        .expect("request")
        .check()
        .expect("the button is the other client's first");
    let xtest = Xtest::new(&fixture);
    handler.take_calls();
    xtest.move_to(30, 40);
    xtest.send(BUTTON_PRESS_EVENT, 1, (0, 0));
    assert_eq!(pressed(&handler), [], "held back");
    other
        .allow_events(Allow::REPLAY_POINTER, x11rb::CURRENT_TIME)
        .expect("request")
        .check()
        .expect("let through");
    run_for(&fixture.platform, Duration::from_millis(40)).expect("the loop turns");
    let press = |call| match call {
        HandlerCall::Input(PlatformInput::Pointer(PointerEvent::Down(down))) => down.press(),
        _ => None,
    };
    let press = handler.take_calls().into_iter().find_map(press);
    let menu = PopupShow::new(popup(1), page((420.0, 10.0), (100.0, 60.0)))
        .opened_by(press.expect("the press"));
    show(&fixture, menu);
    assert!(matches!(
        of_popups(&handler)[..],
        [HandlerCall::PopupSurfaceChanged(
            _,
            PopupSurfaceChange::Shown(_)
        )]
    ));
    xtest.send(BUTTON_RELEASE_EVENT, 1, (0, 0));
}

/// The keyboard is another client's, and the pointer the menu got first is let go of again: by the
/// host, and by the server as the menu's window goes.
fn an_x11_menu_refused_the_keyboard_keeps_no_pointer() {
    let (fixture, handler) = focused("beside a keyboard grab");
    let xtest = Xtest::new(&fixture);
    let press = click(&xtest, &handler);
    let (other, _) = RustConnection::connect(None).expect("the X server answers");
    let (mode, now) = (GrabMode::ASYNC, x11rb::CURRENT_TIME);
    let grabbed = other
        .grab_keyboard(false, fixture.root(), now, mode, mode)
        .expect("request")
        .reply()
        .expect("the grab's answer");
    assert_eq!(grabbed.status, GrabStatus::SUCCESS);
    let menu = PopupShow::new(popup(1), page((420.0, 10.0), (100.0, 60.0))).opened_by(press);
    show(&fixture, menu);
    assert_eq!(of_popups(&handler), [dismissed(1, PopupDismissal::System)]);
    assert!(!fixture.pointer_grabbed_elsewhere());
}

/// Red-check: let go of the grab as the newer menu goes.
/// ```diff linux
/// src/input/linux/x11/live/popups.rs
/// -self.give_back(held);
/// +self.ungrab(held.pointer);
/// +self.ungrab(held.keyboard);
/// ```
fn an_older_x11_menu_has_the_grab_back() {
    let (fixture, handler) = focused("with a menu over a menu");
    let xtest = Xtest::new(&fixture);
    open_menu(&fixture, &xtest, &handler);
    let press = click(&xtest, &handler);
    let newer = PopupShow::new(popup(8), page((420.0, 100.0), (100.0, 60.0))).opened_by(press);
    show(&fixture, newer);
    apply(&fixture, PopupCommand::Close(popup(8)));
    assert!(fixture.pointer_grabbed_elsewhere(), "the older has it");
    let confine = WindowCommand::SetCursorGrab(CursorGrab::Confined);
    let confined = fixture.window.admit_and_apply(confine);
    assert!(confined.is_err(), "a menu holds the pointer");
    handler.take_calls();
    xtest.move_to_root(1000, 900);
    xtest.click(1);
    assert_eq!(
        of_popups(&handler),
        [released(7), dismissed(7, PopupDismissal::PressOutside)]
    );
    assert!(!fixture.pointer_grabbed_elsewhere());
}

/// Another client takes the focus while the menu has the keyboard: the key held then ends, as it
/// does with no menu.
///
/// Red-check: follow the focus only where no grab is on.
/// ```diff linux
/// src/input/linux/x11/live.rs
/// -if matches!(focus.mode, NotifyMode::NORMAL | NotifyMode::WHILE_GRABBED) {
/// +if focus.mode == NotifyMode::NORMAL {
/// ```
fn the_focus_that_leaves_under_an_x11_menu_ends_the_keys() {
    let (fixture, handler) = focused("that loses the focus");
    let xtest = Xtest::new(&fixture);
    open_menu(&fixture, &xtest, &handler);
    xtest.key(keycode::A, true);
    assert_eq!(keys(&handler), 1);
    handler.take_calls();
    (fixture.server)
        .set_input_focus(InputFocus::NONE, fixture.root(), x11rb::CURRENT_TIME)
        .expect("request")
        .check()
        .expect("the focus moves");
    run_for(&fixture.platform, Duration::from_millis(40)).expect("the loop turns");
    let up = |call: &HandlerCall| matches!(call, HandlerCall::Input(PlatformInput::Keyboard(key)) if key.state == KeyState::Up);
    assert_eq!(handler.calls().iter().filter(|call| up(call)).count(), 1);
    xtest.key(keycode::A, false);
}

/// A press on the title bar the application draws takes the menu away and moves nothing.
///
/// Red-check: let the chrome take the press before the menu.
/// ```diff linux
/// src/window/linux/x11/window.rs
/// -_ if self.input.dismiss_menu() => {
/// +_ if false => {
/// ```
fn a_press_on_the_title_bar_takes_an_x11_menu_away() {
    park_pointer();
    let handler = RecordingWindowHandler::new();
    let size = WindowExtent::try_new(Size::new(400.0, 300.0)).expect("an extent");
    let mut fixture = X11Fixture::open_with_options(
        WindowOptions::default()
            .size(size)
            .frame(WindowFrame::AppTitleBar(AppTitleBar::new())),
        Rc::clone(&handler) as Rc<dyn flui_platform::WindowHandler>,
    );
    let bar = InputRegion::new(
        InputRegionKind::WindowMove,
        Rect::from_ltrb(0.0, 0.0, 400.0, 32.0),
    );
    (fixture.window)
        .set_input_regions(&[bar])
        .expect("the X11 host takes chrome regions");
    fixture.settle();
    let xtest = Xtest::new(&fixture);
    open_menu(&fixture, &xtest, &handler);
    let origin = xtest.origin();
    xtest.move_to(100, 10);
    xtest.send(BUTTON_PRESS_EVENT, 1, (0, 0));
    xtest.move_to_root(1000, 900);
    xtest.send(BUTTON_RELEASE_EVENT, 1, (0, 0));
    xtest.move_to(150, 60);
    assert_eq!(
        of_popups(&handler),
        [released(7), dismissed(7, PopupDismissal::PressOutside)]
    );
    assert_eq!(pressed(&handler), []);
    fixture.settle();
    assert_eq!(Xtest::new(&fixture).origin(), origin, "no move began");
}

/// The press that closes a menu as it lands may open the next as its click ends: the pointer goes
/// from the first menu to the window for the rest of the press, and to the second, at the time of
/// that press.
///
/// Red-check: give the pointer back at the server's time, or let go of it with the first menu.
/// ```diff linux
/// src/input/linux/x11/live/popups.rs
/// -let time = later(menu.time, press);
/// +let time = x11rb::CURRENT_TIME;
/// ```
/// ```diff linux
/// src/input/linux/x11/live/popups.rs
/// -let kept = pressed.is_some_and(|(xid, press)| self.hold_press(xid, gone, press));
/// +let kept = false;
/// ```
fn the_press_that_closed_an_x11_menu_opens_the_next() {
    let (fixture, handler) = focused("with one menu after another");
    let xtest = Xtest::new(&fixture);
    open_menu(&fixture, &xtest, &handler);
    xtest.move_to(50, 60);
    xtest.send(BUTTON_PRESS_EVENT, 1, (0, 0));
    let press = |call| match call {
        HandlerCall::Input(PlatformInput::Pointer(PointerEvent::Down(down))) => down.press(),
        _ => None,
    };
    let press = handler.calls().into_iter().find_map(press);
    apply(&fixture, PopupCommand::Close(popup(7)));
    assert!(
        fixture.pointer_grabbed_elsewhere(),
        "the window holds it for the press"
    );
    xtest.send(BUTTON_RELEASE_EVENT, 1, (0, 0));
    handler.take_calls();
    let next = PopupShow::new(popup(8), page((420.0, 100.0), (100.0, 60.0)))
        .opened_by(press.expect("the press"));
    show(&fixture, next);
    assert!(viewable(&fixture.server, xid(&surface(&handler, 8))));
    assert!(fixture.pointer_grabbed_elsewhere(), "the second holds it");
}

/// The window's hover follows a press that crossed from the menu to it, or the other way round.
///
/// Red-check: leave out the crossings held back while the button was down.
/// ```diff linux
/// src/input/linux/x11/live.rs
/// -if xid != window && ended {
/// +if false {
/// ```
fn the_hover_follows_a_press_across_an_x11_menu() {
    let (fixture, handler) = focused("hovered past a menu");
    let xtest = Xtest::new(&fixture);
    let press = click(&xtest, &handler);
    let menu = PopupShow::new(popup(7), page((100.0, 100.0), (100.0, 60.0))).opened_by(press);
    show(&fixture, menu);
    xtest.move_to(110, 110);
    let drag_to = |x, y| {
        handler.take_calls();
        xtest.send(BUTTON_PRESS_EVENT, 1, (0, 0));
        xtest.move_to(x, y);
        xtest.send(BUTTON_RELEASE_EVENT, 1, (0, 0));
        let crossed = |call| match call {
            HandlerCall::Input(PlatformInput::Pointer(event)) => Some((None, event)),
            HandlerCall::PopupInput(id, PlatformInput::Pointer(event)) => Some((Some(id), event)),
            _ => None,
        };
        let crossed = handler.calls().into_iter().filter_map(crossed);
        crossed
            .filter_map(|(on, event)| match event {
                PointerEvent::Enter(_) => Some((on, "enter")),
                PointerEvent::Leave(_) => Some((on, "leave")),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let on = Some(popup(7));
    let crossed = drag_to(50, 60);
    assert_eq!(crossed.last(), Some(&(None, "enter")), "{crossed:?}");
    assert!(crossed.contains(&(on, "leave")), "{crossed:?}");
    run_for(&fixture.platform, Duration::from_millis(40)).expect("the loop turns");
    assert!(fixture.window.state().hovered);
    let crossed = drag_to(110, 110);
    assert_eq!(crossed.last(), Some(&(on, "enter")), "{crossed:?}");
    assert!(crossed.contains(&(None, "leave")), "{crossed:?}");
    run_for(&fixture.platform, Duration::from_millis(40)).expect("the loop turns");
    assert!(!fixture.window.state().hovered);
}

/// An OS drag begun on the page of a menu follows the pointer past every window to its release, and
/// the menu goes, as a compositor takes it away on Wayland.
///
/// Red-check: leave the pointer with the menu, or hear the drag's pointer on its window alone.
/// ```diff linux
/// src/input/linux/x11/live.rs
/// -self.give_to_drag(window);
/// ```
/// ```diff linux
/// src/input/linux/x11/live/popups.rs
/// -state.window_under(held.xid) == window && state.is_held(held, &held.press)
/// +held.xid == window && state.is_held(held, &held.press)
/// ```
fn a_drag_begun_under_an_x11_menu_drops() {
    let (fixture, handler) = focused("dragged from a menu");
    let xtest = Xtest::new(&fixture);
    open_menu(&fixture, &xtest, &handler);
    xtest.move_to(430, 30);
    xtest.send(BUTTON_PRESS_EVENT, 1, (0, 0));
    let ended = Rc::new(RefCell::new(None));
    start_drag(&fixture, &ended);
    handler.take_calls();
    xtest.move_to_root(1000, 900);
    assert_eq!(
        of_popups(&handler),
        [released(7), dismissed(7, PopupDismissal::System)]
    );
    assert!(ended.borrow().is_none(), "the button is down");
    assert!(fixture.pointer_grabbed_elsewhere(), "for the drag");
    xtest.send(BUTTON_RELEASE_EVENT, 1, (0, 0));
    run_for(&fixture.platform, Duration::from_millis(100)).expect("the loop turns");
    assert!(ended.borrow().is_some(), "it heard the release");
    assert!(!fixture.pointer_grabbed_elsewhere());
    handler.take_calls();
    xtest.move_to(50, 60);
    xtest.click(1);
    let at = Point::new(50.0, 60.0);
    assert_eq!(pressed(&handler), [(None, "down", at), (None, "up", at)]);
}

/// A drag session of the window's own, whose end `ended` hears.
fn start_drag(fixture: &X11Fixture, ended: &Rc<RefCell<Option<OsDragEnd>>>) {
    let end = Rc::clone(ended);
    let key = DragSessionKey::new(
        ProcessNonce::from_raw(NonZeroU64::MIN),
        UiRuntimeId::new(1),
        IdMint::<DragSessionId>::new().next().expect("fresh mint"),
    );
    let text = RepresentationDescriptor {
        format: TransferFormat::Text,
        declared_len: None,
    };
    let terms = OsDragTerms::try_new(key, vec![text], TransferActions::COPY);
    (fixture.window.drag_source().expect("a drag source"))
        .start(OsDragRequest::new(
            terms.expect("one text representation under COPY"),
            None,
            Box::new(|_| Ok(TransferPayload::Text("dragged".to_owned()))),
            Box::new(move |outcome| *end.borrow_mut() = Some(outcome)),
        ))
        .expect("the session starts");
}

/// An OS drag over a popup is told to its window, at the point of the window's content the pointer
/// is past the edge of; one over a popup that goes leaves the window.
///
/// Red-check: leave out the call of `LoopDrag::popup_opened`, or of `popup_closed`.
/// ```diff linux
/// src/window/linux/x11/window/popups.rs
/// -self.drag.popup_opened(native.xid.get(), self.window_ref());
/// ```
/// ```diff linux
/// src/window/linux/x11/window/popups.rs
/// -failure.contain(|| self.drag.popup_closed(popup.window.xid.get()));
/// ```
fn an_os_drag_over_an_x11_popup_is_its_windows() {
    let (fixture, handler) = focused("dragged over a popup");
    let xtest = Xtest::new(&fixture);
    xtest.move_to(30, 40);
    xtest.send(BUTTON_PRESS_EVENT, 1, (0, 0));
    let ended = Rc::new(RefCell::new(None));
    start_drag(&fixture, &ended);
    // A place the pointer rests over opens one: no press did.
    show(
        &fixture,
        PopupShow::new(popup(7), page((300.0, 250.0), (180.0, 90.0))),
    );
    let drags = || {
        let drag = |call| match call {
            HandlerCall::Input(PlatformInput::DragDrop(event)) => Some(event),
            _ => None,
        };
        (handler.take_calls().into_iter().filter_map(drag)).collect::<Vec<_>>()
    };
    drags();
    xtest.move_to(430, 320);
    run_for(&fixture.platform, Duration::from_millis(40)).expect("the loop turns");
    let over = drags();
    assert!(
        matches!(
            over.last(),
            Some(
                DragDropEvent::Entered { position: Some(at), .. }
                | DragDropEvent::Moved { position: at, .. }
            ) if *at == Point::new(430.0, 320.0)
        ),
        "{over:?}"
    );
    let entered = over.iter().find_map(|event| match event {
        DragDropEvent::Entered { offer, .. } => Some(offer.id()),
        _ => None,
    });
    let accept = DropFeedback {
        accept: Some(TransferActions::COPY),
    };
    let transfer = flui_native::testing::data_transfer(&fixture.platform);
    transfer.update_drop_feedback(entered.expect("the drag entered"), accept);
    // The source hears it as the pointer moves, and lets go where the popup was with no move after.
    xtest.move_to(431, 320);
    run_for(&fixture.platform, Duration::from_millis(40)).expect("the loop turns");
    drags();
    apply(&fixture, PopupCommand::Close(popup(7)));
    let gone = drags();
    assert!(
        matches!(gone[..], [DragDropEvent::Exited { .. }]),
        "{gone:?}"
    );
    xtest.send(BUTTON_RELEASE_EVENT, 1, (0, 0));
    run_for(&fixture.platform, Duration::from_millis(100)).expect("the loop turns");
    assert_eq!(*ended.borrow(), Some(OsDragEnd::Cancelled));
}
