//! Whether other programs see a Win32 window in what they read of the screen:
//! its display affinity.

use flui_platform::PlatformFailure;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
};

/// Keep `hwnd` out of captures, or let them have it again.
///
/// From Windows 10 2004 (build 19041) on a capture shows what is behind the
/// window. An earlier build takes the same value for `WDA_MONITOR`, whose
/// captures show the window's place black: its content stays out of them too.
pub(super) fn exclude(hwnd: HWND, excluded: bool) -> Result<(), PlatformFailure> {
    let affinity = if excluded {
        WDA_EXCLUDEFROMCAPTURE
    } else {
        WDA_NONE
    };
    // SAFETY: an `HWND` is an opaque handle Win32 validates on every call, and
    // it refuses a window of another process.
    unsafe { SetWindowDisplayAffinity(hwnd, affinity) }.map_err(|error| PlatformFailure::Failed {
        message: error.to_string(),
    })
}
