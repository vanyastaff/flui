//! What keeps a Wayland window's screen on: the compositor's inhibitor for the
//! window's surface (`zwp_idle_inhibitor_v1`) where it has one, else the
//! desktop's session ([`BusyDesktop`]).
//!
//! The inhibitor is the better of the two: the compositor honours it only while
//! the surface is shown on an output, and keeps awake that output alone.

use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, QueueHandle};
use wayland_protocols::wp::idle_inhibit::zv1::client::{
    zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1,
    zwp_idle_inhibitor_v1::{self, ZwpIdleInhibitorV1},
};

use crate::owner::linux::wayland::WaylandState;
use crate::window::linux::desktop_idle::BusyDesktop;

/// The compositor's word to keep the outputs of one surface from idling, taken
/// back as this is dropped. Dropped before the surface is destroyed.
#[derive(Debug)]
pub(super) struct Inhibitor(ZwpIdleInhibitorV1);

impl Inhibitor {
    pub(super) fn of(
        surface: &WlSurface,
        manager: &ZwpIdleInhibitManagerV1,
        queue: &QueueHandle<WaylandState>,
    ) -> Self {
        Self(manager.create_inhibitor(surface, queue, ()))
    }
}

impl Drop for Inhibitor {
    fn drop(&mut self) {
        self.0.destroy();
    }
}

/// What keeps a window's screen on.
#[derive(Debug)]
pub(super) enum LitOutput {
    /// The compositor.
    Compositor { _inhibitor: Inhibitor },
    /// The desktop's session.
    Session { _busy: BusyDesktop },
}

impl Dispatch<ZwpIdleInhibitorV1, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &ZwpIdleInhibitorV1,
        _: zwp_idle_inhibitor_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // The inhibitor has no events.
    }
}
