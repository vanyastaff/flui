//! The Win32 host's popups on the real window system (ADR-0536): where the system has a menu, what
//! the messages of its window reach, and what takes it away.
//!
//! The messages are sent as the system sends them, so the cases run on the test run's own desktop,
//! where no pointer moves.

#![cfg(target_os = "windows")]
#![expect(
    unsafe_code,
    reason = "native Win32 calls against the real window system"
)]

use crate::hold::hold_for;
use std::num::NonZeroU64;
use std::time::{Duration, Instant};

use flui_foundation::PopupId;
use flui_foundation::geometry::{Point, Rect, Size};
use flui_native::{Platform as _, WindowsPlatform};
use flui_platform::input::pointer::PointerEvent;
use flui_platform::popup::{
    PlacementSide, PopupArea, PopupCommand, PopupDismissal, PopupEvent, PopupPage, PopupPlacement,
    PopupShow, PopupSurface, PopupSurfaceChange,
};
use flui_platform::{PlatformInput, WindowCommand, WindowExtent, WindowOptions, WindowPosition};
use flui_testing::window_commands::AdmitAndApply as _;
use flui_testing::window_handler::HandlerCall;
use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, DispatchMessageW, GW_OWNER, GWL_EXSTYLE, GetWindow, GetWindowLongPtrW,
    GetWindowRect, HTCLIENT, HTNOWHERE, HTTRANSPARENT, IsWindow, IsWindowVisible, MA_NOACTIVATE,
    MSG, PM_REMOVE, PeekMessageW, SendMessageW, TranslateMessage, WA_INACTIVE, WM_ACTIVATE,
    WM_ACTIVATEAPP, WM_CANCELMODE, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEWHEEL,
    WM_NCHITTEST, WM_NCLBUTTONDOWN, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
};

use crate::Opened;

#[test]
fn win32_popups() {
    crate::run_table(
        "the popups of a Win32 window",
        &[
            (
                "a_win32_menu_goes_past_the_edge",
                a_win32_menu_goes_past_the_edge,
            ),
            (
                "a_press_on_a_win32_menu_is_its_input",
                a_press_on_a_win32_menu_is_its_input,
            ),
            (
                "a_press_outside_takes_a_win32_menu_away",
                a_press_outside_takes_a_win32_menu_away,
            ),
            (
                "a_win32_menu_goes_before_it_is_shown",
                a_win32_menu_goes_before_it_is_shown,
            ),
            (
                "a_press_on_another_windows_frame_takes_a_win32_menu_away",
                a_press_on_another_windows_frame_takes_a_win32_menu_away,
            ),
            (
                "a_press_held_on_a_win32_menu_ends_with_it",
                a_press_held_on_a_win32_menu_ends_with_it,
            ),
            (
                "a_wheel_turn_on_a_win32_menu_is_its_input",
                a_wheel_turn_on_a_win32_menu_is_its_input,
            ),
            (
                "a_win32_menu_moves_and_hides_with_its_window",
                a_win32_menu_moves_and_hides_with_its_window,
            ),
            (
                "a_win32_menu_the_system_destroyed_is_dismissed",
                a_win32_menu_the_system_destroyed_is_dismissed,
            ),
            (
                "a_win32_window_closes_its_menus_before_itself",
                a_win32_window_closes_its_menus_before_itself,
            ),
            (
                "a_kept_win32_menu_outlives_its_window",
                a_kept_win32_menu_outlives_its_window,
            ),
        ],
    );
}

fn popup(raw: u64) -> PopupId {
    PopupId::from_wire(NonZeroU64::new(raw).expect("counted from one"))
}

/// The popup `id`, its page of `size` at `at` of the window's content.
fn menu(id: u64, at: (f64, f64), size: (f64, f64)) -> PopupShow {
    let size = WindowExtent::try_new(Size::new(size.0, size.1)).expect("an extent");
    let anchor = Rect::from_ltrb(20.0, 30.0, 120.0, 54.0);
    let page = PopupPage::new(size, anchor, PopupPlacement::new(PlacementSide::Below));
    PopupShow::new(popup(id), page.at(Point::new(at.0, at.1)))
}

fn dismissed(id: u64, why: PopupDismissal) -> HandlerCall {
    HandlerCall::Popup(popup(id), PopupEvent::Dismissed(why))
}

fn released(id: u64) -> HandlerCall {
    HandlerCall::PopupSurfaceChanged(popup(id), PopupSurfaceChange::Release)
}

/// Dispatch what waits in the thread's queue, and what that posts.
fn pump() {
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(60) {
        let mut message = MSG::default();
        // SAFETY: `message` is a stack local out-parameter; the messages are this thread's own.
        unsafe {
            while PeekMessageW(&raw mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&raw const message);
                DispatchMessageW(&raw const message);
            }
        }
        hold_for(Duration::from_millis(5));
    }
}

/// A window of 400 by 300 on the screen, with room around it, and its platform.
struct PopupWindow {
    window: Opened,
    platform: WindowsPlatform,
}

impl PopupWindow {
    fn open() -> Self {
        let platform = WindowsPlatform::try_new().expect("native Windows platform");
        let display = (platform.display_snapshot().expect("a display snapshot"))
            .primary()
            .expect("the desktop has a primary display")
            .id;
        let at = WindowPosition::try_new(display, Point::new(100.0, 80.0)).expect("a point");
        let options = WindowOptions::default()
            .title("with a menu")
            .size(WindowExtent::try_new(Size::new(400.0, 300.0)).expect("an extent"))
            .position(Some(at));
        let window = Opened::on(&platform, options).expect("a Win32 window opens");
        pump();
        Self { window, platform }
    }

    fn hwnd(&self) -> HWND {
        crate::win32_handle(self.window.as_ref())
    }

    fn apply(&self, command: WindowCommand) {
        self.window.admit_and_apply(command).expect("admitted");
        pump();
    }

    fn show(&self, show: PopupShow) {
        self.apply(WindowCommand::Popup(PopupCommand::Show(Box::new(show))));
    }

    /// The surface the handler was last given for popup `id`.
    fn surface(&self, id: u64) -> PopupSurface {
        let shown = |call| match call {
            HandlerCall::PopupSurfaceChanged(on, PopupSurfaceChange::Shown(surface))
                if on == popup(id) =>
            {
                Some(surface)
            }
            _ => None,
        };
        let calls = self.window.handler.calls();
        (calls.into_iter().rev().find_map(shown)).expect("the popup has a surface")
    }

    /// What the handler heard of popups and of its close, in order.
    fn heard(&self) -> Vec<HandlerCall> {
        let of_popups = |call: &HandlerCall| {
            matches!(
                call,
                HandlerCall::Popup(..) | HandlerCall::PopupSurfaceChanged(..) | HandlerCall::Closed
            )
        };
        let calls = self.window.handler.take_calls();
        calls.into_iter().filter(of_popups).collect()
    }

    /// The place on the screen, in device pixels, of the point `(x, y)` of the content.
    fn on_screen(&self, x: f64, y: f64) -> POINT {
        let scale = self.window.state().metrics.expect("drawable").scale().get();
        let mut origin = POINT::default();
        // SAFETY: `origin` is a stack local in/out parameter of the live window.
        assert!(unsafe { ClientToScreen(self.hwnd(), &raw mut origin) }.as_bool());
        POINT {
            x: origin.x + (x * scale).round() as i32,
            y: origin.y + (y * scale).round() as i32,
        }
    }

    /// Whether `surface` puts its page at `(x, y)` of the content, on the screen.
    fn assert_page_at(&self, surface: &PopupSurface, x: f64, y: f64) {
        let wanted = self.on_screen(x, y);
        let corner = page_corner(surface);
        assert_eq!((corner.x, corner.y), (wanted.x, wanted.y));
    }
}

fn hwnd(surface: &PopupSurface) -> HWND {
    let handle = (surface.target.window_handle()).expect("a popup on the screen");
    match handle.as_raw() {
        RawWindowHandle::Win32(handle) => HWND(handle.hwnd.get() as *mut std::ffi::c_void),
        other => panic!("a Win32 handle, not {other:?}"),
    }
}

/// The point `(x, y)` of the page in the client area of the popup, in device pixels.
fn client_point(surface: &PopupSurface, x: f64, y: f64) -> POINT {
    let scale = surface.scale.get();
    POINT {
        x: ((surface.corner.x + x) * scale).round() as i32,
        y: ((surface.corner.y + y) * scale).round() as i32,
    }
}

/// Where the page's corner is on the screen.
fn page_corner(surface: &PopupSurface) -> POINT {
    let mut rect = RECT::default();
    // SAFETY: `rect` is a stack local out-parameter of the live popup.
    unsafe { GetWindowRect(hwnd(surface), &raw mut rect) }.expect("the popup's place");
    let shadow = client_point(surface, 0.0, 0.0);
    POINT {
        x: rect.left + shadow.x,
        y: rect.top + shadow.y,
    }
}

fn send(to: HWND, message: u32, wparam: usize, at: POINT) -> LRESULT {
    let packed = ((at.y as u32 & 0xffff) << 16) | (at.x as u32 & 0xffff);
    // SAFETY: a message sent to a live window of this thread, as the system sends it.
    unsafe {
        SendMessageW(
            to,
            message,
            Some(WPARAM(wparam)),
            Some(LPARAM(packed as i32 as isize)),
        )
    }
}

fn exists(window: HWND) -> bool {
    // SAFETY: a plain query, which a stale handle answers false.
    unsafe { IsWindow(Some(window)) }.as_bool()
}

fn visible(window: HWND) -> bool {
    // SAFETY: a plain query, which a stale handle answers false.
    unsafe { IsWindowVisible(window) }.as_bool()
}

/// A menu goes past its window's edge as a window its window owns, which takes neither the
/// activation nor the keyboard; the room for its shadow passes a press on to the window under it.
fn a_win32_menu_goes_past_the_edge() {
    let popup_window = PopupWindow::open();
    let PopupArea::Screen(areas) = popup_window.window.state().popup_area else {
        panic!("a window that knows where it is places its popups itself");
    };
    assert_ne!(areas.areas(), []);
    // SAFETY: plain queries of this thread's focus.
    let focus = || unsafe { GetFocus() };
    let focused = focus();
    popup_window.show(menu(7, (300.0, 250.0), (180.0, 90.0)));
    let surface = popup_window.surface(7);
    let native = hwnd(&surface);
    assert!(visible(native));
    popup_window.assert_page_at(&surface, 300.0, 250.0);
    // SAFETY: plain queries of the live popup.
    let (owner, style) = unsafe {
        (
            GetWindow(native, GW_OWNER).expect("an owner"),
            GetWindowLongPtrW(native, GWL_EXSTYLE) as u32,
        )
    };
    assert_eq!(owner, popup_window.hwnd());
    let wanted = WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0 | WS_EX_NOREDIRECTIONBITMAP.0;
    assert_eq!(style & wanted, wanted);
    assert_eq!(focus(), focused, "the keyboard stays where it was");
    let answer = send(native, WM_MOUSEACTIVATE, 0, POINT::default());
    assert_eq!(answer, LRESULT(MA_NOACTIVATE as isize));

    let hit = |x, y| send(native, WM_NCHITTEST, 0, popup_window.on_screen(x, y)).0;
    assert_eq!(hit(310.0, 260.0), HTCLIENT as isize, "the page");
    assert!(surface.corner.x > 0.0, "a popup has room for its shadow");
    assert_eq!(hit(295.0, 260.0), HTTRANSPARENT as isize, "over the window");
    assert_eq!(hit(485.0, 260.0), HTCLIENT as isize, "past the window");
}

/// A press on the page is the popup's input, from the corner of its page.
fn a_press_on_a_win32_menu_is_its_input() {
    let popup_window = PopupWindow::open();
    popup_window.show(menu(7, (300.0, 250.0), (180.0, 90.0)));
    let surface = popup_window.surface(7);
    let native = hwnd(&surface);
    let at = client_point(&surface, 130.0, 70.0);
    popup_window.window.handler.take_calls();
    send(native, WM_LBUTTONDOWN, 1, at);
    send(native, WM_LBUTTONUP, 0, at);
    let pressed = |call| match call {
        HandlerCall::PopupInput(on, PlatformInput::Pointer(event)) => match event {
            PointerEvent::Down(down) => Some((on, "down", down.sample.position.get())),
            PointerEvent::Up(up) => Some((on, "up", up.sample.position.get())),
            _ => None,
        },
        HandlerCall::Input(PlatformInput::Pointer(
            event @ (PointerEvent::Down(_) | PointerEvent::Up(_)),
        )) => panic!("the window heard {event:?}"),
        _ => None,
    };
    let calls = popup_window.window.handler.take_calls();
    let pressed: Vec<_> = calls.into_iter().filter_map(pressed).collect();
    let [(down_on, "down", down), (up_on, "up", up)] = pressed[..] else {
        panic!("one press and its release: {pressed:?}");
    };
    assert_eq!((down_on, up_on), (popup(7), popup(7)));
    for at in [down, up] {
        assert!(
            (at.x - 130.0).abs() <= 1.0 && (at.y - 70.0).abs() <= 1.0,
            "{at:?}"
        );
    }
}

/// The application deactivated, or the window alone, a modal loop of the system, a press on its frame
/// and one on the shadow past the
/// window each take the menus away, and the window hears no press.
fn a_press_outside_takes_a_win32_menu_away() {
    let popup_window = PopupWindow::open();
    let nowhere = HTNOWHERE as usize;
    let presses: [&dyn Fn(HWND) -> LRESULT; 5] = [
        &|_| send(popup_window.hwnd(), WM_ACTIVATEAPP, 0, POINT::default()),
        &|_| {
            send(
                popup_window.hwnd(),
                WM_ACTIVATE,
                WA_INACTIVE as usize,
                POINT::default(),
            )
        },
        &|_| send(popup_window.hwnd(), WM_CANCELMODE, 0, POINT::default()),
        &|_| {
            send(
                popup_window.hwnd(),
                WM_NCLBUTTONDOWN,
                nowhere,
                POINT::default(),
            )
        },
        &|popup| send(popup, WM_LBUTTONDOWN, 1, POINT { x: 1, y: 1 }),
    ];
    for press in presses {
        popup_window.show(menu(1, (300.0, 250.0), (180.0, 90.0)));
        let native = hwnd(&popup_window.surface(1));
        popup_window.window.handler.take_calls();
        press(native);
        pump();
        let gone = [released(1), dismissed(1, PopupDismissal::PressOutside)];
        assert_eq!(popup_window.heard(), gone);
        assert!(!exists(native));
    }
}

/// The user who left the application before the menu they asked for came sees none.
fn a_win32_menu_goes_before_it_is_shown() {
    let popup_window = PopupWindow::open();
    let show = Box::new(menu(1, (300.0, 250.0), (180.0, 90.0)));
    popup_window.window.handler.take_calls();
    (popup_window.window)
        .admit_and_apply(WindowCommand::Popup(PopupCommand::Show(show)))
        .expect("admitted");
    send(popup_window.hwnd(), WM_ACTIVATEAPP, 0, POINT::default());
    pump();
    assert_eq!(
        popup_window.heard(),
        [dismissed(1, PopupDismissal::PressOutside)]
    );
}

/// The frame of a window is the system's, so no window hears that press as input.
fn a_press_on_another_windows_frame_takes_a_win32_menu_away() {
    let popup_window = PopupWindow::open();
    let options = WindowOptions::default().title("another").visible(false);
    let other = Opened::on(&popup_window.platform, options).expect("a Win32 window opens");
    popup_window.show(menu(1, (300.0, 250.0), (180.0, 90.0)));
    popup_window.window.handler.take_calls();
    let other = crate::win32_handle(other.as_ref());
    send(
        other,
        WM_NCLBUTTONDOWN,
        HTNOWHERE as usize,
        POINT::default(),
    );
    pump();
    let gone = [released(1), dismissed(1, PopupDismissal::PressOutside)];
    assert_eq!(popup_window.heard(), gone);
}

/// What the pointer did on popup 7.
fn pointer_on_the_menu(popup_window: &PopupWindow) -> Vec<PointerEvent> {
    let calls = popup_window.window.handler.take_calls();
    let on_the_menu = |call| match call {
        HandlerCall::PopupInput(on, PlatformInput::Pointer(event)) if on == popup(7) => Some(event),
        _ => None,
    };
    calls.into_iter().filter_map(on_the_menu).collect()
}

fn a_press_held_on_a_win32_menu_ends_with_it() {
    let popup_window = PopupWindow::open();
    popup_window.show(menu(7, (300.0, 250.0), (180.0, 90.0)));
    let surface = popup_window.surface(7);
    let at = client_point(&surface, 20.0, 20.0);
    send(hwnd(&surface), WM_LBUTTONDOWN, 1, at);
    let is_press = |event: &PointerEvent| matches!(event, PointerEvent::Down(_));
    assert_eq!(
        pointer_on_the_menu(&popup_window)
            .iter()
            .filter(|it| is_press(it))
            .count(),
        1
    );
    popup_window.apply(WindowCommand::Popup(PopupCommand::Close(popup(7))));
    let is_end = |event: &PointerEvent| matches!(event, PointerEvent::Cancel(_));
    assert_eq!(
        pointer_on_the_menu(&popup_window)
            .iter()
            .filter(|it| is_end(it))
            .count(),
        1
    );
}

/// A wheel's message carries the point on the screen, not one of the popup's client area.
fn a_wheel_turn_on_a_win32_menu_is_its_input() {
    let popup_window = PopupWindow::open();
    popup_window.show(menu(7, (300.0, 250.0), (180.0, 90.0)));
    let native = hwnd(&popup_window.surface(7));
    popup_window.window.handler.take_calls();
    let one_notch_down = usize::from((-120i16).cast_unsigned()) << 16;
    send(
        native,
        WM_MOUSEWHEEL,
        one_notch_down,
        popup_window.on_screen(320.0, 260.0),
    );
    let turned = |event| match event {
        PointerEvent::Scroll(turn) => Some(turn.position.get()),
        _ => None,
    };
    let turns: Vec<_> = (pointer_on_the_menu(&popup_window).into_iter())
        .filter_map(turned)
        .collect();
    let [at] = turns[..] else {
        panic!("one turn: {turns:?}");
    };
    assert!(
        (at.x - 20.0).abs() <= 1.0 && (at.y - 10.0).abs() <= 1.0,
        "{at:?}"
    );
}

/// A popup stands by its window as that moves, and goes as it is hidden.
fn a_win32_menu_moves_and_hides_with_its_window() {
    let popup_window = PopupWindow::open();
    popup_window.show(menu(1, (420.0, 10.0), (100.0, 60.0)));
    let surface = popup_window.surface(1);
    let native = hwnd(&surface);
    let before = page_corner(&surface);
    let at = popup_window
        .window
        .state()
        .outer
        .position()
        .expect("on a display");
    let moved = Point::new(at.at().x + 40.0, at.at().y + 25.0);
    let to = WindowPosition::try_new(at.display(), moved).expect("a position");
    popup_window.apply(WindowCommand::SetPosition(to));
    let after = page_corner(&surface);
    assert_ne!((after.x, after.y), (before.x, before.y), "it moved");
    popup_window.assert_page_at(&surface, 420.0, 10.0);

    popup_window.window.handler.take_calls();
    popup_window.apply(WindowCommand::Hide);
    let gone = [released(1), dismissed(1, PopupDismissal::WindowChanged)];
    assert_eq!(popup_window.heard(), gone);
    assert!(!exists(native));
    assert!(surface.target.window_handle().is_err(), "it is gone");
}

fn a_win32_menu_the_system_destroyed_is_dismissed() {
    let popup_window = PopupWindow::open();
    popup_window.show(menu(1, (300.0, 250.0), (180.0, 90.0)));
    let native = hwnd(&popup_window.surface(1));
    popup_window.window.handler.take_calls();
    // SAFETY: a live window of this thread.
    unsafe { DestroyWindow(native) }.expect("destroyed");
    pump();
    let gone = [released(1), dismissed(1, PopupDismissal::System)];
    assert_eq!(popup_window.heard(), gone);
}

/// The popups go before the window, the one on top first, and nobody hears of a dismissal.
fn a_win32_window_closes_its_menus_before_itself() {
    let popup_window = PopupWindow::open();
    popup_window.show(menu(1, (420.0, 100.0), (100.0, 60.0)));
    popup_window.show(menu(2, (420.0, 200.0), (100.0, 60.0)));
    let natives = [1, 2].map(|id| hwnd(&popup_window.surface(id)));
    popup_window.window.handler.take_calls();
    popup_window.apply(WindowCommand::Close);
    assert_eq!(
        popup_window.heard(),
        [released(2), released(1), HandlerCall::Closed]
    );
    assert!(!natives.into_iter().any(exists));
}

/// A renderer that did not let go of the surface in time presents on a window that is still there,
/// hidden.
fn a_kept_win32_menu_outlives_its_window() {
    let popup_window = PopupWindow::open();
    popup_window.show(menu(1, (300.0, 250.0), (180.0, 90.0)));
    let surface = popup_window.surface(1);
    let native = hwnd(&surface);
    surface.target.keep_past_close();
    popup_window.apply(WindowCommand::Close);
    let PopupWindow { window, platform } = popup_window;
    drop(window);
    pump();
    assert!(exists(native) && !visible(native));
    // SAFETY: a live window of this thread, which nothing else destroys.
    unsafe { DestroyWindow(native) }.expect("destroyed");
    drop(platform);
}
