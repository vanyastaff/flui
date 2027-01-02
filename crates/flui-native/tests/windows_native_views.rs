//! The native views of a Win32 window (ADR-0577): whose the pointer is, which cursor is shown, and
//! who has the keyboard. The frames are the test's own: it tells the window's surface where the
//! views stand, as the renderer does.
//!
//! The messages are sent as the system sends them, so the cases run on the test run's own desktop,
//! where no pointer moves.

#![cfg(target_os = "windows")]
#![expect(
    unsafe_code,
    reason = "native Win32 calls against the real window system"
)]

use crate::hold::hold_for;
use std::cell::{Cell, RefCell};
use std::num::NonZeroU64;
use std::rc::Rc;
use std::time::{Duration, Instant};

use flui_foundation::geometry::{Matrix4, Point, Rect, Size};
use flui_foundation::{IdMint, NativeViewId, PopupId};
use flui_native::WindowsPlatform;
use flui_platform::input::pointer::PointerEvent;
use flui_platform::input::regions::{InputRegion, InputRegionKind};
use flui_platform::native_view::{
    FocusSide, MountedNativeView, NativeViewCommand, NativeViewError, NativeViewEvent,
    NativeViewEvents, NativeViewMessage, NativeViewMount, NativeViewPlacement, NativeViewSource,
    NativeViewsOfFrame,
};
use flui_platform::popup::{
    PlacementSide, PopupCommand, PopupPage, PopupPlacement, PopupShow, PopupSurfaceChange,
};
use flui_platform::{PlatformInput, WindowCommand, WindowExtent, WindowOptions};
use flui_testing::window_commands::AdmitAndApply as _;
use flui_testing::window_handler::HandlerCall;
use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::DirectComposition::{IDCompositionDevice, IDCompositionVisual};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, GetFocus, ReleaseCapture, SetCapture, SetFocus,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DM_POINTERHITTEST, DestroyWindow, DispatchMessageW, GetClassNameW,
    GetCursorPos, GetWindowRect, HTCLIENT, HWND_TOPMOST, MSG, PM_REMOVE,
    POINTER_MESSAGE_FLAG_INCONTACT, PeekMessageW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SendMessageW, SetWindowPos, TranslateMessage, WA_ACTIVE, WA_INACTIVE,
    WINDOW_EX_STYLE, WM_ACTIVATE, WM_CAPTURECHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_POINTERDOWN, WM_POINTERLEAVE, WM_POINTERUP, WM_POINTERUPDATE, WM_SETCURSOR,
    WS_CHILD, WS_VISIBLE, WindowFromPoint,
};
use windows::core::w;

use crate::Opened;

#[test]
fn win32_native_views() {
    crate::run_table(
        "the native views of a Win32 window",
        &[
            (
                "a_visual_is_made_and_goes_with_the_frame_without_it",
                a_visual_is_made_and_goes_with_the_frame_without_it,
            ),
            (
                "the_mouse_over_a_visual_is_the_views",
                the_mouse_over_a_visual_is_the_views,
            ),
            ("a_visual_hears_where_it_is", a_visual_hears_where_it_is),
            ("a_press_stays_where_it_began", a_press_stays_where_it_began),
            (
                "a_view_that_comes_under_a_press_of_the_pages_leaves_it_there",
                a_view_that_comes_under_a_press_of_the_pages_leaves_it_there,
            ),
            (
                "a_view_that_goes_under_a_press_leaves_the_mouse_to_the_window",
                a_view_that_goes_under_a_press_leaves_the_mouse_to_the_window,
            ),
            (
                "a_press_whose_release_went_elsewhere_ends_with_the_next_move",
                a_press_whose_release_went_elsewhere_ends_with_the_next_move,
            ),
            (
                "a_wheel_over_a_menu_above_a_visual_is_the_menus",
                a_wheel_over_a_menu_above_a_visual_is_the_menus,
            ),
            (
                "a_wheel_and_a_contact_over_a_visual_are_the_views",
                a_wheel_and_a_contact_over_a_visual_are_the_views,
            ),
            (
                "a_panic_of_a_visuals_code_takes_it_down_alone",
                a_panic_of_a_visuals_code_takes_it_down_alone,
            ),
            (
                "the_keyboard_comes_back_from_a_visual",
                the_keyboard_comes_back_from_a_visual,
            ),
            (
                "a_closing_win32_window_takes_its_visuals_down",
                a_closing_win32_window_takes_its_visuals_down,
            ),
        ],
    );
}

/// The size of each view, in its own logical pixels.
const VIEW: Size<f64> = Size::new(120.0, 40.0);
/// The left button, among the buttons of a mouse message.
const LEFT: usize = 1;

/// What a view of the test's is told, and what it answers.
#[derive(Default)]
struct ViewCalls {
    messages: RefCell<Vec<NativeViewMessage>>,
    answer: Cell<Option<isize>>,
    origins: RefCell<Vec<Point<f64>>>,
    /// The next message is one the view's code fails in.
    panics: Cell<bool>,
    /// It takes no keyboard, as a player.
    takes_no_keyboard: Cell<bool>,
    is_gone: Cell<bool>,
    /// A window of the system's in FLUI's, which takes the keyboard for the view.
    field: Cell<HWND>,
    events: RefCell<Option<NativeViewEvents>>,
}

impl ViewCalls {
    /// The messages since the last call.
    fn heard(&self) -> Vec<u32> {
        (self.messages.take().iter())
            .map(|message| message.number)
            .collect()
    }
}

struct Visual(Rc<ViewCalls>);

impl MountedNativeView for Visual {
    fn moved(&mut self, origin: Point<f64>) {
        self.0.origins.borrow_mut().push(origin);
    }

    fn focus(&mut self, _from: FocusSide) {
        if self.0.takes_no_keyboard.get() {
            return;
        }
        // SAFETY: a window of this thread, made with the view.
        unsafe { SetFocus(Some(self.0.field.get())) }.expect("the field takes the keyboard");
    }

    fn message(&mut self, message: &NativeViewMessage) -> Option<isize> {
        self.0.messages.borrow_mut().push(*message);
        assert!(!self.0.panics.get(), "the view's own");
        self.0.answer.get()
    }
}

impl Drop for Visual {
    fn drop(&mut self) {
        self.0.is_gone.set(true);
        // SAFETY: a window of this thread, made with the view.
        let _ = unsafe { DestroyWindow(self.0.field.get()) };
    }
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

/// A window, and the frames it is told of.
struct ViewWindow {
    window: Opened,
    ids: IdMint<NativeViewId>,
    _platform: WindowsPlatform,
}

impl ViewWindow {
    fn open() -> Self {
        let platform = WindowsPlatform::try_new().expect("native Windows platform");
        let options = WindowOptions::default()
            .title("with a native view")
            .size(WindowExtent::try_new(Size::new(400.0, 300.0)).expect("an extent"));
        let window = Opened::on(&platform, options).expect("a Win32 window opens");
        let view_window = Self {
            window,
            ids: IdMint::new(),
            _platform: platform,
        };
        view_window.stand_beside_the_cursor();
        pump();
        view_window
    }

    /// Moves the window by `(x, y)` device pixels on the screen.
    fn go(&self, x: i32, y: i32) {
        let mut frame = RECT::default();
        // SAFETY: plain calls for the live window; `frame` is a stack local out-parameter.
        unsafe {
            GetWindowRect(self.hwnd(), &raw mut frame).expect("the window has a place");
            let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
            SetWindowPos(
                self.hwnd(),
                None,
                frame.left + x,
                frame.top + y,
                0,
                0,
                flags,
            )
            .expect("the window moves");
        }
        pump();
    }

    /// The system tells a window under its own cursor of that one too.
    fn stand_beside_the_cursor(&self) {
        let (mut cursor, mut frame) = (POINT::default(), RECT::default());
        // SAFETY: plain calls for the live window; the out-parameters are stack locals.
        unsafe {
            if GetCursorPos(&raw mut cursor).is_err() {
                return;
            }
            GetWindowRect(self.hwnd(), &raw mut frame).expect("the window has a place");
            let wide = frame.right - frame.left;
            let x = if cursor.x > wide + 50 {
                cursor.x - wide - 50
            } else {
                cursor.x + 50
            };
            SetWindowPos(
                self.hwnd(),
                None,
                x,
                frame.top,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
            .expect("the window moves");
        }
    }

    fn hwnd(&self) -> HWND {
        crate::win32_handle(self.window.as_ref())
    }

    fn ask(&self, command: NativeViewCommand) {
        (self
            .window
            .admit_and_apply(WindowCommand::NativeView(command)))
        .expect("admitted");
        pump();
    }

    fn mount(&self) -> (NativeViewId, Rc<ViewCalls>) {
        let (view, view_calls) = (
            self.ids.next().expect("one is made"),
            Rc::<ViewCalls>::default(),
        );
        let given = Rc::clone(&view_calls);
        let source = NativeViewSource::new(move |mounting| {
            let native =
                (mounting.container).get::<(HWND, IDCompositionDevice, IDCompositionVisual)>();
            let (hwnd, ..) = native.expect("the window, and the visual the view goes on");
            // SAFETY: a child of FLUI's window, on its thread, of a class of the system's.
            let field = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("EDIT"),
                    None,
                    WS_CHILD | WS_VISIBLE,
                    0,
                    0,
                    1,
                    1,
                    Some(*hwnd),
                    None,
                    None,
                    None,
                )
            };
            given.field.set(field.expect("the system makes a field"));
            mounting.events.ready();
            given.events.replace(Some(mounting.events));
            Ok(Box::new(Visual(Rc::clone(&given))))
        });
        self.ask(NativeViewCommand::Mount(NativeViewMount::new(
            view, source, VIEW,
        )));
        assert_eq!(self.heard(view), [NativeViewEvent::Ready]);
        (view, view_calls)
    }

    /// What the window said of `view` so far.
    fn heard(&self, view: NativeViewId) -> Vec<NativeViewEvent> {
        (self.window.handler.calls().into_iter())
            .filter_map(|call| match call {
                HandlerCall::NativeView(of, event) if of == view => Some(event),
                _ => None,
            })
            .collect()
    }

    fn scale(&self) -> f64 {
        // SAFETY: a plain query of the live window.
        f64::from(unsafe { GetDpiForWindow(self.hwnd()) }) / 96.0
    }

    /// A frame that shows `view` at `at`, twice as large, or none, is on the screen.
    fn frame(&self, view: Option<(NativeViewId, Point<f64>)>) {
        let scale = self.scale();
        let placed = view.map(|(view, at)| {
            let [x, y] = [at.x, at.y].map(|side| side * scale);
            let size = VIEW * (2.0 * scale);
            let onto =
                Matrix4::translation(x, y, 0.0) * Matrix4::scaling(2.0 * scale, 2.0 * scale, 1.0);
            let visible = Rect::from_ltrb(x, y, x + size.width, y + size.height);
            NativeViewPlacement::new(view, VIEW, onto, visible)
        });
        let target = self.window.surface_target();
        target.native_views_of_frame(NativeViewsOfFrame::placed(placed.as_slice()));
        target.native_views_settled(true);
        pump();
    }

    /// The window gives the presses in `part` to `view`.
    fn presses(&self, view: NativeViewId, part: Rect<f64>) {
        let region = InputRegion::new(InputRegionKind::NativeView(view), part);
        (self.window.set_input_regions(&[region])).expect("the window is there");
    }

    /// The system tells the window of the mouse at `(x, y)` of its content.
    fn mouse(&self, message: u32, buttons: usize, (x, y): (f64, f64)) -> LRESULT {
        let [x, y] = [x, y].map(|side| (side * self.scale()) as isize);
        let at = LPARAM((y << 16) | x);
        // SAFETY: a message with plain arguments to the live window, on its thread.
        unsafe { SendMessageW(self.hwnd(), message, Some(WPARAM(buttons)), Some(at)) }
    }

    /// `(x, y)` of the content on the screen, as the messages that say it there carry it.
    fn on_the_screen(&self, (x, y): (f64, f64)) -> LPARAM {
        let mut at = POINT {
            x: (x * self.scale()) as i32,
            y: (y * self.scale()) as i32,
        };
        // SAFETY: `at` is a stack local the call reads and writes.
        let is_known = unsafe { ClientToScreen(self.hwnd(), &raw mut at) }.as_bool();
        assert!(is_known);
        LPARAM(((at.y as isize) << 16) | (at.x as isize & 0xffff))
    }

    /// What the page heard of the pointer since the last call.
    fn page_heard(&self) -> Vec<&'static str> {
        (self.window.handler.take_calls().into_iter())
            .filter_map(|call| match call {
                HandlerCall::Input(PlatformInput::Pointer(event)) => Some(match event {
                    PointerEvent::Down(_) => "down",
                    PointerEvent::Move(_) => "move",
                    PointerEvent::Up(_) => "up",
                    PointerEvent::Leave(_) => "leave",
                    PointerEvent::Scroll(_) => "turn",
                    _ => return None,
                }),
                _ => None,
            })
            .collect()
    }
}

/// The surface shows what is under it only while it is one of the window's visuals.
fn a_visual_is_made_and_goes_with_the_frame_without_it() {
    let view_window = ViewWindow::open();
    let target = view_window.window.surface_target();
    assert_eq!(target.native_view_layer(), None, "no view is held");
    let (view, view_calls) = view_window.mount();
    let is_covered = || {
        target
            .native_view_layer()
            .expect("a view is held")
            .is_covered
    };
    assert!(is_covered(), "a swap chain on the window itself hides it");
    let layers = target
        .layers()
        .expect("the window is composed by DirectComposition");
    assert!(!is_covered());

    view_window.frame(Some((view, Point::new(20.0, 30.0))));
    assert_eq!(
        view_window.heard(view).last(),
        Some(&NativeViewEvent::Placed)
    );
    view_window.ask(NativeViewCommand::Unmount(view));
    assert!(
        !view_calls.is_gone.get(),
        "the frame on the screen shows it"
    );
    view_window.frame(None);
    assert!(view_calls.is_gone.get());
    assert_eq!(target.native_view_layer(), None);
    drop(layers);
}

/// Red-check: have `InputWindow::view_takes` answer `None`, and the page hears the first move.
/// ```diff windows
/// src/input/windows/native_views.rs
/// -        let news = news(hwnd, message, wparam, lparam)?;
/// +        let news: PointerNews = None?;
/// ```
fn the_mouse_over_a_visual_is_the_views() {
    let view_window = ViewWindow::open();
    let (view, view_calls) = view_window.mount();
    view_window.frame(Some((view, Point::new(20.0, 30.0))));
    view_window.presses(view, Rect::from_ltrb(20.0, 30.0, 260.0, 110.0));
    let _ = view_window.page_heard();

    view_calls.answer.set(Some(7));
    assert_eq!(view_window.mouse(WM_MOUSEMOVE, 0, (40.0, 70.0)), LRESULT(7));
    let message = view_calls.messages.take().pop().expect("the view hears it");
    assert_eq!(message.number, WM_MOUSEMOVE);
    // It is shown twice as large.
    let off = message.position.expect("a move names a place") - Point::new(10.0, 20.0);
    assert!(off.x.abs() < 1.0 && off.y.abs() < 1.0, "{message:?}");
    assert_eq!(view_window.page_heard(), [""; 0]);
    assert!(
        view_window.window.state().hovered,
        "the mouse is over the window"
    );

    view_window.mouse(WM_MOUSEMOVE, 0, (300.0, 200.0));
    assert_eq!(view_calls.heard(), [WM_MOUSELEAVE]);
    assert_eq!(view_window.page_heard(), ["move"]);
    view_window.mouse(WM_MOUSEMOVE, 0, (40.0, 70.0));
    assert_eq!(view_calls.heard(), [WM_MOUSEMOVE]);
    assert_eq!(view_window.page_heard(), ["leave"]);
    // Out of the window from the view.
    view_window.mouse(WM_MOUSELEAVE, 0, (0.0, 0.0));
    assert_eq!(view_calls.heard(), [WM_MOUSELEAVE]);
    assert!(!view_window.window.state().hovered);
}

/// A visual has no window that would tell its source, which opens menus beside it.
fn a_visual_hears_where_it_is() {
    let view_window = ViewWindow::open();
    let (view, view_calls) = view_window.mount();
    view_window.frame(Some((view, Point::new(20.0, 30.0))));
    assert_eq!(view_calls.origins.take(), [Point::new(20.0, 30.0)]);
    view_window.frame(Some((view, Point::new(20.0, 10.0))));
    assert_eq!(view_calls.origins.take(), [Point::new(20.0, 10.0)]);
    view_window.frame(Some((view, Point::new(20.0, 10.0))));
    assert_eq!(view_calls.origins.take(), []);

    view_window.go(0, 5);
    assert_eq!(view_calls.origins.take(), [Point::new(20.0, 10.0)]);
}

fn a_press_stays_where_it_began() {
    let view_window = ViewWindow::open();
    let (view, view_calls) = view_window.mount();
    view_window.frame(Some((view, Point::new(20.0, 30.0))));
    view_window.presses(view, Rect::from_ltrb(20.0, 30.0, 260.0, 110.0));
    let _ = view_window.page_heard();
    let (over_it, beside) = ((40.0, 70.0), (300.0, 200.0));

    view_window.mouse(WM_LBUTTONDOWN, LEFT, over_it);
    view_window.mouse(WM_MOUSEMOVE, LEFT, beside);
    view_window.mouse(WM_LBUTTONUP, 0, beside);
    // The window lets go of the mouse with the last button, which is no news to the view.
    assert_eq!(
        view_calls.heard(),
        [WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_LBUTTONUP]
    );
    assert_eq!(captured(), HWND::default());
    assert_eq!(view_window.page_heard(), [""; 0]);

    view_window.mouse(WM_LBUTTONDOWN, LEFT, beside);
    view_window.mouse(WM_MOUSEMOVE, LEFT, over_it);
    view_window.mouse(WM_LBUTTONUP, 0, over_it);
    assert_eq!(view_calls.heard(), [WM_MOUSELEAVE], "from the first press");
    let page = view_window.page_heard();
    assert_eq!((page.first(), page.last()), (Some(&"down"), Some(&"up")));

    // Another window takes the mouse in the middle of a press.
    view_window.mouse(WM_LBUTTONDOWN, LEFT, over_it);
    // SAFETY: a plain call for a window of this thread.
    unsafe { SetCapture(view_calls.field.get()) };
    view_window.mouse(WM_MOUSEMOVE, 0, beside);
    let heard = view_calls.heard();
    assert_eq!(heard, [WM_LBUTTONDOWN, WM_CAPTURECHANGED, WM_MOUSELEAVE]);
    // SAFETY: a plain call.
    let _ = unsafe { ReleaseCapture() };
}

/// The window of this thread that has the mouse.
fn captured() -> HWND {
    // SAFETY: a plain query.
    unsafe { GetCapture() }
}

fn a_view_that_comes_under_a_press_of_the_pages_leaves_it_there() {
    let view_window = ViewWindow::open();
    let _ = view_window.page_heard();
    let there = (40.0, 70.0);
    view_window.mouse(WM_LBUTTONDOWN, LEFT, there);
    let (view, view_calls) = view_window.mount();
    view_window.frame(Some((view, Point::new(20.0, 30.0))));
    view_window.presses(view, Rect::from_ltrb(20.0, 30.0, 260.0, 110.0));
    view_window.mouse(WM_MOUSEMOVE, LEFT, (50.0, 70.0));
    view_window.mouse(WM_LBUTTONUP, 0, (50.0, 70.0));
    let page = view_window.page_heard();
    assert_eq!((page.first(), page.last()), (Some(&"down"), Some(&"up")));
    assert_eq!(view_calls.heard(), [0; 0]);
    // The mouse is over the view from the next move, and the page hears that it left.
    view_window.mouse(WM_MOUSEMOVE, 0, there);
    assert_eq!(view_calls.heard(), [WM_MOUSEMOVE]);
    assert_eq!(view_window.page_heard(), ["leave"]);
}

/// A drag of the system's own and a window that is activated take the release for themselves.
///
/// Red-check: have `step` say of each move that something is down, and the page keeps the mouse.
/// ```diff windows
/// src/input/windows/native_views.rs
/// -            is_down: holds_more,
/// +            is_down: true,
/// ```
fn a_press_whose_release_went_elsewhere_ends_with_the_next_move() {
    let view_window = ViewWindow::open();
    let (view, view_calls) = view_window.mount();
    view_window.frame(Some((view, Point::new(20.0, 30.0))));
    view_window.presses(view, Rect::from_ltrb(20.0, 30.0, 260.0, 110.0));
    let (over_it, beside) = ((40.0, 70.0), (300.0, 200.0));
    view_window.mouse(WM_LBUTTONDOWN, LEFT, beside);
    view_window.mouse(WM_MOUSEMOVE, LEFT, over_it);
    assert_eq!(view_calls.heard(), [0; 0]);
    view_window.mouse(WM_MOUSEMOVE, 0, over_it);
    assert_eq!(view_calls.heard(), [WM_MOUSEMOVE]);
    // SAFETY: a plain call.
    let _ = unsafe { ReleaseCapture() };

    let contact = |message: u32, is_down: bool, place: (f64, f64)| {
        let flags = if is_down {
            POINTER_MESSAGE_FLAG_INCONTACT
        } else {
            0
        };
        let of = WPARAM(((flags as usize) << 16) | 7);
        view_calls.answer.set(Some(0));
        let at = view_window.on_the_screen(place);
        // SAFETY: a message with plain arguments to the live window, on its thread.
        unsafe { SendMessageW(view_window.hwnd(), message, Some(of), Some(at)) };
        view_calls.heard()
    };
    assert_eq!(contact(WM_POINTERDOWN, true, over_it), [WM_POINTERDOWN]);
    assert_eq!(contact(WM_POINTERUPDATE, true, beside), [WM_POINTERUPDATE]);
    assert_eq!(contact(WM_POINTERUPDATE, false, beside), [WM_POINTERLEAVE]);
}

fn a_view_that_goes_under_a_press_leaves_the_mouse_to_the_window() {
    let view_window = ViewWindow::open();
    let (view, view_calls) = view_window.mount();
    view_window.frame(Some((view, Point::new(20.0, 30.0))));
    view_window.presses(view, Rect::from_ltrb(20.0, 30.0, 260.0, 110.0));
    let _ = view_window.page_heard();

    view_window.mouse(WM_LBUTTONDOWN, LEFT, (40.0, 70.0));
    assert_eq!(captured(), view_window.hwnd());
    view_window.frame(None);
    view_window.ask(NativeViewCommand::Unmount(view));
    assert!(view_calls.is_gone.get());
    (view_window.window.set_input_regions(&[])).expect("the window is there");
    view_window.mouse(WM_LBUTTONUP, 0, (40.0, 70.0));
    assert_eq!(captured(), HWND::default());
    // What is under the mouse now was not pressed.
    assert_eq!(view_window.page_heard(), [""; 0]);
    view_window.mouse(WM_MOUSEMOVE, 0, (40.0, 70.0));
    assert_eq!(view_window.page_heard(), ["move"]);
}

fn a_panic_of_a_visuals_code_takes_it_down_alone() {
    let view_window = ViewWindow::open();
    let (view, view_calls) = view_window.mount();
    view_window.frame(Some((view, Point::new(20.0, 30.0))));
    view_window.presses(view, Rect::from_ltrb(20.0, 30.0, 260.0, 110.0));

    view_calls.panics.set(true);
    view_window.mouse(WM_LBUTTONDOWN, LEFT, (40.0, 70.0));
    pump();
    let panicked = NativeViewEvent::Gone(NativeViewError::Panicked);
    assert_eq!(view_window.heard(view).last(), Some(&panicked));
    assert!(view_calls.is_gone.get());
    view_window.mouse(WM_LBUTTONUP, 0, (40.0, 70.0));
    assert_eq!(captured(), HWND::default());
    assert_eq!(view_calls.heard(), [WM_LBUTTONDOWN]);
}

fn a_wheel_and_a_contact_over_a_visual_are_the_views() {
    let view_window = ViewWindow::open();
    let (view, view_calls) = view_window.mount();
    view_window.frame(Some((view, Point::new(20.0, 30.0))));
    view_window.presses(view, Rect::from_ltrb(20.0, 30.0, 260.0, 110.0));
    let _ = view_window.page_heard();

    let at = view_window.on_the_screen((40.0, 70.0));
    let turn = WPARAM(120 << 16);
    let contact = WPARAM(7);
    for (message, argument) in [
        (WM_MOUSEWHEEL, turn),
        (WM_POINTERDOWN, contact),
        (WM_POINTERUP, contact),
        (WM_POINTERLEAVE, contact),
    ] {
        view_calls.answer.set(Some(0));
        // SAFETY: a message with plain arguments to the live window, on its thread.
        unsafe { SendMessageW(view_window.hwnd(), message, Some(argument), Some(at)) };
        let heard = view_calls.messages.take();
        assert_eq!(heard.len(), 1, "{message:#x}: {heard:?}");
        assert_eq!((heard[0].number, heard[0].wparam), (message, argument.0));
        let position = heard[0].position.expect("it names a place");
        let off = position - Point::new(10.0, 20.0);
        assert!(off.x.abs() < 1.0 && off.y.abs() < 1.0, "{heard:?}");
    }
    assert_eq!(view_window.page_heard(), [""; 0]);

    // A player has no use for the wheel, and the list it stands in turns.
    view_calls.answer.set(None);
    // SAFETY: a message with plain arguments to the live window, on its thread.
    unsafe { SendMessageW(view_window.hwnd(), WM_MOUSEWHEEL, Some(turn), Some(at)) };
    assert_eq!(view_calls.heard(), [WM_MOUSEWHEEL]);
    assert_eq!(view_window.page_heard(), ["turn"]);

    // Of a contact it offers the system says no place, and nothing is where an unknown one is.
    view_window.presses(view, Rect::from_ltrb(-9000.0, -9000.0, 9000.0, 9000.0));
    // SAFETY: a message with plain arguments to the live window, on its thread.
    unsafe { SendMessageW(view_window.hwnd(), DM_POINTERHITTEST, Some(contact), None) };
    assert_eq!(view_calls.heard(), [0; 0]);
}

/// Red-check: take `popup_under` out of `InputWindow::view_takes`, and the view turns under a
/// menu that covers it.
/// ```diff windows
/// src/input/windows/native_views.rs
/// -        if is_wheel && self.popup_under(lparam).is_some() {
/// -            return None;
/// -        }
/// ```
fn a_wheel_over_a_menu_above_a_visual_is_the_menus() {
    let view_window = ViewWindow::open();
    let (view, view_calls) = view_window.mount();
    view_window.frame(Some((view, Point::new(20.0, 30.0))));
    view_window.presses(view, Rect::from_ltrb(20.0, 30.0, 260.0, 110.0));
    let popup = PopupId::from_wire(NonZeroU64::MIN);
    let size = WindowExtent::try_new(Size::new(180.0, 90.0)).expect("an extent");
    let opener = Rect::from_ltrb(20.0, 10.0, 120.0, 30.0);
    let page = PopupPage::new(size, opener, PopupPlacement::new(PlacementSide::Below));
    let show = PopupShow::new(popup, page.at(Point::new(20.0, 30.0)));
    let command = WindowCommand::Popup(PopupCommand::Show(Box::new(show)));
    (view_window.window.admit_and_apply(command)).expect("the menu opens");
    pump();
    let calls = view_window.window.handler.take_calls().into_iter();
    let menu = calls.filter_map(menu_on_the_screen).next_back();
    let menu = menu.expect("the menu is on the screen");
    let _ = view_calls.heard();

    // The system says which window is under the wheel, and another program's may lie over this one.
    let in_place = SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOMOVE;
    for window in [view_window.hwnd(), menu] {
        // SAFETY: a plain call for a live window of this thread.
        let is_above = unsafe { SetWindowPos(window, Some(HWND_TOPMOST), 0, 0, 0, 0, in_place) };
        is_above.expect("the window comes above every other");
    }
    let (turn, at) = (WPARAM(120 << 16), view_window.on_the_screen((40.0, 70.0)));
    let place = POINT {
        x: i32::from(at.0 as i16),
        y: i32::from((at.0 >> 16) as i16),
    };
    let (mut area, mut class) = (RECT::default(), [0; 64]);
    // SAFETY: plain queries, which write into stack locals; the point is passed by value.
    let (under, class) = unsafe {
        GetWindowRect(menu, &raw mut area).expect("the menu has a place");
        let under = WindowFromPoint(place);
        let length = GetClassNameW(under, &mut class);
        (under, String::from_utf16_lossy(&class[..length as usize]))
    };
    assert_eq!(under, menu, "{class} is at {place:?}, the menu in {area:?}");

    // SAFETY: a message with plain arguments to the live window, on its thread.
    unsafe { SendMessageW(view_window.hwnd(), WM_MOUSEWHEEL, Some(turn), Some(at)) };
    assert_eq!(view_calls.heard(), [0; 0]);
    let is_a_turn = |call: &HandlerCall| matches!(call, HandlerCall::PopupInput(on, PlatformInput::Pointer(PointerEvent::Scroll(_))) if *on == popup);
    let turns = view_window.window.handler.take_calls();
    assert_eq!(turns.iter().filter(|call| is_a_turn(call)).count(), 1);
}

/// The window of the menu that `call` puts on the screen.
fn menu_on_the_screen(call: HandlerCall) -> Option<HWND> {
    let HandlerCall::PopupSurfaceChanged(_, PopupSurfaceChange::Shown(surface)) = call else {
        return None;
    };
    match surface.target.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(HWND(handle.hwnd.get() as *mut _)),
        _ => None,
    }
}

/// The system answers where the cursor is only on the desktop that takes the user's input.
#[test]
fn win32_a_visual_sets_the_cursor() {
    if !crate::input_desktop_for("a native view that sets the cursor") {
        return;
    }
    let view_window = ViewWindow::open();
    let (view, view_calls) = view_window.mount();
    // Wherever the cursor of this desktop stands.
    view_window.presses(view, Rect::from_ltrb(-9000.0, -9000.0, 9000.0, 9000.0));
    let asks = || {
        let over_client = isize::try_from(HTCLIENT | (WM_MOUSEMOVE << 16)).expect("a message word");
        let of = WPARAM(view_window.hwnd().0 as usize);
        // SAFETY: as the system asks: the window under the mouse, and what a hit test said of it.
        unsafe {
            SendMessageW(
                view_window.hwnd(),
                WM_SETCURSOR,
                Some(of),
                Some(LPARAM(over_client)),
            )
        }
    };
    view_calls.answer.set(Some(1));
    assert_eq!(asks(), LRESULT(1));
    assert_eq!(view_calls.heard(), [WM_SETCURSOR]);
    // One that sets none leaves it to the window, whose presentation set the arrow.
    view_calls.answer.set(None);
    assert_eq!(asks(), LRESULT(1));
}

/// Red-check: keep `give_the_views_the_keyboard` from its `SetFocus`, and the field has no keyboard
/// after the window was another's.
/// ```diff windows
/// src/window/windows/native_views.rs
/// -            let _ = unsafe { SetFocus(Some(view)) };
/// ```
fn the_keyboard_comes_back_from_a_visual() {
    let view_window = ViewWindow::open();
    let (view, view_calls) = view_window.mount();
    // SAFETY: a plain query of this thread's focus.
    let focused = || unsafe { GetFocus() };
    view_window.ask(NativeViewCommand::Focus(view, FocusSide::Start));
    assert_eq!(focused(), view_calls.field.get());

    let active = |how: u32| {
        // SAFETY: the activation as the system tells of it, with no other window.
        unsafe {
            SendMessageW(
                view_window.hwnd(),
                WM_ACTIVATE,
                Some(WPARAM(how as usize)),
                None,
            )
        };
    };
    active(WA_INACTIVE);
    active(WA_ACTIVE);
    assert_eq!(focused(), view_calls.field.get());

    // The source tells of it, and a press beside the view takes it back.
    view_calls
        .events
        .borrow()
        .as_ref()
        .expect("it was mounted")
        .focused();
    pump();
    assert_eq!(
        view_window.heard(view).last(),
        Some(&NativeViewEvent::Focused)
    );
    view_window.mouse(WM_LBUTTONDOWN, LEFT, (300.0, 200.0));
    view_window.mouse(WM_LBUTTONUP, 0, (300.0, 200.0));
    pump();
    assert_eq!(focused(), view_window.hwnd());
    assert_eq!(
        view_window.heard(view).last(),
        Some(&NativeViewEvent::Unfocused)
    );
    view_window.ask(NativeViewCommand::Focus(view, FocusSide::Start));

    // Another view's going takes nothing from it.
    let (other, _) = view_window.mount();
    view_window.ask(NativeViewCommand::Unmount(other));
    assert_eq!(focused(), view_calls.field.get());

    view_window.ask(NativeViewCommand::Unfocus(view));
    assert_eq!(focused(), view_window.hwnd());

    // One that takes no keyboard leaves it to the page, not to the view before.
    let (other, player) = view_window.mount();
    player.takes_no_keyboard.set(true);
    view_window.ask(NativeViewCommand::Focus(view, FocusSide::Start));
    assert_eq!(focused(), view_calls.field.get());
    view_window.ask(NativeViewCommand::Focus(other, FocusSide::Start));
    assert_eq!(focused(), view_window.hwnd());
    view_window.ask(NativeViewCommand::Focus(view, FocusSide::Start));
    assert_eq!(focused(), view_calls.field.get());
    for command in [
        NativeViewCommand::Unfocus(view),
        NativeViewCommand::Focus(other, FocusSide::Start),
    ] {
        (view_window
            .window
            .admit_and_apply(WindowCommand::NativeView(command)))
        .expect("admitted");
    }
    pump();
    assert_eq!(focused(), view_window.hwnd());
}

fn a_closing_win32_window_takes_its_visuals_down() {
    let view_window = ViewWindow::open();
    let (_, view_calls) = view_window.mount();
    let was_gone = Rc::new(Cell::new(false));
    let (gone, view) = (Rc::clone(&was_gone), Rc::clone(&view_calls));
    view_window
        .window
        .handler
        .react_to_close(move || gone.set(view.is_gone.get()));
    view_window.window.close_now();
    assert!(
        was_gone.get(),
        "before the window's handler lets go of its surface"
    );
}
