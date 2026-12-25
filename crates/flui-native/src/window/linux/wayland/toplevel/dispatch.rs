//! The dispatch of a window's role objects on the owner's queue: each records what
//! the compositor said, and runs no handler.

use std::sync::Arc;

use wayland_client::WEnum;
use wayland_client::protocol::wl_surface::{self, WlSurface};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::{
    self, WpFractionalScaleV1,
};
use wayland_protocols::wp::viewporter::client::wp_viewport::{self, WpViewport};
use wayland_protocols::xdg::activation::v1::client::xdg_activation_token_v1::{
    self, XdgActivationTokenV1,
};
use wayland_protocols::xdg::decoration::zv1::client::zxdg_toplevel_decoration_v1::{
    self, ZxdgToplevelDecorationV1,
};
use wayland_protocols::xdg::shell::client::xdg_surface::{self, XdgSurface};
use wayland_protocols::xdg::shell::client::xdg_toplevel::{self, XdgToplevel};

use super::record::{Configure, ToplevelRecord};
use crate::owner::linux::wayland::activation::ActivationToken;
use crate::owner::linux::wayland::{OutputName, WaylandState};
use crate::window::linux::wayland::activation::TokenPurpose;
use crate::window::linux::wayland::configure::{GeometryConfigure, ToplevelStates, WmCapabilities};
use crate::window::linux::wayland::decoration::FrameDrawer;

impl Dispatch<WlSurface, Arc<ToplevelRecord>> for WaylandState {
    fn event(
        _: &mut Self,
        _: &WlSurface,
        event: wl_surface::Event,
        record: &Arc<ToplevelRecord>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let mut told = record.protocol.lock();
        let mut refused = None;
        match event {
            wl_surface::Event::Enter { output } => {
                told.entered(output.data::<OutputName>().copied());
            }
            wl_surface::Event::Leave { output } => {
                if let Some(name) = output.data::<OutputName>() {
                    told.outputs.retain(|entered| entered != name);
                }
            }
            wl_surface::Event::PreferredBufferScale { factor } => {
                // By the hosts' one rule, as the fractional scale is: a
                // refused one leaves the scale held.
                refused = told.preferred_scale.tell(
                    factor,
                    f64::from(factor),
                    "wl_surface preferred_buffer_scale",
                );
            }
            _ => {}
        }
        // Reported with the lock let go: a subscriber is user code.
        drop(told);
        if let Some(refused) = refused {
            refused.report();
        }
    }
}

impl Dispatch<XdgSurface, Arc<ToplevelRecord>> for WaylandState {
    fn event(
        _: &mut Self,
        xdg_surface: &XdgSurface,
        event: xdg_surface::Event,
        record: &Arc<ToplevelRecord>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // One sent before the window hid is no configure of the role it has
        // now, which could not acknowledge it.
        if let xdg_surface::Event::Configure { serial } = event
            && xdg_surface.is_alive()
        {
            let mut told = record.protocol.lock();
            told.configured();
            let last = told.states;
            let (width, height, states) = told.toplevel.take().unwrap_or((0, 0, last));
            // A configure after a frame request that named no mode keeps
            // the mode: that is the compositor's answer.
            if std::mem::take(&mut told.frame_asked) {
                told.frame_answered = true;
            }
            #[cfg(any(test, feature = "testing"))]
            {
                told.configures = told.configures.saturating_add(1);
            }
            told.configure = Some(Configure {
                serial,
                geometry: GeometryConfigure {
                    width,
                    height,
                    states,
                    bounds: told.bounds,
                },
            });
        }
    }
}

impl Dispatch<XdgToplevel, Arc<ToplevelRecord>> for WaylandState {
    fn event(
        _: &mut Self,
        toplevel: &XdgToplevel,
        event: xdg_toplevel::Event,
        record: &Arc<ToplevelRecord>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if !toplevel.is_alive() {
            return;
        }
        let mut told = record.protocol.lock();
        match event {
            xdg_toplevel::Event::Configure {
                width,
                height,
                states,
            } => {
                let decoded = ToplevelStates::decode(&states);
                #[cfg(any(test, feature = "testing"))]
                let decoded = ToplevelStates {
                    suspended: decoded.suspended
                        || record
                            .suspended_by_test
                            .load(std::sync::atomic::Ordering::Acquire),
                    ..decoded
                };
                #[cfg(any(test, feature = "testing"))]
                {
                    told.raw_states = states;
                }
                let states = decoded;
                told.states = states;
                told.size = (width, height);
                told.toplevel = Some((width, height, states));
            }
            xdg_toplevel::Event::Close => told.close_requested = true,
            xdg_toplevel::Event::ConfigureBounds { width, height } => {
                told.bounds = (width, height);
            }
            xdg_toplevel::Event::WmCapabilities { capabilities } => {
                told.wm = Some(WmCapabilities::decode(&capabilities));
            }
            _ => {}
        }
    }
}

impl Dispatch<XdgActivationTokenV1, (Arc<ToplevelRecord>, TokenPurpose)> for WaylandState {
    /// The token the compositor answered with is the window's to hand
    /// back as it settles; the object is done once it came.
    fn event(
        _: &mut Self,
        token: &XdgActivationTokenV1,
        event: xdg_activation_token_v1::Event,
        (record, purpose): &(Arc<ToplevelRecord>, TokenPurpose),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_activation_token_v1::Event::Done { token: granted } = event {
            #[cfg(any(test, feature = "testing"))]
            {
                let mut counted = record.tokens_counted.lock();
                counted.0 = counted.0.saturating_add(1);
            }
            let granted = ActivationToken::new(granted);
            record.tokens.lock().answered(*purpose, granted);
            token.destroy();
        }
    }
}

impl Dispatch<ZxdgToplevelDecorationV1, Arc<ToplevelRecord>> for WaylandState {
    fn event(
        _: &mut Self,
        decoration: &ZxdgToplevelDecorationV1,
        event: zxdg_toplevel_decoration_v1::Event,
        record: &Arc<ToplevelRecord>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // Part of the configure the next `xdg_surface.configure` closes;
        // the snapshot reads it once the window settles.
        if let zxdg_toplevel_decoration_v1::Event::Configure { mode } = event
            && decoration.is_alive()
        {
            let mode = match mode {
                WEnum::Value(mode) => u32::from(mode),
                WEnum::Unknown(mode) => mode,
            };
            let mut told = record.protocol.lock();
            #[cfg(any(test, feature = "testing"))]
            {
                told.raw_frame_mode = Some(mode);
            }
            if let Some(drawer) = FrameDrawer::from_mode(mode) {
                told.frame = Some(drawer);
                told.frame_answered = true;
                told.frame_asked = false;
            }
        }
    }
}

impl Dispatch<WpFractionalScaleV1, Arc<ToplevelRecord>> for WaylandState {
    fn event(
        _: &mut Self,
        _: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        record: &Arc<ToplevelRecord>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            // By the hosts' one rule: a scale no screen has is refused and
            // the window keeps the one it held, and a run of them is
            // reported once, with the lock let go.
            let refused = record.protocol.lock().fractional_scale.tell(
                scale,
                f64::from(scale) / 120.0,
                "wp_fractional_scale_v1",
            );
            if let Some(refused) = refused {
                refused.report();
            }
        }
    }
}

impl Dispatch<WpViewport, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &WpViewport,
        _: wp_viewport::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // A viewport has no events.
    }
}
