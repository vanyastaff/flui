//! The pointer input of a window's popups (ADR-0536 §6): the messages of each popup's `HWND`, read
//! into the registry of its window, since a popup is a surface of that window. A pointer going from
//! one to the other keeps its identity, and a press names itself apart from every other of the
//! window.

use flui_foundation::PopupId;
use flui_foundation::geometry::Point;
use flui_platform::{EventTime, PlatformInput};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
    UI::{
        Controls::WM_MOUSELEAVE,
        Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, TME_LEAVE},
        WindowsAndMessaging::{
            WM_CAPTURECHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP,
            WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_POINTERCAPTURECHANGED, WM_POINTERDOWN,
            WM_POINTERENTER, WM_POINTERLEAVE, WM_POINTERUP, WM_POINTERUPDATE, WM_RBUTTONDOWN,
            WM_RBUTTONUP, WM_XBUTTONDOWN, WM_XBUTTONUP, WindowFromPoint,
        },
    },
};

use super::raw::{self, Origin};
use super::{InputWindow, track_leave};
use crate::input::assembly::{Assembled, NativeCancel, NativeSurface, WheelAxis};
use crate::owner::windows::{get_x_lparam, get_y_lparam};

/// A popup of a window, as its input is read.
#[derive(Clone, Copy)]
pub(super) struct PopupInput {
    id: PopupId,
    hwnd: HWND,
    origin: Origin,
}

impl InputWindow {
    /// The popup `id` is on the screen in `hwnd`, its page at `corner` of the client area.
    pub(super) fn popup_opened(&self, id: PopupId, hwnd: HWND, corner: Point<i32>) {
        self.popups.borrow_mut().push(PopupInput {
            id,
            hwnd,
            origin: Origin {
                // Apart from the window's own, which is 0.
                surface: NativeSurface(hwnd.0.addr() as u64),
                corner: POINT {
                    x: corner.x,
                    y: corner.y,
                },
            },
        });
    }

    /// The popup in `hwnd` goes: what is held on it ends as cancelled, and the mouse goes back to
    /// what is under it.
    pub(super) fn popup_closed(&self, hwnd: HWND) {
        let Some(popup) = self.popup(hwnd) else {
            return;
        };
        self.popups.borrow_mut().retain(|kept| kept.hwnd != hwnd);
        // SAFETY: plain calls on the owner thread; the capture is let go of only while this popup
        // holds it.
        unsafe {
            if GetCapture() == hwnd {
                let _ = ReleaseCapture();
            }
        }
        let time = EventTime::from_nanos(self.message_clock.message_time());
        let ended = (self.registry.borrow_mut()).cancel_surface(
            popup.origin.surface,
            time,
            NativeCancel::CaptureLost,
        );
        for input in ended {
            self.delivery.dispatch_popup_input(popup.id, input);
        }
        self.settle_covering();
    }

    fn popup(&self, hwnd: HWND) -> Option<PopupInput> {
        let popups = self.popups.borrow();
        popups.iter().find(|popup| popup.hwnd == hwnd).copied()
    }

    /// The popup under the screen point a wheel message carries. The system sends a wheel to the
    /// window with the keyboard, which a popup never has, unless the user has it scroll what is
    /// under the pointer.
    pub(super) fn popup_under(&self, lparam: LPARAM) -> Option<HWND> {
        if self.popups.borrow().is_empty() {
            return None;
        }
        let point = POINT {
            x: get_x_lparam(lparam),
            y: get_y_lparam(lparam),
        };
        // SAFETY: the point is passed by value; the handle is only compared.
        let under = unsafe { WindowFromPoint(point) };
        self.popup(under).map(|popup| popup.hwnd)
    }

    /// Deliver `input` of `surface`: a popup's to the popup, the rest to the window.
    pub(super) fn deliver_on(&self, surface: NativeSurface, input: PlatformInput) {
        let popup = (self.popups.borrow().iter())
            .find(|popup| popup.origin.surface == surface)
            .map(|popup| popup.id);
        match popup {
            Some(popup) => self.delivery.dispatch_popup_input(popup, input),
            None => self.delivery.dispatch_input(input),
        };
    }

    /// A pointer message of the popup in `hwnd`; `None` for any other message, and for a popup
    /// that went.
    pub(super) fn popup_message(
        &self,
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<LRESULT> {
        let popup = self.popup(hwnd)?;
        let time = self.message_clock.message_time();
        let at = raw::ReadAt {
            origin: popup.origin,
            ..self.read_at(time)
        };
        let surface = popup.origin.surface;
        let inputs: Assembled = match msg {
            // A menu ends the hold of the pointer its window has, so no motion is a locked one's.
            WM_MOUSEMOVE => {
                track_leave(hwnd, TME_LEAVE);
                raw::mouse_move_input(&self.registry, wparam, lparam, at)
            }
            // A window hears of its hover from its host. What a menu highlights goes by the
            // pointer's leave alone.
            WM_MOUSELEAVE => raw::mouse_leave_input(&self.registry, surface, time),
            WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP | WM_MBUTTONDOWN
            | WM_MBUTTONUP | WM_XBUTTONDOWN | WM_XBUTTONUP => {
                let (button, is_down) = raw::button_message(msg, wparam)?;
                if is_down {
                    raw::capture_on_press(hwnd);
                } else {
                    raw::release_capture_after(hwnd, wparam);
                }
                raw::mouse_button_input(&self.registry, button, is_down, wparam, lparam, at)
            }
            WM_POINTERDOWN
            | WM_POINTERUP
            | WM_POINTERUPDATE
            | WM_POINTERENTER
            | WM_POINTERLEAVE
            | WM_POINTERCAPTURECHANGED => {
                let pointer = (wparam.0 & 0xffff) as u32;
                let mouse = raw::is_mouse_pointer(pointer);
                self.pointer_input(hwnd, popup.origin, msg, (pointer, mouse))
            }
            WM_CAPTURECHANGED => {
                raw::capture_changed_input(hwnd, lparam, time, &self.registry, surface).into()
            }
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                let axis = if msg == WM_MOUSEWHEEL {
                    WheelAxis::Vertical
                } else {
                    WheelAxis::Horizontal
                };
                raw::mouse_wheel_input(&self.registry, hwnd, axis, wparam, lparam, at)
                    .into_iter()
                    .collect()
            }
            _ => return None,
        };
        for input in inputs {
            if self.registry.borrow().delivers(&input) {
                self.delivery.dispatch_popup_input(popup.id, input);
            }
        }
        self.settle_covering();
        let of_an_x_button = matches!(msg, WM_XBUTTONDOWN | WM_XBUTTONUP);
        Some(LRESULT(isize::from(of_an_x_button)))
    }

    /// A covering of the window that a press held back is settled once none is open.
    fn settle_covering(&self) {
        if !self.registry.borrow().has_open_press() {
            let hwnd = self.window.hwnd();
            let _ = (self.window).with_context("popup input", |window| {
                window.settle_deferred_covering(hwnd);
            });
        }
    }
}
