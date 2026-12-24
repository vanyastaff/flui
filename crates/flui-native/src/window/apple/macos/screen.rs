//! Keeping the display lit for an AppKit window: an activity of the process's.

use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};

/// A display that neither dims nor sleeps, and a machine that does not sleep
/// under it, until this is dropped. `pmset -g assertions` names it by the
/// reason given here.
#[derive(Debug)]
pub(super) struct LitDisplay(Retained<ProtocolObject<dyn NSObjectProtocol>>);

impl LitDisplay {
    pub(super) fn begin() -> Self {
        Self(
            NSProcessInfo::processInfo().beginActivityWithOptions_reason(
                NSActivityOptions::IdleDisplaySleepDisabled,
                &NSString::from_str("The window keeps the display on"),
            ),
        )
    }
}

impl Drop for LitDisplay {
    fn drop(&mut self) {
        // SAFETY: the token is the one `beginActivityWithOptions:reason:`
        // returned, and it ends once.
        unsafe { NSProcessInfo::processInfo().endActivity(&self.0) };
    }
}
