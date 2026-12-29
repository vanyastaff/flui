//! A drag of another client over the scripted compositor's (`wl_data_device`): the steps that bring
//! it onto a surface, move it there and take it away.

use wayland_server::backend::ClientId;
use wayland_server::protocol::wl_data_device::{self, WlDataDevice};
use wayland_server::protocol::wl_data_device_manager::{self, DndAction, WlDataDeviceManager};
use wayland_server::protocol::wl_data_offer::{self, WlDataOffer};
use wayland_server::protocol::wl_data_source::{self, WlDataSource};
use wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource};

use super::Compositor;

/// The type a drag offers.
const TEXT: &str = "text/plain;charset=utf-8";

/// A data device a client made for the seat.
pub(super) struct DataDevice {
    object: WlDataDevice,
    /// Makes the offers the device names.
    display: DisplayHandle,
}

impl Compositor {
    /// A drag that offers text to be copied enters the toplevel's surface, or that of a popup,
    /// having left the one it was over.
    pub(super) fn drag_enters(&mut self, popup: Option<u32>, (x, y): (f64, f64)) {
        let serial = self.next_serial();
        let surface = match popup {
            Some(number) => self.popup_surface(number).cloned(),
            None => (self.toplevel.as_ref()).map(|toplevel| toplevel.surface.clone()),
        };
        let Some(surface) = surface else {
            return;
        };
        self.drag_leaves();
        self.dragged_over = true;
        for DataDevice { object, display } in &self.data_devices {
            let Some(client) = object.client() else {
                continue;
            };
            let offer = client
                .create_resource::<WlDataOffer, (), Self>(display, object.version(), ())
                .expect("the client is connected");
            object.data_offer(&offer);
            offer.offer(TEXT.to_owned());
            offer.source_actions(DndAction::Copy);
            object.enter(serial, &surface, x, y, Some(&offer));
        }
    }

    /// The drag moves on the surface it is over.
    pub(super) fn drag_moves(&self, (x, y): (f64, f64)) {
        let time = self.time();
        for device in &self.data_devices {
            device.object.motion(time, x, y);
        }
    }

    /// The drag leaves the surface it is over.
    pub(super) fn drag_leaves(&mut self) {
        if std::mem::take(&mut self.dragged_over) {
            for device in &self.data_devices {
                device.object.leave();
            }
        }
    }
}

impl GlobalDispatch<WlDataDeviceManager, ()> for Compositor {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<WlDataDeviceManager>,
        (): &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<WlDataDeviceManager, ()> for Compositor {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &WlDataDeviceManager,
        request: wl_data_device_manager::Request,
        (): &(),
        display: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wl_data_device_manager::Request::CreateDataSource { id } => {
                data_init.init(id, ());
            }
            wl_data_device_manager::Request::GetDataDevice { id, .. } => {
                let object = data_init.init(id, ());
                state.data_devices.push(DataDevice {
                    object,
                    display: display.clone(),
                });
            }
            _ => {}
        }
    }
}

impl Dispatch<WlDataDevice, ()> for Compositor {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WlDataDevice,
        _: wl_data_device::Request,
        (): &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }

    fn destroyed(state: &mut Self, _: ClientId, object: &WlDataDevice, (): &()) {
        (state.data_devices).retain(|held| held.object.id() != object.id());
    }
}

impl Dispatch<WlDataOffer, ()> for Compositor {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WlDataOffer,
        _: wl_data_offer::Request,
        (): &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
}

impl Dispatch<WlDataSource, ()> for Compositor {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WlDataSource,
        _: wl_data_source::Request,
        (): &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
}
