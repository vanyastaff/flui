//! The system's Low Power Mode, which macOS 12 and later have.
//!
//! The built-in panel slows down in it, which the displays read; an external monitor does not,
//! so a window shows each of its frames for several refreshes of a fast one (ADR-0518).

use crate::version::gate::{Gate, apple::MacOSVersion};

#[cfg(target_os = "macos")]
pub(crate) use system::LowPowerMode;

/// `NSProcessInfo.isLowPowerModeEnabled` and `NSProcessInfoPowerStateDidChangeNotification`
/// (macOS 12). Before them the system has no Low Power Mode, and a screen paces at what its
/// mode says.
#[derive(Debug, Clone, Copy)]
struct ProcessPowerState;

impl Gate for ProcessPowerState {
    type Version = MacOSVersion;
    const SINCE: u64 = MacOSVersion::new(12, 0, 0).rank();
}

#[cfg(target_os = "macos")]
mod system {
    //! What `NSProcessInfo` says of it.

    #![expect(
        unsafe_code,
        reason = "the notification's name is Foundation's static, found by its symbol"
    )]

    use std::ptr::NonNull;

    use objc2_foundation::{NSNotificationCenter, NSNotificationName, NSProcessInfo};

    use super::ProcessPowerState;
    use crate::owner::apple::macos::observation::Observation;
    use crate::owner::panic_boundary::AfterPanic;
    use crate::version::gate::{
        Since,
        apple::{AppleVersion, MacOSVersion},
    };

    /// The Low Power Mode of a system that has one.
    #[derive(Debug, Clone, Copy)]
    pub(crate) struct LowPowerMode(Since<ProcessPowerState>);

    impl LowPowerMode {
        /// That of the running system, whose version is read here; `None` before macOS 12.
        pub(crate) fn of_this_system() -> Option<Self> {
            Self::since(MacOSVersion::from_reported(AppleVersion::read()))
        }

        /// That of a system of `version`.
        pub(crate) fn since(version: MacOSVersion) -> Option<Self> {
            version.since::<ProcessPowerState>().map(Self)
        }

        /// Whether the system is in it now. Any thread.
        #[expect(
            clippy::unused_self,
            reason = "the value is the proof that the system has the property"
        )]
        pub(crate) fn is_on(self) -> bool {
            NSProcessInfo::processInfo().isLowPowerModeEnabled()
        }

        /// Call `changed` as the system enters or leaves it, on whichever thread Foundation tells of
        /// it, for as long as the observation is kept. `None`, and a warning, where the running
        /// Foundation names no such notification, although a system of its version should: the
        /// mode is then read when something else has its reader look again. Nothing of the
        /// caller's is borrowed meanwhile.
        pub(crate) fn observe(
            self,
            changed: impl Fn() + Send + Sync + 'static,
        ) -> Option<Observation> {
            let name = self
                .change_name()
                .inspect_err(|error| {
                    tracing::warn!(%error, "a change of Low Power Mode is not observed");
                })
                .ok()?;
            let center = NSNotificationCenter::defaultCenter();
            let after_panic = AfterPanic::Answer(|()| ());
            Some(Observation::new(center, name, after_panic, changed))
        }

        /// Looked up by name and not linked: the constant is macOS 12's, and a binary that linked it
        /// would not load on the releases below it this crate runs on.
        #[expect(
            clippy::unused_self,
            reason = "the value is the proof that the system has the notification"
        )]
        fn change_name(self) -> Result<&'static NSNotificationName, ChangeUntold> {
            // SAFETY: `RTLD_DEFAULT` searches the images the process loaded, which include
            // Foundation; the name is NUL-terminated.
            let address = unsafe {
                libc::dlsym(
                    libc::RTLD_DEFAULT,
                    c"NSProcessInfoPowerStateDidChangeNotification".as_ptr(),
                )
            };
            let constant = NonNull::new(address.cast::<Option<&'static NSNotificationName>>())
                .ok_or(ChangeUntold::NotExported)?;
            // SAFETY: Foundation exports the symbol as an initialised, immutable
            // `NSNotificationName` variable: a pointer, null or to a string that lives for the
            // process, which is what the pointee type holds.
            unsafe { constant.read() }.ok_or(ChangeUntold::Null)
        }
    }

    /// Why a change of Low Power Mode cannot be observed on a system that has the mode.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
    enum ChangeUntold {
        /// No loaded image exports the constant.
        #[error("no loaded image exports `NSProcessInfoPowerStateDidChangeNotification`")]
        NotExported,
        /// The constant is there and holds no name.
        #[error("`NSProcessInfoPowerStateDidChangeNotification` holds no name")]
        Null,
    }
}

#[cfg(test)]
mod tests {
    use super::ProcessPowerState;
    use crate::version::gate::apple::MacOSVersion;

    #[test]
    fn process_power_state_gate_table() {
        let failures = crate::version::gate::testing::row::<ProcessPowerState>(
            "ProcessPowerState",
            MacOSVersion::new(11, 99, 99),
            MacOSVersion::new(12, 0, 0),
            MacOSVersion::UNKNOWN,
        );
        assert!(failures.is_empty(), "{failures:#?}");
    }
}
