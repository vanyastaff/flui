//! The surfaces of the windows' popups (ADR-0536 §6): what the pointer, a touch or a pen does on
//! one is the popup's input, delivered through its window.

use std::num::NonZeroU64;

use flui_foundation::PopupId;
use wayland_client::protocol::wl_surface::WlSurface;

use super::{SeatEvent, Shared, arrival, surface_key};
use crate::input::assembly::NativeSurface;
use crate::owner::linux::wayland::SeatPopup;

/// A popup of a window the input delivers to.
pub(super) struct AttachedPopup {
    pub(super) id: PopupId,
    pub(super) key: NativeSurface,
    surface: WlSurface,
    /// It took the pointer and the keyboard.
    pub(super) grabs: bool,
}

/// The surface a pointer, a touch or a pen is on.
#[derive(Clone, Copy)]
pub(super) struct PointedSurface {
    /// The surface its events are assembled for: a window's or a popup's.
    pub(super) surface: NativeSurface,
    /// The window's own, whose cursor a pointer there shows.
    pub(super) window: NativeSurface,
}

/// The key of the popup's surface numbered `raw`, which no window has: their ids count up from
/// one, and this is past half of what they could reach.
const fn popup_key(raw: NonZeroU64) -> NativeSurface {
    NativeSurface(raw.get() | 1 << 63)
}

impl Shared {
    /// The surface `surface` is, where it is a window's or one of its popups'.
    pub(super) fn pointed_surface(&self, surface: &WlSurface) -> Option<PointedSurface> {
        self.windows.borrow().iter().find_map(|window| {
            let key = surface_key(window.id);
            let mut popups = window.popups.iter();
            let on = if window.surface == *surface {
                key
            } else {
                popups.find(|popup| popup.surface == *surface)?.key
            };
            Some(PointedSurface {
                surface: on,
                window: key,
            })
        })
    }

    /// The surface of the window that popup `surface` is of; `None` for any other surface.
    pub(super) fn window_surface(&self, surface: &WlSurface) -> Option<WlSurface> {
        let windows = self.windows.borrow();
        let mut windows = windows.iter();
        let of =
            windows.find(|window| (window.popups.iter()).any(|popup| popup.surface == *surface));
        Some(of?.surface.clone())
    }

    pub(super) fn attach_popup(&self, popup: SeatPopup) {
        let Ok(raw) = self.popup_keys.borrow_mut().next() else {
            tracing::debug!("a popup past the last surface key takes no input");
            return;
        };
        let key = popup_key(raw);
        let mut windows = self.windows.borrow_mut();
        let Some(window) = windows.iter_mut().find(|held| held.id == popup.window) else {
            return;
        };
        window.popups.push(AttachedPopup {
            id: popup.id,
            key,
            surface: popup.surface,
            grabs: popup.grabs,
        });
        drop(windows);
        let mut delivering = self.delivering.borrow_mut();
        delivering.assembly.set_surface_origin(key, popup.corner);
    }

    pub(super) fn detach_popup(&self, surface: &WlSurface) {
        let gone = self.windows.borrow_mut().iter_mut().find_map(|window| {
            let mut popups = window.popups.iter();
            let at = popups.position(|popup| popup.surface == *surface)?;
            Some(window.popups.remove(at))
        });
        if let Some(gone) = gone {
            self.popup_gone(&gone);
        }
    }

    /// The surface of `popup` goes: no pointer is on it any more.
    pub(super) fn popup_gone(&self, popup: &AttachedPopup) {
        for pointer in (self.objects.borrow_mut().seats.iter_mut())
            .filter_map(|seat| seat.pointer.as_mut())
            .filter(|pointer| pointer.focus_surface.as_ref() == Some(&popup.surface))
        {
            pointer.focus = None;
            pointer.focus_surface = None;
        }
        self.record_seat(arrival(None), SeatEvent::SurfaceGone(popup.key));
    }
}
