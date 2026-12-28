//! The popups of the scripted compositor's client: what each asked, and the steps that place and
//! dismiss them.

use wayland_protocols::xdg::shell::server::xdg_popup::{self, XdgPopup};
use wayland_protocols::xdg::shell::server::xdg_positioner::{self, XdgPositioner};
use wayland_protocols::xdg::shell::server::xdg_surface::{self, XdgSurface};
use wayland_protocols::xdg::shell::server::xdg_wm_base;
use wayland_server::backend::ClientId;
use wayland_server::protocol::wl_region::{self, WlRegion};
use wayland_server::protocol::wl_surface::WlSurface;
use wayland_server::{Client, DataInit, Dispatch, DisplayHandle, New, Resource, WEnum};

use super::{Compositor, Role};

/// What a client asks a popup to be placed by (`xdg_positioner`), each part as the protocol
/// numbers it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct AskedPlace {
    /// The popup's size.
    pub size: (i32, i32),
    /// The rectangle it hangs from: its corner and size in the parent's window geometry.
    pub anchor_rect: (i32, i32, i32, i32),
    /// The `xdg_positioner.anchor`.
    pub anchor: u32,
    /// The `xdg_positioner.gravity`.
    pub gravity: u32,
    /// The bits of the `xdg_positioner.constraint_adjustment`.
    pub adjustment: u32,
    /// How far from the anchor point it starts.
    pub offset: (i32, i32),
    /// Whether it is to be placed again as what it stands by changes.
    pub reactive: bool,
}

/// What a client asked of a popup it made.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct AskedPopup {
    /// Its number, the client's first popup being zero.
    pub number: u32,
    /// How it was last asked to be placed.
    pub place: AskedPlace,
    /// How often it was asked for another place.
    pub repositions: u32,
    /// Its window geometry, once a commit applied one.
    pub geometry: Option<(i32, i32, i32, i32)>,
    /// The rectangle of its input region, once a commit applied one.
    pub input: Option<(i32, i32, i32, i32)>,
    /// How many of its commits applied an acknowledged configure.
    pub applied: u32,
    /// The size its viewport gives its surface, once set.
    pub destination: Option<(i32, i32)>,
    /// How many of the configures sent it acknowledged.
    pub acknowledged: u32,
    /// The size of its last buffer, in pixels; `None` before the first.
    pub buffer: Option<(i32, i32)>,
    /// The serial it grabbed the seat with, once it did.
    pub grab: Option<u32>,
    /// The number of the popup it is of, for one that is not of the toplevel.
    pub parent: Option<u32>,
}

/// A role the client destroyed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Ended {
    /// The popup of this number.
    Popup(u32),
    /// The toplevel.
    Toplevel,
}

/// A popup, as the compositor holds it.
pub(super) struct Popup {
    number: u32,
    parent: Option<u32>,
    pub(super) surface: WlSurface,
    xdg: XdgSurface,
    role: XdgPopup,
    /// The token of the request for another place that the next configure answers.
    token: Option<u32>,
    unacknowledged: Vec<u32>,
    pub(super) acknowledged: bool,
    /// A commit came: a grab is too late.
    committed: bool,
    grabs: bool,
    /// What the next commit applies.
    pending: PendingPopup,
}

/// The state of a popup that waits for a commit.
#[derive(Default)]
struct PendingPopup {
    geometry: Option<(i32, i32, i32, i32)>,
    input: Option<(i32, i32, i32, i32)>,
    acknowledged: bool,
}

/// A region's data: its rectangle, the last added.
#[derive(Default)]
pub(super) struct Region(flui_foundation::sync::CrossThreadMutex<Option<(i32, i32, i32, i32)>>);

/// A positioner's data: what it was told so far.
#[derive(Default)]
pub(super) struct Place(flui_foundation::sync::CrossThreadMutex<AskedPlace>);

impl Compositor {
    fn asked_popup(&self, number: u32, change: impl FnOnce(&mut AskedPopup)) {
        self.shared.note(|heard| {
            if let Some(asked) = heard.popups.iter_mut().find(|asked| asked.number == number) {
                change(asked);
            }
        });
    }

    fn popup_of(&mut self, surface: &WlSurface) -> Option<&mut Popup> {
        (self.popups.iter_mut()).find(|popup| popup.surface.id() == surface.id())
    }

    /// `xdg` becomes a popup of `parent`: a strict compositor takes a mapped one alone, and a
    /// positioner that says a size and an anchor rectangle.
    pub(super) fn open_popup(
        &mut self,
        (xdg, surface): (&XdgSurface, &WlSurface),
        id: New<XdgPopup>,
        (parent, positioner): (Option<XdgSurface>, &XdgPositioner),
        display: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        let popup = data_init.init(id, surface.clone());
        let place = positioner.data::<Place>().map(|place| *place.0.lock());
        let place = place.unwrap_or_default();
        let parent = parent.and_then(|parent| parent.data::<WlSurface>().cloned());
        let mapped = parent
            .as_ref()
            .and_then(|parent| self.surface_mut(parent))
            .is_some_and(|parent| {
                matches!(parent.role, Role::Toplevel | Role::Popup) && parent.buffer.is_some()
            });
        let parent = parent.and_then(|parent| Some(self.popup_of(&parent)?.number));
        let (.., width, height) = place.anchor_rect;
        let refused = if !mapped {
            Some((
                xdg_wm_base::Error::InvalidPopupParent,
                "a popup of a parent that is not mapped",
            ))
        } else if place.size.0 < 1 || place.size.1 < 1 || width < 1 || height < 1 {
            Some((
                xdg_wm_base::Error::InvalidPositioner,
                "a popup with no size or no anchor rectangle",
            ))
        } else {
            None
        };
        if let Some((error, message)) = refused {
            self.post(display, &popup, error as u32, message.to_owned());
            return;
        }
        if let Some(held) = self.surface_mut(surface) {
            held.role = Role::Popup;
        }
        let number = self.popups_made;
        self.popups_made += 1;
        self.shared.note(|heard| {
            heard.popups.push(AskedPopup {
                number,
                place,
                parent,
                ..AskedPopup::default()
            });
        });
        self.popups.push(Popup {
            number,
            parent,
            surface: surface.clone(),
            xdg: xdg.clone(),
            role: popup,
            token: None,
            unacknowledged: Vec::new(),
            acknowledged: false,
            committed: false,
            grabs: false,
            pending: PendingPopup::default(),
        });
    }

    /// A request of the `xdg_surface` of a popup; `false` for one of a toplevel.
    pub(super) fn popup_request(
        &mut self,
        surface: &WlSurface,
        request: &xdg_surface::Request,
        display: &DisplayHandle,
    ) -> bool {
        let Some(popup) = self.popup_of(surface) else {
            return false;
        };
        let number = popup.number;
        match *request {
            xdg_surface::Request::AckConfigure { serial } => {
                if popup.unacknowledged.contains(&serial) {
                    popup.unacknowledged.retain(|sent| *sent > serial);
                    popup.acknowledged = true;
                    popup.pending.acknowledged = true;
                    self.asked_popup(number, |asked| asked.acknowledged += 1);
                } else {
                    let xdg = popup.xdg.clone();
                    self.post(
                        display,
                        &xdg,
                        xdg_surface::Error::InvalidSerial as u32,
                        format!("serial {serial} was never sent to the popup"),
                    );
                }
            }
            xdg_surface::Request::SetWindowGeometry {
                x,
                y,
                width,
                height,
            } => popup.pending.geometry = Some((x, y, width, height)),
            _ => {}
        }
        true
    }

    /// The input region of `surface` is `region`, for one of a popup.
    pub(super) fn popup_input(&mut self, surface: &WlSurface, region: Option<&WlRegion>) {
        let rect = region
            .and_then(|region| region.data::<Region>())
            .and_then(|region| *region.0.lock());
        if let Some(popup) = self.popup_of(surface) {
            popup.pending.input = rect;
        }
    }

    /// `surface`, a popup's, was committed: with a new buffer of `size`, if one, and its viewport
    /// giving it `destination`. The popup draws nothing before it acknowledged a configure.
    pub(super) fn popup_committed(
        &mut self,
        surface: &WlSurface,
        size: Option<(i32, i32)>,
        destination: Option<(i32, i32)>,
        display: &DisplayHandle,
    ) {
        let Some(popup) = self.popup_of(surface) else {
            return;
        };
        let number = popup.number;
        popup.committed = true;
        if popup.acknowledged || size.is_none() {
            let pending = std::mem::take(&mut popup.pending);
            self.asked_popup(number, |asked| {
                asked.geometry = pending.geometry.or(asked.geometry);
                asked.input = pending.input.or(asked.input);
                asked.applied += u32::from(pending.acknowledged);
                asked.destination = destination;
                asked.buffer = size.or(asked.buffer);
            });
            return;
        }
        let xdg = popup.xdg.clone();
        self.post(
            display,
            &xdg,
            xdg_surface::Error::UnconfiguredBuffer as u32,
            "a popup's buffer committed before its configure was acknowledged".to_owned(),
        );
    }

    /// Say where popup `number` is, answering its last request for another place.
    pub(super) fn place_popup(&mut self, number: u32, (x, y, width, height): (i32, i32, i32, i32)) {
        let serial = self.next_serial();
        let Some(popup) = self.popups.iter_mut().find(|popup| popup.number == number) else {
            return;
        };
        if let Some(token) = popup.token.take() {
            popup.role.repositioned(token);
        }
        popup.role.configure(x, y, width, height);
        popup.xdg.configure(serial);
        popup.unacknowledged.push(serial);
    }

    /// The popup of `surface` grabs under `serial`: before it is mapped, and as the only one, since
    /// every popup of this client is of its toplevel and not of another popup.
    fn grab_popup(
        &mut self,
        surface: &WlSurface,
        role: &XdgPopup,
        serial: u32,
        display: &DisplayHandle,
    ) {
        let taken = self.popups.iter().any(|popup| popup.grabs);
        let Some(popup) = self.popup_of(surface) else {
            return;
        };
        if popup.committed || taken {
            self.post(
                display,
                role,
                xdg_popup::Error::InvalidGrab as u32,
                "a grab of a mapped popup, or a second grab".to_owned(),
            );
            return;
        }
        popup.grabs = true;
        let number = popup.number;
        self.asked_popup(number, |asked| asked.grab = Some(serial));
    }

    /// The popup of `surface` is destroyed, which none that has another on it may be.
    fn popup_goes(&mut self, surface: &WlSurface, display: &DisplayHandle) {
        let Some((number, xdg)) = (self.popup_of(surface)).map(|it| (it.number, it.xdg.clone()))
        else {
            return;
        };
        if self.popups.iter().any(|popup| popup.parent == Some(number)) {
            self.post(
                display,
                &xdg,
                xdg_wm_base::Error::NotTheTopmostPopup as u32,
                "a popup destroyed before the one on it".to_owned(),
            );
        }
    }

    pub(super) fn dismiss_popup(&self, number: u32) {
        if let Some(popup) = self.popups.iter().find(|popup| popup.number == number) {
            popup.role.popup_done();
        }
    }

    pub(super) fn popup_surface(&self, number: u32) -> Option<&WlSurface> {
        let mut popups = self.popups.iter();
        Some(&popups.find(|popup| popup.number == number)?.surface)
    }
}

impl Dispatch<XdgPopup, WlSurface> for Compositor {
    fn request(
        state: &mut Self,
        _: &Client,
        popup: &XdgPopup,
        request: xdg_popup::Request,
        surface: &WlSurface,
        display: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        if let xdg_popup::Request::Destroy = request {
            state.popup_goes(surface, display);
            return;
        }
        if let xdg_popup::Request::Grab { serial, .. } = request {
            state.grab_popup(surface, popup, serial, display);
            return;
        }
        let xdg_popup::Request::Reposition { positioner, token } = request else {
            return;
        };
        let place = positioner.data::<Place>().map(|place| *place.0.lock());
        let Some(held) = (state.popup_of(surface)).filter(|held| held.role.id() == popup.id())
        else {
            return;
        };
        held.token = Some(token);
        let number = held.number;
        state.asked_popup(number, |asked| {
            asked.place = place.unwrap_or_default();
            asked.repositions += 1;
        });
    }

    fn destroyed(state: &mut Self, _: ClientId, popup: &XdgPopup, _: &WlSurface) {
        let mut popups = state.popups.iter();
        let Some(at) = popups.position(|held| held.role.id() == popup.id()) else {
            return;
        };
        let number = state.popups.remove(at).number;
        state.shared.note(|heard| {
            heard.popups.retain(|asked| asked.number != number);
            heard.ended.push(Ended::Popup(number));
        });
    }
}

impl Dispatch<XdgPositioner, Place> for Compositor {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &XdgPositioner,
        request: xdg_positioner::Request,
        place: &Place,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let mut place = place.0.lock();
        match request {
            xdg_positioner::Request::SetSize { width, height } => place.size = (width, height),
            xdg_positioner::Request::SetAnchorRect {
                x,
                y,
                width,
                height,
            } => place.anchor_rect = (x, y, width, height),
            xdg_positioner::Request::SetAnchor { anchor } => {
                place.anchor = match anchor {
                    WEnum::Value(anchor) => anchor as u32,
                    WEnum::Unknown(anchor) => anchor,
                };
            }
            xdg_positioner::Request::SetGravity { gravity } => {
                place.gravity = match gravity {
                    WEnum::Value(gravity) => gravity as u32,
                    WEnum::Unknown(gravity) => gravity,
                };
            }
            xdg_positioner::Request::SetConstraintAdjustment {
                constraint_adjustment,
            } => {
                place.adjustment = match constraint_adjustment {
                    WEnum::Value(adjustment) => adjustment.bits(),
                    WEnum::Unknown(adjustment) => adjustment,
                };
            }
            xdg_positioner::Request::SetOffset { x, y } => place.offset = (x, y),
            xdg_positioner::Request::SetReactive => place.reactive = true,
            _ => {}
        }
    }
}

impl Dispatch<WlRegion, Region> for Compositor {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WlRegion,
        request: wl_region::Request,
        region: &Region,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        if let wl_region::Request::Add {
            x,
            y,
            width,
            height,
        } = request
        {
            *region.0.lock() = Some((x, y, width, height));
        }
    }
}
