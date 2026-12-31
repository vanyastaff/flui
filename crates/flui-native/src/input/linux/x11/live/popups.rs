//! The windows' popups (ADR-0536 §6, §8, §9): what a pointer does on the page of one is the
//! popup's input, a menu a press opened holds the pointer and the keyboard from that press on, and
//! a press past every window of the application takes it away.

use std::rc::Rc;

use flui_foundation::PressId;
use flui_foundation::geometry::Bounds;
use flui_platform::EventTime;
use flui_platform::input::keyboard::KeyEvent;
use flui_platform::popup::PopupDismissal;
use x11rb::connection::Connection as _;
use x11rb::protocol::xinput::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    self, ChangeWindowAttributesAux, ConnectionExt as _, GrabMode, GrabStatus,
};

use super::{
    Delivery, NativeSurface, Place, State, X11Input, event_mask, for_every_window, surface_of,
};
use crate::input::assembly::NativeCancel;
use crate::input::event_timestamp_ns;
use crate::input::linux::x11::decode::{XiAction, XiEvent, XiMaster, wheel_button};
use crate::owner::linux::x11::{LoopPopup, PopupGrabRefused};
use crate::owner::window_delivery::WindowDelivery;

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
    /// The master pointer, or the master keyboard of a key.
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
    /// The server time it was taken at.
    time: xproto::Timestamp,
}

/// Where a master pointer's buttons were pressed and are held.
pub(super) struct HeldPress {
    pub(super) xid: xproto::Window,
    /// The corner of that X window on the root window at the press.
    pub(super) corner: (f64, f64),
    pub(super) press: XiEvent,
}

/// The device the server did not give, and its answer.
type GrabRefusal = (xinput::DeviceId, Option<GrabStatus>);

/// The later of two server times, which wrap within 50 days.
fn later(one: xproto::Timestamp, other: xproto::Timestamp) -> xproto::Timestamp {
    if other.wrapping_sub(one) < 1 << 31 {
        other
    } else {
        one
    }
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
        if heard.popup.taken_away.get().is_some() {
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
        if presses && self.popup_grabs.iter().any(|grab| grab.xid == xid) {
            heard
                .popup
                .taken_away
                .set(Some(PopupDismissal::PressOutside));
        }
        None
    }

    /// What `event` delivers on the surface of X id `xid`, whose corner is at `corner` of the root
    /// window.
    pub(super) fn hear_pointer(
        &mut self,
        xid: xproto::Window,
        corner: (f64, f64),
        event: XiEvent,
    ) -> Vec<(Rc<WindowDelivery>, Delivery)> {
        let Some((place, event)) = self.place(xid).zip(self.on_surface(xid, event)) else {
            return Vec::new();
        };
        let decoded = self.pointers.event(place.surface, place.scale, &event);
        if let Some(press) = ServerPress::of(&event) {
            self.presses
                .name(decoded.inputs.iter().map(|(_, input)| input), press);
        }
        if event.action == XiAction::ButtonPress && self.pointers.is_pressed(place.surface, &event)
        {
            let press = event.clone();
            let held = HeldPress { xid, corner, press };
            self.held_presses.insert(event.master, held);
        }
        // An enter is heard before the input it starts, a leave after
        // what ends the contact.
        let mut out = Vec::new();
        if decoded.hover == Some(true) {
            out.extend(place.hover(true));
        }
        for (target_surface, input) in decoded.inputs {
            // A master's first pinch or swipe makes its touchpad a device (`None`).
            // Cross-surface events (`Leave`, swipe/pinch `Cancel`) route back to their own surface.
            match target_surface {
                None => out.extend(for_every_window(&self.windows, input)),
                Some(surface) if surface == place.surface => out.push(place.input(input)),
                Some(surface) => {
                    if let Some(target) = self.place_of(surface) {
                        out.push(target.input(input));
                    }
                }
            }
        }
        if decoded.hover == Some(false) {
            out.extend(place.hover(false));
        }
        out
    }

    /// `event`, reported on X id `xid` whose corner is at `corner` of the root window, on the
    /// surface it is of: while a button is held, the one it was pressed on, wherever the pointer
    /// goes. The server keeps to that by itself (the implicit grab of a press) but while a menu
    /// holds the pointer. `None` for the crossing of another surface meanwhile.
    pub(super) fn where_held(
        &self,
        xid: xproto::Window,
        corner: (f64, f64),
        mut event: XiEvent,
    ) -> Option<(xproto::Window, (f64, f64), XiEvent)> {
        let held = self.held_presses.get(&event.master);
        let Some(held) = held.filter(|held| held.xid != xid && self.is_held(held, &event)) else {
            return Some((xid, corner, event));
        };
        match event.action {
            XiAction::Enter | XiAction::Leave { .. } => None,
            XiAction::Motion | XiAction::ButtonPress | XiAction::ButtonRelease => {
                event.position.0 += corner.0 - held.corner.0;
                event.position.1 += corner.1 - held.corner.1;
                Some((held.xid, held.corner, event))
            }
            _ => Some((xid, corner, event)),
        }
    }

    /// Whether the contact `event` is of is pressed where `held` says.
    pub(super) fn is_held(&self, held: &HeldPress, event: &XiEvent) -> bool {
        (self.place(held.xid)).is_some_and(|on| self.pointers.is_pressed(on.surface, event))
    }

    /// The popup of X id `xid` goes, as its window reads itself next.
    fn take_popup_away(&self, xid: xproto::Window, why: PopupDismissal) {
        if let Some(heard) = self.popups.get(&xid) {
            heard.popup.taken_away.set(Some(why));
        }
    }

    /// `held`, the key of `event`, with its press (`Presses::of_key`), which the server knows by its time.
    pub(super) fn press_of_key(
        &mut self,
        event: &xinput::KeyPressEvent,
        held: KeyEvent,
    ) -> KeyEvent {
        let named = ServerPress {
            time: event.time,
            master: XiMaster(event.deviceid),
        };
        let by = |press: &ServerPress| press.master == named.master;
        let minted = || self.pointers.key_pressed();
        (self.presses).of_key(event.detail, held, named, by, minted)
    }

    /// The master pointer `gone` is no more: the menu it opened, which nothing could take away now,
    /// goes, and no press of it is named again.
    pub(super) fn master_removed(&mut self, gone: xinput::DeviceId) {
        self.presses.retain(|press| press.master.0 != gone);
        self.held_presses.remove(&XiMaster(gone));
        for grab in self.popup_grabs.extract_if(.., |grab| grab.pointer == gone) {
            if let Some(heard) = self.popups.get(&grab.xid) {
                heard.popup.taken_away.set(Some(PopupDismissal::System));
            }
        }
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
    /// held them before has them back once this one goes.
    fn grab_for_popup(
        &self,
        xid: xproto::Window,
        press: ServerPress,
    ) -> Result<(), PopupGrabRefused> {
        // A key is of a keyboard, whose pair is the pointer.
        let paired = (self.connection.xcb())
            .xinput_xi_query_device(press.master.0)
            .ok();
        let paired = (paired.and_then(|cookie| cookie.reply().ok()))
            .and_then(|reply| reply.infos.into_iter().next())
            .ok_or(PopupGrabRefused)?;
        let (pointer, keyboard) = match paired.type_ {
            xinput::DeviceType::MASTER_POINTER => (paired.deviceid, paired.attachment),
            xinput::DeviceType::MASTER_KEYBOARD => (paired.attachment, paired.deviceid),
            _ => return Err(PopupGrabRefused),
        };
        let grab = PopupGrab {
            xid,
            pointer,
            keyboard,
            time: press.time,
        };
        // A hold a window asked for ends: the server takes one grab of a pointer from a client.
        self.let_go();
        let answer = self.grab_devices(grab);
        if answer.is_ok() {
            self.with_state(|state| {
                state.popup_grabs.push(grab);
                state.press_holds.remove(&pointer);
            });
        }
        answer.map_err(|refused| {
            self.give_back(grab);
            tracing::debug!(?refused, "the X server refused a menu its grab");
            PopupGrabRefused
        })
    }

    /// Take the devices of `grab` for its popup.
    fn grab_devices(&self, grab: PopupGrab) -> Result<(), GrabRefusal> {
        let keys = [xinput::KEY_PRESS_EVENT, xinput::KEY_RELEASE_EVENT];
        let (owner, pointer) = (xinput::GrabOwner::OWNER, self.pointer_events());
        self.grab_device(grab.xid, grab.pointer, owner, &pointer, grab.time)?;
        self.grab_device(grab.xid, grab.keyboard, owner, &keys, grab.time)
    }

    fn grab_device(
        &self,
        xid: xproto::Window,
        device: xinput::DeviceId,
        owner: xinput::GrabOwner,
        events: &[u16],
        time: xproto::Timestamp,
    ) -> Result<(), GrabRefusal> {
        let mask: Vec<u32> = event_mask(events).into_iter().map(u32::from).collect();
        let (mode, cursor) = (GrabMode::ASYNC, x11rb::NONE);
        let xcb = self.connection.xcb();
        let status = xcb
            .xinput_xi_grab_device(xid, time, cursor, device, mode, mode, owner, &mask)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|reply| reply.status);
        match status {
            Some(GrabStatus::SUCCESS) => Ok(()),
            status => Err((device, status)),
        }
    }

    /// What `gone` held is the older menu's again, or nobody's. A button still down on a window
    /// keeps the pointer that window's until it is up, as the press's own grab would have.
    ///
    /// Each grab is at the time of a press, never at the server's: the press that closed a menu
    /// may open the next, and the server refuses a grab named by a time before the last one.
    fn give_back(&self, gone: PopupGrab) {
        while let Some(older) = self.with_state(|state| {
            let mut grabs = state.popup_grabs.iter_mut().rev();
            let older = grabs.find(|grab| grab.pointer == gone.pointer)?;
            older.time = later(older.time, gone.time);
            Some(*older)
        }) {
            if self.grab_devices(older).is_ok() {
                return;
            }
            self.with_state(|state| {
                state.popup_grabs.retain(|grab| grab.xid != older.xid);
                state.take_popup_away(older.xid, PopupDismissal::System);
            });
        }
        let pressed = self.with_state(|state| {
            let held = state.held_presses.get(&XiMaster(gone.pointer))?;
            let on_window = state.windows.contains_key(&held.xid);
            (on_window && state.is_held(held, &held.press))
                .then_some((held.xid, held.press.time.server_ms))
        });
        let kept = pressed.is_some_and(|(xid, press)| self.hold_press(xid, gone, press));
        if !kept {
            self.ungrab(gone.pointer);
        }
        self.ungrab(gone.keyboard);
    }

    /// The pointer a menu had is the window's of X id `xid` until the button pressed at `press`
    /// is up.
    fn hold_press(&self, xid: xproto::Window, menu: PopupGrab, press: xproto::Timestamp) -> bool {
        let (owner, events) = (xinput::GrabOwner::NO_OWNER, self.pointer_events());
        let time = later(menu.time, press);
        let kept = self.grab_device(xid, menu.pointer, owner, &events, time);
        if kept.is_ok() {
            self.with_state(|state| state.press_holds.insert(menu.pointer));
        }
        kept.is_ok()
    }

    /// An OS drag began with a press on the window of X id `window`, or on a popup of it. It
    /// follows the pointer by the grab of that press, and has taken the keyboard: a menu that
    /// held them goes.
    pub(super) fn give_to_drag(&self, window: xproto::Window) {
        let taken = self.with_state(|state| {
            let held = state.held_presses.iter().filter(|(_, held)| {
                state.window_under(held.xid) == window && state.is_held(held, &held.press)
            });
            let held: Vec<_> = held
                .map(|(master, held)| (master.0, held.press.time.server_ms))
                .collect();
            let mut taken = Vec::new();
            for (pointer, press) in held {
                let grabs = state.popup_grabs.extract_if(.., |on| on.pointer == pointer);
                let grabs: Vec<_> = grabs.collect();
                for grab in &grabs {
                    state.take_popup_away(grab.xid, PopupDismissal::System);
                }
                taken.extend(grabs.last().map(|grab| (*grab, press)));
            }
            taken
        });
        for (menu, press) in taken {
            if !self.hold_press(window, menu, press) {
                self.ungrab(menu.pointer);
            }
        }
    }

    fn ungrab(&self, device: xinput::DeviceId) {
        let sent = (self.connection.xcb()).xinput_xi_ungrab_device(x11rb::CURRENT_TIME, device);
        if let Err(error) = sent.map(x11rb::cookie::VoidCookie::ignore_error) {
            tracing::debug!(%error, "cannot let go of a device a menu held");
        }
    }

    /// The last button of a press that outlived its menu is up: the pointer is nobody's again.
    pub(super) fn end_press_hold(&self, release: &xinput::ButtonReleaseEvent) {
        let down = (release.button_mask.iter().zip(0_u32..)).any(|(bits, word)| {
            let up = match release.detail.checked_sub(word * 32) {
                Some(bit) if bit < 32 => 1 << bit,
                _ => 0,
            };
            bits & !up != 0
        });
        if !down && self.with_state(|state| state.press_holds.remove(&release.deviceid)) {
            self.ungrab(release.deviceid);
            if let Err(error) = self.connection.xcb().flush() {
                tracing::debug!(%error, "cannot let go of the pointer of a press");
            }
        }
    }

    /// Let go of each pointer held for a press: a window takes the pointer for itself.
    pub(super) fn end_press_holds(&self) {
        for pointer in self.with_state(|state| std::mem::take(&mut state.press_holds)) {
            self.ungrab(pointer);
        }
    }

    /// Take away the menu that holds a pointer, if one does.
    pub(super) fn dismiss_grabbing_menu(&self) -> bool {
        self.with_state(|state| {
            let Some(grab) = state.popup_grabs.last() else {
                return false;
            };
            state.take_popup_away(grab.xid, PopupDismissal::PressOutside);
            true
        })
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
        let held = self.with_state(|state| {
            if let Some(heard) = state.popups.remove(&xid) {
                let time = EventTime::from_nanos(event_timestamp_ns());
                drop((state.pointers).cancel_surface(heard.surface, NativeCancel::FocusLost, time));
            }
            let at = state.popup_grabs.iter().position(|grab| grab.xid == xid)?;
            let gone = state.popup_grabs.remove(at);
            let newer = &state.popup_grabs[at..];
            // A newer menu of the same pointer has it.
            let taken_over = newer.iter().any(|grab| grab.pointer == gone.pointer);
            (!taken_over).then_some(gone)
        });
        if let Some(held) = held {
            self.give_back(held);
        }
        if let Err(error) = self.connection.xcb().flush() {
            tracing::debug!(%error, "cannot let go of what a menu held");
        }
    }
}
