//! What the compositor sent a window and the window sent it, for a test that reads
//! them apart from the window's snapshot.

use std::sync::atomic::Ordering;

use flui_platform::PlatformWindow;
use wayland_client::{Connection, Dispatch, QueueHandle};

use super::WaylandWindow;
use crate::owner::linux::wayland::{OutputName, WaylandState};
use crate::window::linux::wayland::client_frame::surfaces::ClientFrame;
use crate::window::linux::wayland::client_frame::{self, Action};
use crate::window::linux::wayland::configure::{GeometryConfigure, ToplevelStates};

/// What the compositor sent a window, as the protocol carried it and
/// before the window decoded it, for a test that reads it apart from the
/// window's snapshot.
#[cfg(any(test, feature = "testing"))]
#[derive(Debug, Clone)]
pub(crate) struct CompositorSaid {
    /// The size the last toplevel configure gave, `0` where it left an
    /// axis to the window.
    pub(crate) size: (i32, i32),
    /// The last toplevel configure's states array, undecoded.
    pub(crate) raw_states: Vec<u8>,
    /// How many `xdg_surface.configure` events came.
    pub(crate) configures: u32,
    /// The buffer scale the compositor prefers for the surface.
    pub(crate) preferred_scale: Option<i32>,
    /// The fractional scale the compositor prefers, as a numerator over
    /// 120.
    pub(crate) fractional_scale: Option<u32>,
    /// The last `zxdg_toplevel_decoration_v1.configure` mode.
    pub(crate) frame_mode: Option<u32>,
    /// The globals of the outputs the surface entered and has not left.
    pub(crate) outputs: Vec<OutputName>,
    /// How many activation tokens came for the window.
    pub(crate) activation_tokens: u32,
    /// How many of them the window handed back.
    pub(crate) activations: u32,
    /// Whether the compositor answered a frame callback of the window's:
    /// it showed the window at least once.
    pub(crate) shown: bool,
    /// Whether the window has its role.
    pub(crate) toplevel: bool,
}

/// The frame a window draws itself, as it last sent it, for a test.
#[cfg(any(test, feature = "testing"))]
#[derive(Debug, Clone)]
pub(crate) struct ClientFrameSaid {
    /// The window geometry last sent; `None` before the window drew a
    /// frame.
    pub(crate) geometry: Option<client_frame::Rect>,
    /// Each piece shown, with its rectangle relative to the content.
    pub(crate) pieces: Vec<(client_frame::Piece, client_frame::Rect)>,
    /// The moves, resizes and menus carried out, with their serials.
    pub(crate) carried: Vec<(Action, u32)>,
    /// The most buffers any piece keeps.
    pub(crate) buffers: usize,
    /// The most buffers any piece made.
    pub(crate) made: usize,
}

#[cfg(any(test, feature = "testing"))]
impl WaylandWindow {
    /// What the compositor sent the window so far.
    pub(crate) fn compositor_said(&self) -> CompositorSaid {
        let told = self.record.protocol.lock();
        let (activation_tokens, activations) = *self.record.tokens_counted.lock();
        CompositorSaid {
            size: told.size,
            raw_states: told.raw_states.clone(),
            configures: told.configures,
            preferred_scale: told.preferred_scale.raw(),
            fractional_scale: told.fractional_scale.raw(),
            frame_mode: told.raw_frame_mode,
            outputs: told.outputs.clone(),
            activation_tokens,
            activations,
            shown: self.record.frame_shown.load(Ordering::Acquire),
            toplevel: self.has_role(),
        }
    }

    /// The frame the window draws itself: the window geometry it sent
    /// last, each piece shown with its rectangle relative to the content,
    /// the moves, resizes and menus it carried out with the serial each
    /// named, and the most buffers a piece keeps.
    pub(crate) fn client_frame_said(&self) -> ClientFrameSaid {
        let client_frame = self.client_frame.borrow();
        ClientFrameSaid {
            geometry: self.applied_state.borrow().geometry,
            pieces: client_frame.as_ref().map_or_default(ClientFrame::shown),
            carried: self.frame_record.carried_out(),
            buffers: client_frame
                .as_ref()
                .map_or_default(ClientFrame::most_buffers),
            made: client_frame.as_ref().map_or_default(ClientFrame::most_made),
        }
    }

    /// Whether the accessibility bridge was last told the window is the
    /// active one.
    pub(crate) fn bridge_focus(&self) -> bool {
        self.bridge_focus.get()
    }

    /// Take the last configure again with `suspended` as given, as though
    /// the compositor had sent it, and have every later configure carry
    /// it too until told otherwise; publish what follows. `false` for a
    /// window not configured yet.
    pub(crate) fn suspend_as_told(&self, suspended: bool) -> bool {
        self.record
            .suspended_by_test
            .store(suspended, Ordering::Release);
        {
            let mut applied = self.applied_state.borrow_mut();
            if !applied.configured {
                return false;
            }
            let states = ToplevelStates {
                suspended,
                ..applied.sizing.states()
            };
            let constraints = applied.constraints;
            // Zero on both axes: the window keeps its extents.
            let told = GeometryConfigure {
                states,
                ..GeometryConfigure::default()
            };
            applied
                .sizing
                .configure_geometry(told, constraints, |width, height| (width, height));
        }
        self.refresh_state();
        true
    }

    /// Ask the compositor to show the window fullscreen on the output
    /// `output`, which moves it there: a client places its window on an
    /// output in no other way. `false` for a closed window.
    pub(crate) fn fullscreen_on(
        &self,
        output: &wayland_client::protocol::wl_output::WlOutput,
    ) -> bool {
        let roles = self.roles.borrow();
        let Some(roles) = roles.as_ref() else {
            return false;
        };
        roles.toplevel.set_fullscreen(Some(output));
        true
    }

    /// Draw one blank frame at the window's metrics and commit it, the
    /// way a renderer presents: `false` where the compositor has no
    /// `wl_shm`, the window has no drawable area, is hidden or is closed.
    pub(crate) fn present_blank(&self) -> bool {
        let metrics = PlatformWindow::state(self).metrics;
        match metrics.filter(|_| self.has_role()) {
            Some(metrics) => self.attach_blank(&self.surface.0, metrics.physical()),
            None => false,
        }
    }

    /// Attach a blank buffer of `size` to `surface` and commit it.
    pub(super) fn attach_blank(
        &self,
        surface: &wayland_client::protocol::wl_surface::WlSurface,
        size: flui_foundation::geometry::DeviceSize,
    ) -> bool {
        use std::os::fd::AsFd;

        use wayland_client::protocol::wl_shm;

        let Some(shm) = self.shm.as_ref() else {
            return false;
        };
        let (width, height) = (size.width, size.height);
        let Some(stride) = width.checked_mul(4) else {
            return false;
        };
        let Some(bytes) = stride.checked_mul(height) else {
            return false;
        };
        let Ok(file) = tempfile::tempfile() else {
            return false;
        };
        if file.set_len(u64::from(bytes.unsigned_abs())).is_err() {
            return false;
        }
        let pool = shm.create_pool(file.as_fd(), bytes, &self.queue, ());
        let buffer = pool.create_buffer(
            0,
            width,
            height,
            stride,
            wl_shm::Format::Argb8888,
            &self.queue,
            (),
        );
        pool.destroy();
        surface.attach(Some(&buffer), 0, 0);
        client_frame::surfaces::damage_all(surface);
        surface.commit();
        true
    }
}

#[cfg(any(test, feature = "testing"))]
impl Dispatch<wayland_client::protocol::wl_buffer::WlBuffer, ()> for WaylandState {
    fn event(
        _: &mut Self,
        buffer: &wayland_client::protocol::wl_buffer::WlBuffer,
        event: wayland_client::protocol::wl_buffer::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // A blank frame is drawn once: the compositor is done with it.
        if let wayland_client::protocol::wl_buffer::Event::Release = event {
            buffer.destroy();
        }
    }
}
