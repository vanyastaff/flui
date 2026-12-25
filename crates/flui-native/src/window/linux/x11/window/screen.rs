//! What keeps an X11 window's screen on: the server's own screen saver and
//! power saving suspended (`MIT-SCREEN-SAVER`), and the desktop's session kept
//! from idling ([`BusyDesktop`]).
//!
//! Both are asked. A bare window manager leaves the screen to the server, which
//! a desktop turns off in favour of an idle timer of its own.

use std::sync::Arc;

use x11rb::connection::Connection as _;
use x11rb::protocol::screensaver::{self, ConnectionExt as _};

use crate::owner::linux::x11::X11Connection;
use crate::window::linux::desktop_idle::BusyDesktop;

/// The version that brought `Suspend`.
const VERSION: (u8, u8) = (1, 1);

/// Initialise the screen saver extension on `xcb`: whether the server has it at
/// a version that suspends its saver.
pub(super) fn initialize_screen_saver(xcb: &x11rb::xcb_ffi::XCBConnection) -> bool {
    use x11rb::connection::RequestConnection as _;

    let present = matches!(
        xcb.extension_information(screensaver::X11_EXTENSION_NAME),
        Ok(Some(_))
    );
    present
        && xcb
            .screensaver_query_version(VERSION.0, VERSION.1)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .is_some_and(|version| {
                (version.server_major_version, version.server_minor_version)
                    >= (VERSION.0.into(), VERSION.1.into())
            })
}

/// What keeps a window's screen on.
#[derive(Debug)]
pub(super) struct LitScreen {
    _saver: Option<SuspendedSaver>,
    _busy: BusyDesktop,
}

impl LitScreen {
    /// Suspend the saver of the server of `connection` where it has one to
    /// (`saver`), and keep the desktop `busy`.
    pub(super) fn of(connection: &Arc<X11Connection>, saver: bool, busy: BusyDesktop) -> Self {
        Self {
            _saver: saver.then(|| SuspendedSaver::of(connection)),
            _busy: busy,
        }
    }
}

/// The server's screen saver, suspended until this is dropped. The server counts
/// the suspensions of a client and forgets them with its connection.
#[derive(Debug)]
struct SuspendedSaver(Arc<X11Connection>);

impl SuspendedSaver {
    fn of(connection: &Arc<X11Connection>) -> Self {
        let saver = Self(Arc::clone(connection));
        saver.suspend(true);
        saver
    }

    fn suspend(&self, suspended: bool) {
        let xcb = self.0.xcb();
        let sent = xcb
            .screensaver_suspend(suspended.into())
            .map(x11rb::cookie::VoidCookie::ignore_error)
            .and_then(|()| xcb.flush());
        if let Err(error) = sent {
            tracing::debug!(%error, suspended, "the X11 screen saver hears nothing");
        }
    }
}

impl Drop for SuspendedSaver {
    fn drop(&mut self) {
        self.suspend(false);
    }
}
