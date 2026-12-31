//! How a Win32 window points its user at itself: its taskbar button flashes.

use std::cell::Cell;

use flui_platform::Attention;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    FLASHW_STOP, FLASHW_TIMERNOFG, FLASHW_TRAY, FLASHWINFO, FLASHWINFO_FLAGS, FlashWindowEx,
    GetForegroundWindow, SPI_GETFOREGROUNDFLASHCOUNT, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SystemParametersInfoW,
};

/// How often a taskbar button flashes where the user's own setting cannot be
/// read: what Windows ships with.
const SHIPPED_FLASHES: u32 = 7;

/// The flash of one window's taskbar button: what the window asked for since
/// the user was last in it.
#[derive(Debug, Default)]
pub(super) struct TaskbarFlash(Cell<Option<Attention>>);

impl TaskbarFlash {
    /// Point the user at `hwnd`, or stop. A window in the foreground is the one
    /// the user is in, so it asks for nothing.
    pub(super) fn ask(&self, hwnd: HWND, attention: Option<Attention>) {
        // SAFETY: a plain query with no arguments.
        if attention.is_some() && unsafe { GetForegroundWindow() } == hwnd {
            self.0.set(None);
            return;
        }
        self.0.set(attention);
        flash(hwnd, attention);
    }

    /// `hwnd` was hidden, without a button, and is shown: one that asked
    /// meanwhile asks now.
    pub(super) fn shown(&self, hwnd: HWND) {
        if let asked @ Some(_) = self.0.get() {
            self.ask(hwnd, asked);
        }
    }

    /// The user came to `hwnd`, or it is hidden: it asks for nothing more. A
    /// button that flashes a number of times does not hear of it itself.
    pub(super) fn end(&self, hwnd: HWND) {
        if self.0.take().is_some() {
            flash(hwnd, None);
        }
    }
}

fn flash(hwnd: HWND, attention: Option<Attention>) {
    let (flags, count) = flashing(attention, foreground_flash_count());
    let flash = FLASHWINFO {
        cbSize: u32::try_from(std::mem::size_of::<FLASHWINFO>())
            .expect("BUG: FLASHWINFO is a few bytes"),
        hwnd,
        dwFlags: flags,
        uCount: count,
        dwTimeout: 0,
    };
    // SAFETY: the pointer is to a live, initialised `FLASHWINFO` whose
    // `cbSize` matches its type, which Win32 reads only for the call. The
    // return value is the caption's state before the call, not a failure.
    let _ = unsafe { FlashWindowEx(&raw const flash) };
}

/// What `attention` is as a flash, for a user whose button flashes `count`
/// times as a window is refused the foreground (zero: until it is seen).
fn flashing(attention: Option<Attention>, count: u32) -> (FLASHWINFO_FLAGS, u32) {
    match attention {
        None => (FLASHW_STOP, 0),
        Some(Attention::Once) if count != 0 => (FLASHW_TRAY, count),
        Some(Attention::Once | Attention::UntilSeen) => (FLASHW_TRAY | FLASHW_TIMERNOFG, 0),
    }
}

/// The user's setting of how often a taskbar button flashes.
fn foreground_flash_count() -> u32 {
    let mut count = SHIPPED_FLASHES;
    // SAFETY: the action writes one `UINT` into `count`, which outlives the
    // call, and reads nothing else.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETFOREGROUNDFLASHCOUNT,
            0,
            Some((&raw mut count).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if read.is_ok() { count } else { SHIPPED_FLASHES }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Red-check: flash until seen for both, or end both after the count.
    /// ```diff windows
    /// src/window/windows/attention.rs
    /// -        Some(Attention::Once) if count != 0 => (FLASHW_TRAY, count),
    /// ```
    /// ```diff windows
    /// src/window/windows/attention.rs
    /// -        Some(Attention::Once | Attention::UntilSeen) => (FLASHW_TRAY | FLASHW_TIMERNOFG, 0),
    /// +        Some(Attention::Once | Attention::UntilSeen) => (FLASHW_TRAY, count),
    /// ```
    #[test]
    fn one_request_ends_by_itself_and_the_other_once_the_window_is_seen() {
        assert_eq!(
            flashing(Some(Attention::Once), 7),
            (FLASHW_TRAY, 7),
            "as often as the user's setting says"
        );
        let until_seen = (FLASHW_TRAY | FLASHW_TIMERNOFG, 0);
        assert_eq!(flashing(Some(Attention::UntilSeen), 7), until_seen);
        assert_eq!(
            flashing(Some(Attention::Once), 0),
            until_seen,
            "a user who asked for no end"
        );
        assert_eq!(flashing(None, 7), (FLASHW_STOP, 0));
    }
}
