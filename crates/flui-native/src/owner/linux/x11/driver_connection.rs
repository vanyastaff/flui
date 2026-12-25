//! The connection to the X server that a graphics driver presents the host's windows on.
//!
//! A driver reads the connection it is given, on the thread that draws and on threads of its
//! own: Mesa keeps one for each swap chain, which sleeps until the server completes a present.
//! libxcb keeps for the connection's owner whatever else such a read brings, where the loop's
//! `poll` on the socket does not see it, so a key that came with a completion would wait there
//! until something else woke the loop. The loop's own connection ([`X11Connection`]) is
//! therefore never handed out: a window is the server's, whichever client presents to it.

use std::sync::Arc;

use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, RawDisplayHandle, XcbDisplayHandle,
};
use x11rb::connection::Connection as _;
use x11rb::xcb_ffi::XCBConnection;

use super::{MAX_TURN_EVENTS, X11Connection};
use crate::error::PlatformError;

/// The connection every surface target and display handle of an X11 host names. It lives for
/// as long as one of them does, and the loop's with it: the server destroys the windows of a
/// client that is gone, and a surface may outlive its window's handler
/// (`flui_platform::SurfaceTarget::keep_past_close`).
pub(crate) struct DriverConnection {
    xcb: XCBConnection,
    /// The connection the windows are made on.
    host: Arc<X11Connection>,
}

impl std::fmt::Debug for DriverConnection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DriverConnection")
            .field("host", &self.host)
            .finish_non_exhaustive()
    }
}

impl DriverConnection {
    /// Connect to the X server `DISPLAY` names, as `host`, whose windows are presented on this
    /// connection, was just connected.
    ///
    /// # Errors
    /// [`PlatformError::Init`] when the server refuses another client.
    pub(crate) fn connect(host: Arc<X11Connection>) -> Result<Arc<Self>, PlatformError> {
        let (xcb, _) = XCBConnection::connect(None).map_err(|error| PlatformError::Init {
            message: format!("the X server takes no connection for the graphics driver: {error}"),
        })?;
        Ok(Arc::new(Self { xcb, host }))
    }

    /// Send what a driver left in the connection's buffer, and drop what the server sent it
    /// and no driver takes.
    ///
    /// Mesa frees the images of a swap chain without a flush, so the server would keep those of
    /// a closed window until another one presents. And the server tells every client of a
    /// change of the keyboard's or the pointer's mapping, asked for or not, which libxcb would
    /// keep until the connection ends. What a driver selected waits in queues of its own.
    pub(crate) fn settle(&self) {
        if let Err(error) = self.xcb.flush() {
            tracing::debug!(%error, "cannot send what a graphics driver asked of the X server");
        }
        for _ in 0..MAX_TURN_EVENTS {
            let Ok(Some(_)) = self.xcb.poll_for_raw_event() else {
                return;
            };
        }
    }
}

impl HasDisplayHandle for DriverConnection {
    #[expect(
        unsafe_code,
        reason = "a raw display handle is borrowed for as long as the connection lives"
    )]
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        let raw = std::ptr::NonNull::new(self.xcb.get_raw_xcb_connection());
        let screen =
            i32::try_from(self.host.screen_number()).map_err(|_| HandleError::Unavailable)?;
        // SAFETY: the libxcb connection the pointer names closes only when this value drops,
        // and the borrow cannot outlive the `&self` it is made from.
        Ok(unsafe {
            DisplayHandle::borrow_raw(RawDisplayHandle::Xcb(XcbDisplayHandle::new(raw, screen)))
        })
    }
}

impl flui_platform::DisplayConnection for DriverConnection {}
