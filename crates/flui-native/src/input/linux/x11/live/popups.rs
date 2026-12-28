//! The windows' popups (ADR-0536 §6, §8, §9): what a pointer does on the page of one is the
//! popup's input, a menu a press opened holds the pointer and the keyboard from that press on, and
//! a press past every window of the application takes it away.

use flui_foundation::PressId;
use flui_foundation::geometry::Bounds;
use flui_platform::EventTime;
use x11rb::connection::Connection as _;
use x11rb::protocol::xinput::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    self, ChangeWindowAttributesAux, ConnectionExt as _, GrabMode, GrabStatus,
};

use super::{NativeSurface, Place, State, X11Input, event_mask, surface_of};
use crate::input::assembly::NativeCancel;
use crate::input::event_timestamp_ns;
use crate::input::linux::x11::decode::{XiAction, XiEvent, XiMaster, wheel_button};
use crate::owner::linux::x11::{LoopPopup, PopupGrabRefused};

/// A popup the input hears.
pub(super) struct HeardPopup {
    pub(super) popup: LoopPopup,
    /// The surface its contacts belong to: no window's, whose ids count up from one and never
    /// reach the bit this one has.
    pub(super) surface: NativeSurface,
}

/// A press as the server knows it: what a grab names.
#[derive(Debug, Clone, Copy)]
pub(super) struct ServerPress {
    time: xproto::Timestamp,
    master: XiMaster,
}

impl ServerPress {
    /// The press `event` reports; `None` for an event that begins none.
    pub(super) fn of(event: &XiEvent) -> Option<Self> {
        matches!(event.action, XiAction::ButtonPress | XiAction::TouchBegin).then_some(Self {
            time: event.time.server_ms,
            master: event.master,
        })
    }
}

/// The master devices the popup of X id `xid` holds.
#[derive(Debug, Clone, Copy)]
pub(super) struct PopupGrab {
    xid: xproto::Window,
    pointer: xinput::DeviceId,
    keyboard: xinput::DeviceId,
}

impl State {
    /// The surface X id `xid` is, a window's or one of its popups'.
    pub(super) fn place(&self, xid: xproto::Window) -> Option<Place> {
        let heard = self.popups.get(&xid);
        let target = self
            .windows
            .get(&heard.map_or(xid, |on| on.popup.window.xid))?;
        Some(Place::new(target, heard))
    }

    /// The place whose contacts belong to `surface`.
    pub(super) fn place_of(&self, surface: NativeSurface) -> Option<Place> {
        let mut windows = self.windows.values();
        if let Some(target) = windows.find(|target| surface_of(target.window) == surface) {
            return Some(Place::new(target, None));
        }
        let mut popups = self.popups.values();
        let heard = popups.find(|heard| heard.surface == surface)?;
        let target = self.windows.get(&heard.popup.window.xid)?;
        Some(Place::new(target, Some(heard)))
    }

    /// The X id of the window that `xid` is, or is a popup of.
    pub(super) fn window_under(&self, xid: xproto::Window) -> xproto::Window {
        (self.popups.get(&xid)).map_or(xid, |heard| heard.popup.window.xid)
    }

    /// `event`, reported on X id `xid`, as that surface takes it: on a popup, from the corner of
    /// its page. `None` for what a popup that holds the pointer is told of past its page. A press
    /// there takes the popup away; what else happens there is nobody's here. A contact that began
    /// on the page stays its own wherever it goes.
    pub(super) fn on_surface(&self, xid: xproto::Window, mut event: XiEvent) -> Option<XiEvent> {
        let Some(heard) = self.popups.get(&xid) else {
            return Some(event);
        };
        let page = heard.popup.page;
        event.position.0 -= f64::from(page.origin.x);
        event.position.1 -= f64::from(page.origin.y);
        let along = |at: f64, extent: i32| (0.0..f64::from(extent)).contains(&at);
        let on_page =
            along(event.position.0, page.size.width) && along(event.position.1, page.size.height);
        if heard.popup.pressed_outside.get() {
            return None;
        }
        let takes = on_page
            || self.pointers.is_pressed(heard.surface, &event)
            || (matches!(event.action, XiAction::Leave { .. })
                && self.pointers.is_over(heard.surface, &event));
        if takes {
            return Some(event);
        }
        let presses = match event.action {
            // A press the server makes of a touch comes beside the touch.
            XiAction::ButtonPress => !event.emulated && wheel_button(event.detail).is_none(),
            XiAction::TouchBegin => true,
            _ => false,
        };
        if presses {
            heard.popup.pressed_outside.set(true);
        }
        None
    }
}

impl X11Input {
    /// Hear `popup`, whose window's cursor it shows, and give it the pointer and the keyboard when
    /// `opened_by` is a press the server is still known to have reported.
    pub(super) fn hear_popup(
        &self,
        popup: LoopPopup,
        opened_by: Option<PressId>,
    ) -> Result<(), PopupGrabRefused> {
        let xid = popup.xid;
        let heard = self.with_state(|state| {
            let Ok(raw) = state.popup_surfaces.next() else {
                return false;
            };
            let surface = NativeSurface(raw.get() | 1 << 63);
            let window = popup.window;
            state.popups.insert(xid, HeardPopup { popup, surface });
            if let Some(cursor) = state.shown.get(&window.id).cloned()
                && let Ok(native) = state.native_cursor(&self.connection, &cursor)
            {
                let shows = ChangeWindowAttributesAux::new().cursor(native);
                let _: Result<(), _> = (self.connection.xcb())
                    .change_window_attributes(xid, &shows)
                    .map(x11rb::cookie::VoidCookie::ignore_error);
            }
            true
        });
        if !heard {
            tracing::debug!("a popup past the last surface key takes no input");
            return Ok(());
        }
        self.select(xid);
        let press = opened_by.and_then(|press| self.with_state(|state| state.presses.named(press)));
        press.map_or(Ok(()), |press| self.grab_for_popup(xid, press))
    }

    /// The pointer of `press` and the keyboard paired with it are the popup's, from the time of
    /// that press: a press outside the application is reported to the popup, one on a window of
    /// the application to that window, and the keys to the window that has the focus. A popup that
    /// held them before lets go of them to this one.
    fn grab_for_popup(
        &self,
        xid: xproto::Window,
        press: ServerPress,
    ) -> Result<(), PopupGrabRefused> {
        // A hold a window asked for ends: the server takes one grab of a pointer.
        self.let_go();
        let xcb = self.connection.xcb();
        let pointer = press.master.0;
        let paired = xcb.xinput_xi_query_device(pointer).ok();
        let keyboard = (paired.and_then(|cookie| cookie.reply().ok()))
            .and_then(|reply| {
                (reply.infos.into_iter()).find(|info| {
                    info.deviceid == pointer && info.type_ == xinput::DeviceType::MASTER_POINTER
                })
            })
            .map(|info| info.attachment);
        let keyboard = keyboard.ok_or(PopupGrabRefused)?;
        let grab = |device: xinput::DeviceId, events: &[u16]| {
            let mask: Vec<u32> = event_mask(events).into_iter().map(u32::from).collect();
            let answer = xcb
                .xinput_xi_grab_device(
                    xid,
                    press.time,
                    x11rb::NONE,
                    device,
                    GrabMode::ASYNC,
                    GrabMode::ASYNC,
                    xinput::GrabOwner::OWNER,
                    &mask,
                )
                .ok()
                .and_then(|cookie| cookie.reply().ok());
            let status = answer.map(|reply| reply.status);
            if status != Some(GrabStatus::SUCCESS) {
                tracing::debug!(device, ?status, "the X server refused a menu its grab");
            }
            status == Some(GrabStatus::SUCCESS)
        };
        if !grab(pointer, &self.pointer_events()) {
            return Err(PopupGrabRefused);
        }
        let keys = [xinput::KEY_PRESS_EVENT, xinput::KEY_RELEASE_EVENT];
        let held = PopupGrab {
            xid,
            pointer,
            keyboard,
        };
        let before = self.popup_grab.replace(Some(held));
        if let Some(before) = before.filter(|before| before.pointer != pointer) {
            self.let_go_of_devices(before);
        }
        if !grab(keyboard, &keys) {
            self.popup_grab.set(None);
            self.let_go_of_devices(held);
            return Err(PopupGrabRefused);
        }
        Ok(())
    }

    fn let_go_of_devices(&self, grab: PopupGrab) {
        for device in [grab.keyboard, grab.pointer] {
            let sent = (self.connection.xcb()).xinput_xi_ungrab_device(x11rb::CURRENT_TIME, device);
            if let Err(error) = sent.map(x11rb::cookie::VoidCookie::ignore_error) {
                tracing::debug!(%error, "cannot let go of a device a menu held");
            }
        }
    }

    pub(super) fn move_popup_page(&self, xid: xproto::Window, page: Bounds<i32>) {
        self.with_state(|state| {
            if let Some(heard) = state.popups.get_mut(&xid) {
                heard.popup.page = page;
            }
        });
    }

    /// The popup goes, and with it what was pressed on it: nobody is told of that.
    pub(super) fn forget_popup(&self, xid: xproto::Window) {
        let held = self.popup_grab.get().filter(|grab| grab.xid == xid);
        if let Some(held) = held {
            self.popup_grab.set(None);
            self.let_go_of_devices(held);
        }
        self.with_state(|state| {
            if let Some(heard) = state.popups.remove(&xid) {
                let time = EventTime::from_nanos(event_timestamp_ns());
                drop((state.pointers).cancel_surface(heard.surface, NativeCancel::FocusLost, time));
            }
        });
        if let Err(error) = self.connection.xcb().flush() {
            tracing::debug!(%error, "cannot let go of what a menu held");
        }
    }
}
