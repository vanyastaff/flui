//! The messages of a pointer that are a native view's (ADR-0577 §6): the system finds FLUI's window
//! under the pointer, and the window tells whose it is.

use flui_foundation::geometry::DevicePoint;
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
    Graphics::Gdi::ScreenToClient,
    UI::{
        Controls::WM_MOUSELEAVE,
        Input::KeyboardAndMouse::TME_LEAVE,
        WindowsAndMessaging::{
            DM_POINTERHITTEST, POINTER_MESSAGE_FLAG_INCONTACT, WM_CAPTURECHANGED, WM_LBUTTONDOWN,
            WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE,
            WM_MOUSEWHEEL, WM_POINTERCAPTURECHANGED, WM_POINTERDOWN, WM_POINTERENTER,
            WM_POINTERLEAVE, WM_POINTERUP, WM_POINTERUPDATE, WM_RBUTTONDOWN, WM_RBUTTONUP,
            WM_XBUTTONDOWN, WM_XBUTTONUP,
        },
    },
};

use super::{InputWindow, caption, raw, track_leave};
use crate::input::view_routes::{PointerKey, PointerStep, Route, Whose};
use crate::owner::windows::{PointerNews, window_chrome};

/// The buttons of the mouse in the first argument of its messages (`MK_LBUTTON` and its kin).
const BUTTONS: usize = 0x0001 | 0x0002 | 0x0010 | 0x0020 | 0x0040;

/// What `message` says a pointer did; `None` for one that says nothing of any.
fn step(message: u32, wparam: WPARAM) -> Option<PointerStep> {
    let holds_more = wparam.0 & BUTTONS != 0;
    Some(match message {
        WM_MOUSEMOVE => PointerStep::Moves {
            is_down: holds_more,
        },
        WM_POINTERUPDATE | WM_POINTERENTER => PointerStep::Moves {
            is_down: (wparam.0 >> 16) as u32 & POINTER_MESSAGE_FLAG_INCONTACT != 0,
        },
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN | WM_POINTERDOWN => {
            PointerStep::Presses
        }
        WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP | WM_XBUTTONUP => {
            PointerStep::Releases { holds_more }
        }
        WM_POINTERUP => PointerStep::Releases { holds_more: false },
        WM_MOUSELEAVE | WM_POINTERLEAVE => PointerStep::Goes,
        WM_CAPTURECHANGED | WM_POINTERCAPTURECHANGED => PointerStep::Loses,
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL | DM_POINTERHITTEST => PointerStep::Asks,
        _ => return None,
    })
}

/// What `message` says of a pointer; `None` for one that says nothing of any.
fn news(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<PointerNews> {
    let step = step(message, wparam)?;
    if message == WM_CAPTURECHANGED && lparam.0 == hwnd.0 as isize {
        // Captured again by the window that has it.
        return None;
    }
    let is_numbered = matches!(
        message,
        WM_POINTERUPDATE
            | WM_POINTERENTER
            | WM_POINTERDOWN
            | WM_POINTERUP
            | WM_POINTERLEAVE
            | WM_POINTERCAPTURECHANGED
            | DM_POINTERHITTEST
    );
    let number = (wparam.0 & 0xffff) as u32;

    let mut at = match message {
        // The other argument of these is a window, or nothing.
        WM_MOUSELEAVE | WM_CAPTURECHANGED | WM_POINTERCAPTURECHANGED => None,
        // The system asks of a contact by its number alone.
        DM_POINTERHITTEST => raw::pointer_position(number),
        _ => Some(POINT {
            x: i32::from((lparam.0 & 0xffff) as u16 as i16),
            y: i32::from(((lparam.0 >> 16) & 0xffff) as u16 as i16),
        }),
    };
    let is_on_the_screen = is_numbered || matches!(message, WM_MOUSEWHEEL | WM_MOUSEHWHEEL);
    if is_on_the_screen
        && let Some(place) = &mut at
        // SAFETY: `place` is a live local the call reads and writes.
        && !unsafe { ScreenToClient(hwnd, place) }.as_bool()
    {
        at = None;
    }
    Some(PointerNews {
        pointer: if !is_numbered {
            PointerKey::Mouse
        } else if raw::is_mouse_pointer(number) {
            PointerKey::NumberedMouse(number)
        } else {
            PointerKey::Contact(number)
        },
        step,
        at: at.map(|at| DevicePoint::new(at.x, at.y)),
        message,
        wparam,
        lparam,
    })
}

/// The message was a native view's, which answered it so: `None` leaves it to the default
/// procedure.
pub(super) struct OfAView(pub(super) Option<LRESULT>);

impl InputWindow {
    /// Hands a message to the native view whose pointer it is; `None` where it is the page's, a
    /// turn of the wheel too that the view has no use for.
    pub(super) fn view_takes(
        &self,
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<OfAView> {
        let news = news(hwnd, message, wparam, lparam)?;
        let is_wheel = matches!(message, WM_MOUSEWHEEL | WM_MOUSEHWHEEL);
        if is_wheel && self.popup_under(lparam).is_some() {
            return None;
        }
        let chrome = window_chrome()?;
        let route = chrome.whose_pointer(self.window, &news)?;
        let is_the_pages = route.to == Whose::Page;
        if !is_the_pages {
            // As for the page, before code of the view's, which may run a loop of its own inside
            // the call and see the end of the press there.
            self.settle_pointer(hwnd, &news, route);
        }
        let answer = chrome.tell_views(self.window, &news, route);
        // A turn the view has no use for goes on to the page, as Win32 sends it on to the window
        // around the one that has none.
        let is_over = !is_the_pages && (answer.is_some() || !is_wheel);
        is_over.then_some(OfAView(answer))
    }

    /// What the window does itself about a pointer that is not the page's.
    fn settle_pointer(&self, hwnd: HWND, news: &PointerNews, route: Route) {
        // First, as code of the page's hears of the rest. The window hears of the release of a
        // press wherever it comes.
        if news.pointer == PointerKey::Mouse {
            match news.step {
                PointerStep::Presses => raw::capture_on_press(hwnd),
                PointerStep::Releases { .. } => raw::release_capture_after(hwnd, news.wparam),
                PointerStep::Moves { .. } => track_leave(hwnd, TME_LEAVE),
                PointerStep::Goes | PointerStep::Loses | PointerStep::Asks => {}
            }
        }
        if news.pointer.is_mouse() && !matches!(news.step, PointerStep::Asks | PointerStep::Loses) {
            // Over a view the mouse is over the window as well.
            self.set_hovered(news.step != PointerStep::Goes);
        }
        if route.left == Some(Whose::Page) {
            self.end_caption_hover(
                hwnd,
                match news.pointer {
                    PointerKey::Mouse => caption::CaptionPointer::Mouse,
                    PointerKey::NumberedMouse(number) | PointerKey::Contact(number) => {
                        caption::CaptionPointer::Pointer(number)
                    }
                },
            );
        }
    }
}
