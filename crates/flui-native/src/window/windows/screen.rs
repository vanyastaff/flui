//! Keeping the display lit for a Win32 window: a power request of the kernel's.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

use flui_platform::PlatformFailure;
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::System::Power::{
    HPOWERNOTIFY, PowerClearRequest, PowerCreateRequest, PowerRequestDisplayRequired,
    PowerRequestSystemRequired, PowerSetRequest, RegisterSuspendResumeNotification,
    UnregisterSuspendResumeNotification,
};
use windows::Win32::System::SystemServices::POWER_REQUEST_CONTEXT_VERSION;
use windows::Win32::System::Threading::{
    POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0,
};
use windows::Win32::UI::WindowsAndMessaging::DEVICE_NOTIFY_WINDOW_HANDLE;
use windows::core::{PWSTR, w};

/// A display that stays on, and a machine that does not sleep under it, until
/// this is dropped.
///
/// The display's request alone would let the machine fall asleep. The system
/// ends both as the user puts it to sleep by hand, after which the window asks
/// again, and the machine's five minutes after its time to sleep where one with
/// Modern Standby runs on its battery
/// (<https://learn.microsoft.com/windows/win32/api/winbase/nf-winbase-powersetrequest>).
#[derive(Debug)]
pub(super) struct LitDisplay {
    request: OwnedHandle,
    /// `None` where the system refuses to tell: the hold is good until the
    /// first sleep.
    _back: Option<ResumeNotice>,
}

impl LitDisplay {
    /// Ask the kernel for it, for the window `hwnd`, which hears
    /// (`PBT_APMRESUMESUSPEND`) when to ask again. `powercfg /requests` names
    /// it by the reason given here.
    pub(super) fn request(hwnd: HWND) -> Result<Self, PlatformFailure> {
        let refused = |error: windows::core::Error| PlatformFailure::Failed {
            message: error.to_string(),
        };
        let context = REASON_CONTEXT {
            Version: POWER_REQUEST_CONTEXT_VERSION,
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 {
                SimpleReasonString: PWSTR(
                    w!("The window keeps the display on").as_ptr().cast_mut(),
                ),
            },
        };
        // SAFETY: the context lives through the call, and names the string its
        // flags say it holds, which the kernel copies and does not write to.
        let request = unsafe { PowerCreateRequest(&raw const context) }.map_err(refused)?;
        // SAFETY: the call above made the handle, and nothing else owns it.
        let request = unsafe { OwnedHandle::from_raw_handle(request.0) };
        let display = Self {
            request,
            _back: ResumeNotice::to(hwnd),
        };
        for kind in [PowerRequestSystemRequired, PowerRequestDisplayRequired] {
            // SAFETY: the handle is the open power request `display` owns.
            unsafe { PowerSetRequest(display.raw(), kind) }.map_err(refused)?;
        }
        Ok(display)
    }

    fn raw(&self) -> HANDLE {
        HANDLE(self.request.as_raw_handle())
    }
}

impl Drop for LitDisplay {
    fn drop(&mut self) {
        for kind in [PowerRequestDisplayRequired, PowerRequestSystemRequired] {
            // SAFETY: the handle is open until this returns. A request that was
            // never set is refused, which leaves nothing to clear.
            let _ = unsafe { PowerClearRequest(self.raw(), kind) };
        }
    }
}

/// A window's subscription to the sleeps of a machine with Modern Standby,
/// which sends every window `WM_POWERBROADCAST` for hibernation alone; ends as
/// this is dropped. Elsewhere the window hears the same resume twice.
#[derive(Debug)]
struct ResumeNotice(HPOWERNOTIFY);

impl ResumeNotice {
    fn to(hwnd: HWND) -> Option<Self> {
        // SAFETY: the flag says that the recipient is a window, which `hwnd`
        // names; the system refuses one that is gone.
        let notice =
            unsafe { RegisterSuspendResumeNotification(hwnd.into(), DEVICE_NOTIFY_WINDOW_HANDLE) };
        notice.map(Self).inspect_err(|error| {
            tracing::warn!(%error, "the end of a sleep is not told, which ends the display's hold");
        }).ok()
    }
}

impl Drop for ResumeNotice {
    fn drop(&mut self) {
        // SAFETY: the subscription is this value's own and ended here alone. The
        // system refuses one whose window is gone, which leaves nothing to end.
        let _ = unsafe { UnregisterSuspendResumeNotification(self.0) };
    }
}
