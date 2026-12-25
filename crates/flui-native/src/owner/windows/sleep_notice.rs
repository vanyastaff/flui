//! Hearing of the machine's sleeps where Windows does not say by itself.

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Power::{
    HPOWERNOTIFY, RegisterSuspendResumeNotification, UnregisterSuspendResumeNotification,
};
use windows::Win32::UI::WindowsAndMessaging::DEVICE_NOTIFY_WINDOW_HANDLE;

/// A window's subscription to the sleeps of a machine with Modern Standby,
/// which sends every window `WM_POWERBROADCAST` for hibernation alone
/// (<https://learn.microsoft.com/windows/win32/w8cookbook/desktop-activity-moderator>);
/// ends as this is dropped. Elsewhere the window hears the same sleep and the
/// same resume twice.
#[derive(Debug)]
pub(crate) struct SleepNotice(HPOWERNOTIFY);

impl SleepNotice {
    /// Subscribe the live window `hwnd`.
    pub(crate) fn to(hwnd: HWND) -> windows::core::Result<Self> {
        // SAFETY: the flag says that the recipient is a window, which `hwnd`
        // names; the system refuses one that is gone.
        unsafe { RegisterSuspendResumeNotification(hwnd.into(), DEVICE_NOTIFY_WINDOW_HANDLE) }
            .map(Self)
    }
}

impl Drop for SleepNotice {
    fn drop(&mut self) {
        // SAFETY: the subscription is this value's own and ended here alone. The
        // system refuses one whose window is gone, which leaves nothing to end.
        let _ = unsafe { UnregisterSuspendResumeNotification(self.0) };
    }
}
