//! A window's popups in windows of their own (ADR-0536 §5, §6, §8, §9): each an owned `WS_POPUP` at
//! the place the frame gave its page, which never takes the activation, so the keyboard stays with
//! its window.
//!
//! When each opens, moves and goes is the rule of every host that places popups itself
//! (`window::popups`). They are settled by a message the window posts itself ([`SETTLE_POPUPS`]),
//! between two methods of the handler. Win32 has no grab that names a press outside every window,
//! and needs none: such a press deactivates the application, and one on the system's frame of the
//! window is a message of it.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::geometry::{Bounds, DevicePixelRatio, Point};
use flui_foundation::panic::FirstPanic;
use flui_platform::popup::{PopupArea, PopupCommand, PopupDismissal, PopupShow};
use flui_platform::{CursorGrab, DisplaySnapshot, SurfaceTarget};
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawDisplayHandle,
    RawWindowHandle, Win32WindowHandle, WindowHandle, WindowsDisplayHandle,
};
use windows::Win32::UI::Accessibility::UiaRootObjectId;
use windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
use windows::Win32::{
    Foundation::{
        ERROR_CLASS_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
    },
    Graphics::{
        Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
        Gdi::{ClientToScreen, HBRUSH, PtInRect, ScreenToClient},
    },
    System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
    UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, GW_HWNDNEXT, GW_OWNER, GWL_EXSTYLE,
        GWLP_HWNDPARENT, GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId,
        HCURSOR, HICON, HTCLIENT, HTTRANSPARENT, IsWindowVisible, MA_NOACTIVATE, OBJID_CLIENT,
        PA_NOACTIVATE, RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOZORDER,
        SendMessageW, SetWindowLongPtrW, SetWindowPos, ShowWindow, WINDOW_EX_STYLE, WM_APP,
        WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND, WM_GETOBJECT, WM_LBUTTONDOWN, WM_MBUTTONDOWN,
        WM_MOUSEACTIVATE, WM_NCHITTEST, WM_POINTERACTIVATE, WM_POINTERDOWN, WM_RBUTTONDOWN,
        WM_SETCURSOR, WM_XBUTTONDOWN, WNDCLASS_STYLES, WNDCLASSW, WS_EX_NOACTIVATE,
        WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    },
};
use windows::core::{PCWSTR, w};

use super::layers::LayerComposer;
use super::native_views::composition_of;
use super::proc::{WindowContext, with_window_context};
use crate::owner::panic_boundary::{self, AfterPanic};
use crate::owner::window_delivery::{NativeFate, Retirement, WindowDelivery};
use crate::owner::windows::{
    WindowRef, WindowStep, around_window_message, get_x_lparam, get_y_lparam, window_inputs,
};
use crate::window::popups::{self, PopupHost, PopupPosition};

/// Posted by a window whose popups are to be brought up to date ([`WindowContext::owe_popups`]).
pub(crate) const SETTLE_POPUPS: u32 = WM_APP + 7;

/// The class of every popup's window, whose procedure is [`popup_proc`].
const POPUP_CLASS_NAME: PCWSTR = w!("FluiPopupClass");

/// How far down the desktop's windows a press on a shadow looks for the one under it: their order may
/// change meanwhile, which could lead in a circle.
const MOST_WINDOWS: usize = 1024;

pub(crate) type Popups = popups::Popups<Rc<PopupWindow>>;

impl WindowContext {
    /// The window takes a command about a popup.
    pub(super) fn ask_popup(&self, hwnd: HWND, command: PopupCommand) {
        popups::ask(
            &OnWindow {
                context: self,
                hwnd,
            },
            command,
        );
    }

    /// Something of the window changed, which its popups follow.
    pub(super) fn schedule_popup_update(&self) {
        if self.popups.is_shown() {
            self.popup_post.ask();
        }
    }

    /// [`SETTLE_POPUPS`] arrived.
    pub(super) fn settle_popups(&self) {
        self.popup_post.taken();
        let window = WindowRef::new(HWND(self.popup_post.hwnd as *mut _), self.identity);
        self.delivery.between_methods(move || {
            window.with_context("settle popups", |context| {
                let mut failure = FirstPanic::new();
                let hwnd = window.hwnd();
                popups::settle(&OnWindow { context, hwnd }, &mut failure);
                failure.resume();
            });
        });
    }

    /// The window closes, and its popups before it.
    pub(super) fn close_popups(&self, hwnd: HWND, failure: &mut FirstPanic) {
        popups::take_all(
            &OnWindow {
                context: self,
                hwnd,
            },
            failure,
        );
    }

    /// The user pressed where no window of FLUI's hears it as a press: the menus of every window of
    /// the application go at the owner's turn.
    pub(super) fn pressed_outside_popups(&self) {
        self.each_window("press outside the popups", |context, _| {
            if context.popups.press_outside() {
                context.popup_post.ask();
            }
        });
    }

    /// Run `with` on every window of the application, this one included.
    fn each_window(&self, why: &'static str, with: impl Fn(&WindowContext, HWND)) {
        for hwnd in self.window_handles() {
            let _ = with_window_context(hwnd, why, |context| with(context, hwnd));
        }
    }

    fn window_handles(&self) -> Vec<HWND> {
        let windows = self.windows.upgrade();
        windows.map_or_default(|windows| windows.handles())
    }

    /// A message of the popup in `hwnd`, with its arguments as Win32 delivered them; `None` for
    /// one the default procedure answers.
    fn popup_message(
        &self,
        window: HWND,
        hwnd: HWND,
        (msg, wparam, lparam): (u32, WPARAM, LPARAM),
    ) -> Option<LRESULT> {
        let (id, popup) = self.popups.find(|popup| popup.hwnd == hwnd)?;
        match msg {
            WM_NCHITTEST => Some(popup.hit_test(screen_point(lparam))),
            WM_SETCURSOR if (lparam.0 as u32 & 0xffff) == HTCLIENT => {
                self.show_cursor().then_some(LRESULT(1))
            }
            // Taken away by another than FLUI, which destroys a popup only once it is forgotten.
            WM_DESTROY => {
                popup.gone.start();
                let _ = popup.gone.settle();
                let on = OnWindow {
                    context: self,
                    hwnd: window,
                };
                let mut failure = FirstPanic::new();
                popups::dismiss(&on, id, PopupDismissal::System, &mut failure);
                failure.resume();
                Some(LRESULT(0))
            }
            _ if popup.press_off_the_page(msg, lparam) => {
                self.pressed_outside_popups();
                Some(LRESULT(0))
            }
            _ => window_inputs()?.popup_message(
                WindowRef::new(window, self.identity),
                hwnd,
                msg,
                wparam,
                lparam,
            ),
        }
    }
}

/// Where a popup of a window at `scale` may go, whose client area starts at the desktop's pixel
/// `client`; inside the window for one that has no such place.
pub(super) fn popup_area(
    desktop: &DisplaySnapshot,
    client: Option<Point<i32>>,
    scale: DevicePixelRatio,
) -> PopupArea {
    client.map_or(PopupArea::Inside, |client| {
        crate::window::work_areas::popup_area(Some(desktop), client, scale)
    })
}

/// Where the client area of `hwnd` starts on the desktop, in device pixels.
pub(super) fn client_origin(hwnd: HWND) -> Option<Point<i32>> {
    let mut origin = POINT::default();
    // SAFETY: `origin` is a live, writable local; a stale handle fails the call.
    let converted = unsafe { ClientToScreen(hwnd, &raw mut origin) };
    converted.as_bool().then(|| Point::new(origin.x, origin.y))
}

/// The point a message carries in screen coordinates.
fn screen_point(lparam: LPARAM) -> POINT {
    POINT {
        x: get_x_lparam(lparam),
        y: get_y_lparam(lparam),
    }
}

/// A window with its handle, which its context does not hold.
struct OnWindow<'a> {
    context: &'a WindowContext,
    hwnd: HWND,
}

impl OnWindow<'_> {
    fn window(&self) -> WindowRef {
        WindowRef::new(self.hwnd, self.context.identity)
    }

    /// A menu ends the hold of the pointer a window of the application has, this one or another:
    /// a pointer that may not leave the window would not reach it.
    fn free_the_pointer(&self) {
        self.context
            .each_window("free the pointer", |context, hwnd| {
                if context.cursor_grab() != CursorGrab::None {
                    context.let_pointer_go(hwnd);
                    context.publish_window_state(hwnd);
                }
            });
    }
}

impl PopupHost for OnWindow<'_> {
    type Native = Rc<PopupWindow>;

    fn popups(&self) -> &Popups {
        &self.context.popups
    }

    fn delivery(&self) -> &WindowDelivery {
        &self.context.delivery
    }

    fn is_on_screen(&self) -> bool {
        // SAFETY: a plain query, which a stale handle answers false.
        let shown = || unsafe { IsWindowVisible(self.hwnd) }.as_bool();
        !self.is_closed() && !self.context.mode.get().is_minimized() && shown()
    }

    fn is_closed(&self) -> bool {
        self.context.retiring.get()
    }

    fn owe_popups(&self) {
        self.context.popup_post.ask();
    }

    fn content(&self) -> Option<(Point<i32>, DevicePixelRatio)> {
        Some((client_origin(self.hwnd)?, self.context.scale.ratio()))
    }

    /// The desktop window manager blends every window.
    fn blends_popups(&self) -> bool {
        true
    }

    fn open_popup(
        &self,
        show: &PopupShow,
        position: PopupPosition,
    ) -> Option<(Rc<PopupWindow>, bool)> {
        // A press opened it, and the user went to another application meanwhile: nothing would tell
        // of a press there any more.
        // SAFETY: a plain query of this thread's active window.
        if show.opened_by.is_some() && unsafe { GetActiveWindow() }.is_invalid() {
            return None;
        }
        // Before there is a window to forget: what hears of it may close this one, or panic.
        self.free_the_pointer();
        if !self.is_on_screen() {
            return None;
        }
        let popup = PopupWindow::try_new(self.hwnd, position)
            .inspect_err(|error| tracing::warn!(%error, "Win32 made no window for a popup"))
            .ok()?;
        if self.context.out_of_captures.get() {
            popup.exclude_from_capture(true);
        }
        if let Some(input) = window_inputs() {
            input.popup_opened(self.window(), show.id, popup.hwnd, position.page.origin);
        }
        let step = WindowStep::PopupOpened(popup.hwnd);
        // Contained, as nothing would forget the popup that is made by now.
        panic_boundary::contain_owner_callback(|| self.context.step(self.hwnd, step));
        // SAFETY: the popup was just made on this thread; no pointer is passed.
        let _was_visible = unsafe { ShowWindow(popup.hwnd, SW_SHOWNOACTIVATE) };
        Some((Rc::new(popup), true))
    }

    fn move_popup(&self, popup: &Rc<PopupWindow>, position: PopupPosition) -> bool {
        popup.position.set(position);
        let Bounds { origin, size } = position.surface;
        // SAFETY: plain numbers for a popup of this thread; a stale handle fails the call.
        let moved = unsafe {
            SetWindowPos(
                popup.hwnd,
                None,
                origin.x,
                origin.y,
                size.width,
                size.height,
                SWP_NOACTIVATE | SWP_NOZORDER,
            )
        };
        moved.is_ok()
    }

    /// The user alone takes one away, by a press outside (`Popups::press_outside`).
    fn taken_away(&self, _: &Rc<PopupWindow>) -> Option<PopupDismissal> {
        None
    }

    fn popup_target(&self, popup: &Rc<PopupWindow>) -> Arc<dyn SurfaceTarget> {
        Arc::new(PopupTarget {
            hwnd: popup.hwnd.0.addr(),
            popup: popup.gone.clone(),
            window: self.context.delivery.retirement(),
            composer: Arc::clone(self.context.native_views.composer()),
        })
    }

    fn hide_popup(&self, popup: &Rc<PopupWindow>, failure: &mut FirstPanic) {
        if let Some(input) = window_inputs() {
            failure.contain(|| input.popup_closed(self.window(), popup.hwnd));
        }
        failure.contain(|| {
            let step = WindowStep::PopupHidden(popup.hwnd);
            self.context.step(self.hwnd, step);
        });
        // SAFETY: a popup of this thread, or a stale handle, which the call refuses.
        let _was_visible = unsafe { ShowWindow(popup.hwnd, SW_HIDE) };
    }

    fn release_popup(&self, popup: Rc<PopupWindow>) {
        // A renderer that draws inside a method of the handler lets go of the surface as that method
        // returns, so the window under it goes after.
        (self.context.delivery).between_methods(move || popup.end());
    }
}

/// The Win32 window of a popup.
pub(crate) struct PopupWindow {
    hwnd: HWND,
    position: Cell<PopupPosition>,
    /// What the targets of its surface read; started before the window is destroyed.
    gone: Retirement,
}

impl PopupWindow {
    /// A popup of `owner` at `position`, hidden.
    fn try_new(owner: HWND, position: PopupPosition) -> windows::core::Result<Self> {
        register_class()?;
        let Bounds { origin, size } = position.surface;
        // Above a window kept above the others, it is one too.
        // SAFETY: a plain style query of the owner.
        let owner_style = unsafe { GetWindowLongPtrW(owner, GWL_EXSTYLE) } as u32;
        let topmost = WINDOW_EX_STYLE(owner_style & WS_EX_TOPMOST.0);
        // No redirection bitmap: it would be drawn, opaque, under a page's transparent shadow.
        let style = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP | topmost;
        // SAFETY: the class is registered, its name a string of the program's; the owner is a live
        // window of this thread, and no parameter is passed on to the procedure.
        let hwnd = unsafe {
            CreateWindowExW(
                style,
                POPUP_CLASS_NAME,
                PCWSTR::null(),
                WS_POPUP,
                origin.x,
                origin.y,
                size.width,
                size.height,
                Some(owner),
                None,
                Some(GetModuleHandleW(None)?.into()),
                None,
            )
        }?;
        Ok(Self {
            hwnd,
            position: Cell::new(position),
            gone: Retirement::default(),
        })
    }

    /// Keep it out of captures as its window is; what refuses that is said of the window.
    pub(super) fn exclude_from_capture(&self, excluded: bool) {
        let _refused_as_the_window_was = super::capture::exclude(self.hwnd, excluded);
    }

    /// Destroy the window, or keep it for a renderer that did not let go of its surface.
    fn end(&self) {
        if self.gone.is_retired() {
            // The system destroys it now.
            return;
        }
        self.gone.start();
        // SAFETY: a popup of this thread; no pointer is passed. A handle the system destroyed
        // meanwhile fails the call.
        unsafe {
            match self.gone.settle() {
                NativeFate::Destroy => {
                    if let Err(error) = DestroyWindow(self.hwnd) {
                        tracing::debug!(%error, "a popup's window was gone");
                    }
                }
                // Hidden already; without its owner it outlives the window.
                NativeFate::Keep => {
                    let _owner = SetWindowLongPtrW(self.hwnd, GWLP_HWNDPARENT, 0);
                }
            }
        }
    }

    /// What `at` on the screen is on: the page, or the room for its shadow, where a press goes on
    /// to the window under it. The system looks for that one among the windows of the thread alone,
    /// past any other, so where one of another application is next under it the popup takes the press
    /// itself ([`Self::press_off_the_page`]).
    fn hit_test(&self, at: POINT) -> LRESULT {
        let PopupPosition { surface, page } = self.position.get();
        let on_surface = POINT {
            x: at.x.saturating_sub(surface.origin.x),
            y: at.y.saturating_sub(surface.origin.y),
        };
        if holds(page, on_surface) || !of_this_thread(self.hwnd, at) {
            LRESULT(HTCLIENT as isize)
        } else {
            LRESULT(HTTRANSPARENT as isize)
        }
    }

    /// Whether `msg` is a press on the popup's window and not on its page.
    fn press_off_the_page(&self, msg: u32, lparam: LPARAM) -> bool {
        let mut at = screen_point(lparam);
        match msg {
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN => {}
            WM_POINTERDOWN => {
                // SAFETY: `at` is a live, writable local.
                let _ = unsafe { ScreenToClient(self.hwnd, &raw mut at) };
            }
            _ => return false,
        }
        !holds(self.position.get().page, at)
    }
}

/// Whether the window the user sees at `at` under `above` is of this thread.
fn of_this_thread(above: HWND, at: POINT) -> bool {
    // SAFETY: plain queries of windows any program may have; a handle gone meanwhile fails them.
    let mut under = std::iter::successors(Some(above), |&window| unsafe {
        GetWindow(window, GW_HWNDNEXT).ok()
    })
    .skip(1)
    .take(MOST_WINDOWS);
    under
        .find(|&window| is_seen(window, at))
        .is_some_and(|window| {
            // SAFETY: as above; no process id is asked for.
            unsafe { GetWindowThreadProcessId(window, None) == GetCurrentThreadId() }
        })
}

/// Whether `window` shows at `at` and takes the pointer there.
fn is_seen(window: HWND, at: POINT) -> bool {
    let mut area = RECT::default();
    let mut cloaked = 0_u32;
    // SAFETY: `area` and `cloaked` are live, writable locals of the sizes the calls are given; a stale
    // handle fails them.
    unsafe {
        let _shown_where_unanswered = DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        );
        cloaked == 0
            && IsWindowVisible(window).as_bool()
            && GetWindowLongPtrW(window, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT.0 == 0
            && GetWindowRect(window, &raw mut area).is_ok()
            && PtInRect(&raw const area, at).as_bool()
    }
}

/// Whether `at` is in `area`.
fn holds(area: Bounds<i32>, at: POINT) -> bool {
    let inside =
        |at: i32, start: i32, length: i32| (start..start.saturating_add(length)).contains(&at);
    inside(at.x, area.origin.x, area.size.width) && inside(at.y, area.origin.y, area.size.height)
}

/// Register the class of the popups' windows, which the process keeps: one already registered is
/// this very one, as nothing else in the program uses its name.
fn register_class() -> windows::core::Result<()> {
    // SAFETY: `popup_proc` has the signature of a `WNDPROC`; the class names a string of the
    // program's, and `class` is a whole, live local the call reads.
    unsafe {
        let class = WNDCLASSW {
            style: WNDCLASS_STYLES(0),
            lpfnWndProc: Some(popup_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: GetModuleHandleW(None)?.into(),
            hIcon: HICON::default(),
            // The cursor of its window, set at each move (`WM_SETCURSOR`).
            hCursor: HCURSOR::default(),
            hbrBackground: HBRUSH::default(),
            lpszMenuName: PCWSTR::null(),
            lpszClassName: POPUP_CLASS_NAME,
        };
        if RegisterClassW(&raw const class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
            return Err(windows::core::Error::from_thread());
        }
    }
    Ok(())
}

/// The window procedure of every popup.
///
/// # Safety
///
/// Called by Win32 for a window of [`POPUP_CLASS_NAME`], on the thread that made it.
unsafe extern "system" fn popup_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    panic_boundary::os_entry(
        "a popup's window procedure",
        (msg, hwnd),
        AfterPanic::Abort,
        || {
            around_window_message(msg, wparam, || {
                answer(hwnd, msg, wparam, lparam).unwrap_or_else(|| {
                    // SAFETY: the message as Win32 delivered it.
                    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
                })
            })
        },
    )
}

fn answer(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    match msg {
        // The window keeps the activation and the keyboard, whatever the user presses with.
        WM_MOUSEACTIVATE => return Some(LRESULT(MA_NOACTIVATE as isize)),
        WM_POINTERACTIVATE => return Some(LRESULT(PA_NOACTIVATE as isize)),
        WM_ERASEBKGND => return Some(LRESULT(1)),
        // It is drawn at the scale of its window, whatever monitor it is on.
        WM_DPICHANGED => return Some(LRESULT(0)),
        _ => {}
    }
    // SAFETY: a plain query of the popup the message is for.
    let owner = unsafe { GetWindow(hwnd, GW_OWNER) }.ok()?;
    if msg == WM_GETOBJECT {
        // The page is in the tree of its window, whose bridge answers for it.
        let object = lparam.0 as i32;
        return (object == UiaRootObjectId || object == OBJID_CLIENT.0).then(|| {
            // SAFETY: the message as Win32 delivered it, for a window of this thread, whose
            // procedure answers it at once.
            unsafe { SendMessageW(owner, msg, Some(wparam), Some(lparam)) }
        });
    }
    with_window_context(owner, "popup message", |context| {
        context.popup_message(owner, hwnd, (msg, wparam, lparam))
    })
    .flatten()
}

/// What a renderer draws a popup's page through. A popup's frames are paced by its window's.
#[derive(Debug)]
struct PopupTarget {
    /// The address of the handle, which any thread may hold.
    hwnd: usize,
    popup: Retirement,
    window: Retirement,
    composer: Arc<LayerComposer>,
}

impl PopupTarget {
    fn hwnd(&self) -> Option<HWND> {
        let gone = self.popup.is_retired() || self.window.is_retired();
        (!gone).then(|| HWND(std::ptr::without_provenance_mut(self.hwnd)))
    }
}

impl HasWindowHandle for PopupTarget {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let hwnd = self.hwnd().ok_or(HandleError::Unavailable)?;
        let address = std::num::NonZeroIsize::new(hwnd.0 as isize);
        let mut handle = Win32WindowHandle::new(address.ok_or(HandleError::Unavailable)?);
        // SAFETY: the handle of the program itself; no pointer is passed.
        let program = unsafe { GetModuleHandleW(None) }.map_err(|_| HandleError::Unavailable)?;
        handle.hinstance = std::num::NonZeroIsize::new(program.0 as isize);
        // SAFETY: an `HWND` names a window and is no pointer: one destroyed after the check above
        // makes later calls fail, and the renderer is told to let go of the surface before.
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(handle)) })
    }
}

impl HasDisplayHandle for PopupTarget {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        self.hwnd().ok_or(HandleError::Unavailable)?;
        let handle = RawDisplayHandle::Windows(WindowsDisplayHandle::new());
        // SAFETY: the handle has no fields.
        Ok(unsafe { DisplayHandle::borrow_raw(handle) })
    }
}

impl SurfaceTarget for PopupTarget {
    /// The compositor, so that no present waits for a popup of its own.
    fn frame_pacing(&self) -> flui_platform::FramePacing {
        flui_platform::FramePacing::Compositor
    }

    fn pre_present_notify(
        &self,
        _: Option<flui_foundation::FrameStamp>,
        _: flui_platform::SwapChainStatistics,
    ) {
    }

    fn layers(&self) -> Option<Box<dyn flui_platform::SurfaceLayers>> {
        match composition_of(self.hwnd()?, Arc::clone(&self.composer)).layers() {
            Ok(layers) => Some(Box::new(layers)),
            Err(error) => {
                tracing::warn!(%error, "a popup's swap chains go on its window itself");
                None
            }
        }
    }

    fn keep_past_close(&self) {
        let _first = self.popup.keep_past_close();
    }
}
