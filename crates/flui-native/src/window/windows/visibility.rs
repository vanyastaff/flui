//! What hides a window from the screen while it is shown: a cloak, a locked
//! session, the windows above it.

use std::{
    cell::Cell,
    sync::{Arc, atomic::AtomicBool},
};

use windows::Win32::{
    Foundation::HWND,
    Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
};

use super::proc::WindowContext;
use crate::lifecycle::windows::messages::{SessionChange, SessionSight};

/// What hides a window whose surface is shown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Occlusion {
    /// The desktop window manager cloaks the window.
    pub(crate) cloaked: bool,
    /// Whether the user's session is locked or has no display.
    pub(crate) session: SessionSight,
    /// Whether opaque desktop windows above this window cover all of its pixels.
    pub(crate) covered: bool,
}

/// What occludes a shown window in its snapshot.
pub(crate) struct Visibility {
    pub(super) occlusion: Cell<Occlusion>,
    pub(crate) covered_flag: Arc<AtomicBool>,
}

impl Visibility {
    /// A window in a session as it is now: locked or not, with a display or
    /// not.
    pub(crate) fn new() -> Self {
        Self {
            occlusion: Cell::new(Occlusion {
                cloaked: false,
                session: session_now(),
                covered: false,
            }),
            covered_flag: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl WindowContext {
    /// The session locked or unlocked, lost its display or got it back, as
    /// the lifecycle's hook tells the window ([`WindowStep::Session`]).
    pub(crate) fn change_session(&self, change: SessionChange) {
        let occlusion = self.visibility.occlusion.get();
        self.visibility.occlusion.set(Occlusion {
            session: occlusion.session.after(change),
            ..occlusion
        });
        self.settle_visibility();
    }

    /// Read whether the desktop window manager cloaks the window.
    pub(crate) fn refresh_cloaked(&self, hwnd: HWND) {
        let mut cloaked = 0_u32;
        // SAFETY: `cloaked` is a live `u32`, the size `DWMWA_CLOAKED` writes,
        // passed with that size.
        let read = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                (&raw mut cloaked).cast(),
                size_of::<u32>() as u32,
            )
        };
        if read.is_err() {
            return;
        }
        let occlusion = self.visibility.occlusion.get();
        let was_cloaked = occlusion.cloaked;
        let now_cloaked = cloaked != 0;
        self.visibility.occlusion.set(Occlusion {
            cloaked: now_cloaked,
            ..occlusion
        });
        // Returning from another virtual desktop uncloaks the window without re-entering
        // fullscreen; re-assert fullscreen taskbar demotion so Windows 11 keeps the taskbar behind.
        if was_cloaked && !now_cloaked && self.mode.get().is_fullscreen() {
            super::fullscreen::mark_fullscreen_window(hwnd, true);
        }
        self.settle_visibility();
    }

    pub(super) fn settle_visibility(&self) {
        // A cloak, a lock or a session without a display occludes a shown
        // window in its snapshot: read it again and publish it, which says
        // nothing when nothing changed.
        self.snapshot.invalidate();
        self.delivery.publish_state();
    }
}

/// Whether the session this process runs in is locked and whether it has a
/// display: a window opened while it is gets no message of either. Unknown
/// counts as unlocked and connected.
fn session_now() -> SessionSight {
    use windows::Win32::System::RemoteDesktop::{
        WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTS_SESSIONSTATE_LOCK, WTSDisconnected,
        WTSFreeMemory, WTSINFOEXW, WTSQuerySessionInformationW, WTSSessionInfoEx,
    };

    let mut buffer = windows::core::PWSTR::null();
    let mut bytes = 0_u32;
    // SAFETY: both out-parameters are live locals; on success the system
    // allocates `buffer`, freed below with `WTSFreeMemory`.
    let queried = unsafe {
        WTSQuerySessionInformationW(
            Some(WTS_CURRENT_SERVER_HANDLE),
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &raw mut buffer,
            &raw mut bytes,
        )
    };
    if queried.is_err() || buffer.is_null() {
        return SessionSight::default();
    }
    let sight = (bytes as usize >= size_of::<WTSINFOEXW>()).then(|| {
        // SAFETY: for `WTSSessionInfoEx` the buffer holds a `WTSINFOEXW`, at
        // least as many bytes as checked above, read without assuming the
        // allocation's alignment; level 1 is the union's only member.
        let info = unsafe { std::ptr::read_unaligned(buffer.0.cast::<WTSINFOEXW>()) };
        (info.Level == 1).then(|| {
            // SAFETY: `Level == 1` names the union's active member, which is
            // also its only one.
            let level = unsafe { info.Data.WTSInfoExLevel1 };
            SessionSight {
                locked: level.SessionFlags as u32 == WTS_SESSIONSTATE_LOCK,
                disconnected: level.SessionState == WTSDisconnected,
            }
        })
    });
    // SAFETY: the buffer the query allocated, freed once.
    unsafe { WTSFreeMemory(buffer.0.cast()) };
    sight.flatten().unwrap_or_default()
}
