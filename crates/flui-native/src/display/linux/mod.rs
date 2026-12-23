//! The Linux display source: the outputs of a Wayland compositor or an X
//! server, their refresh rates, and a notice when they change.
//!
//! The displays of the native Wayland host (`wayland::WaylandDisplaySource`)
//! and of the native X11 host. It connects to the compositor on a connection of
//! its own, apart from any window system's, and reads two kinds
//! of state:
//!
//! - **Wayland**: `wl_output` (version 2 to 4) with `zxdg_output_v1` for the
//!   logical position and size, applied only when the compositor closes a burst
//!   of events with `done` (`wayland_model`).
//! - **X11**: RandR 1.5 monitors with the output, CRTC and mode behind each
//!   (`x11_model`).
//!
//! Both models are pure: they take the events or state a protocol reports and
//! answer `view::OutputView`s, and they are checked on every host
//! with no compositor. Thin adapters over `wayland-client` and `x11rb` feed
//! them, behind the `wayland` and `x11` features. `source::LinuxDisplays`
//! turns the views into the display snapshot and keeps them current from a
//! thread that waits on the connection.
//!
//! Which protocol is read follows the session rule ([`protocol`]), so the
//! source reads the compositor the windows live on.

#[cfg(any(linux_host, test))]
pub(crate) mod view;

pub(crate) mod protocol;

#[cfg(any(wayland_host, test))]
pub(crate) mod wayland_model;

#[cfg(any(x11_host, test))]
pub(crate) mod x11_model;

#[cfg(linux_host)]
mod session;

#[cfg(wayland_host)]
pub(crate) mod wayland;

#[cfg(x11_host)]
mod x11;

#[cfg(linux_host)]
pub(crate) mod source;
