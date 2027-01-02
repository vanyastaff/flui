//! Which service each system has.
//!
//! The table below is the one place that says it. A platform's providers are built against the
//! column of their system: [`Provision::provided`](crate::providers::Provision::provided) does not
//! build for a service the column refuses, and [`Provision::refused`](crate::providers::Provision::refused)
//! takes its reason from the column and does not build for one it provides. The test beside it
//! compares every column with `crates/flui-native/platform-parity.toml`, so the systems no test of
//! this crate runs on are held too.

use flui_platform::UnsupportedReason;
use flui_platform::capability::Capability;
use flui_platform::launch::LauncherCapability;
use flui_platform::sound::SoundCapability;
use flui_platform::text::spelling::SpellingCapability;

use crate::autostart::AutostartCapability;
use crate::dialog::{FileDialogCapability, MessageBoxCapability};
use crate::grant::GrantCapability;
use crate::notifications::NotificationCapability;
use crate::os::OsCapability;
use crate::quick_actions::QuickActionCapability;
use crate::secrets::SecretCapability;
use crate::share::ShareCapability;
use crate::shortcuts::GlobalShortcutCapability;
use crate::status_icon::StatusIconCapability;
use crate::taskbar::TaskbarCapability;
use crate::user_dirs::UserDirCapability;

/// Whether a system has a service.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Offer {
    /// A provider answers. It may still refuse an application that did not declare what the system
    /// asks for, or a device without the thing.
    Provided,
    /// Every acquisition is refused, for this reason.
    Refused(UnsupportedReason),
}

/// Whether each system has one service.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(
    any(not(test), target_arch = "wasm32"),
    expect(dead_code, reason = "a build reads the column of its own system")
)]
pub(crate) struct Offers {
    pub(crate) windows: Offer,
    pub(crate) macos: Offer,
    pub(crate) linux: Offer,
    pub(crate) ios: Offer,
    pub(crate) android: Offer,
    pub(crate) web: Offer,
}

impl Offers {
    /// The answer of the system this build is for. One FLUI has no providers on yet refuses all.
    pub(crate) const fn here(self) -> Offer {
        #[cfg(windows)]
        return self.windows;
        #[cfg(target_os = "macos")]
        return self.macos;
        #[cfg(target_os = "linux")]
        return self.linux;
        #[cfg(target_os = "ios")]
        return self.ios;
        #[cfg(target_os = "android")]
        return self.android;
        #[cfg(target_arch = "wasm32")]
        return self.web;
        #[cfg(not(any(
            windows,
            target_os = "macos",
            target_os = "linux",
            target_os = "ios",
            target_os = "android",
            target_arch = "wasm32"
        )))]
        return Offer::Refused(UnsupportedReason::NotYetOnThisHost);
    }
}

/// A capability with a line in the table.
pub(crate) trait OfferedCapability: Capability {
    /// Its line.
    const OFFERS: Offers;
}

/// `yes`: provided. `no`: no device of this system has it. `later`: the system has it, and FLUI has
/// no path to it yet.
macro_rules! answer {
    (yes) => {
        Offer::Provided
    };
    (no) => {
        Offer::Refused(UnsupportedReason::NotOnThisPlatform)
    };
    (later) => {
        Offer::Refused(UnsupportedReason::NotYetOnThisHost)
    };
}

macro_rules! offers {
    ($($capability:ident: $windows:tt $macos:tt $linux:tt $ios:tt $android:tt $web:tt;)+) => {
        $(impl OfferedCapability for $capability {
            const OFFERS: Offers = Offers {
                windows: answer!($windows),
                macos: answer!($macos),
                linux: answer!($linux),
                ios: answer!($ios),
                android: answer!($android),
                web: answer!($web),
            };
        })+

        /// Every line, by the capability's name.
        #[cfg(all(test, not(target_arch = "wasm32")))]
        const TABLE: &[(&str, Offers)] = &[
            $((<$capability as Capability>::NAME, <$capability as OfferedCapability>::OFFERS),)+
        ];
    };
}

// No portal shows a message box or a share sheet, and a Linux desktop reads the actions of an icon
// from the desktop entry. Of a browser, its own manifest declares the actions, a page has no store
// its scripts cannot read, and the page's text is checked and its sounds are played by nobody else.
#[rustfmt::skip]
offers! {
    //                        windows macos linux ios android web
    LauncherCapability:       yes yes yes yes yes yes;
    FileDialogCapability:     yes yes yes yes yes yes;
    MessageBoxCapability:     yes yes no  yes yes yes;
    ShareCapability:          yes yes no  yes yes yes;
    AutostartCapability:      yes yes yes no  no  no;
    GlobalShortcutCapability: yes yes yes no  no  no;
    TaskbarCapability:        yes yes yes yes no  yes;
    UserDirCapability:        yes yes yes yes yes no;
    QuickActionCapability:    yes yes no  yes yes no;
    OsCapability:             yes yes yes yes yes no;
    GrantCapability:          yes yes yes yes yes later;
    SecretCapability:         yes yes yes yes yes no;
    NotificationCapability:   yes yes yes yes yes yes;
    StatusIconCapability:     yes yes yes no  no  no;
    SpellingCapability:       yes yes yes yes yes no;
    SoundCapability:          yes yes yes yes yes no;
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::{Offer, TABLE};
    use crate::parity_marks::{Mark, Marks};
    use flui_platform::UnsupportedReason;

    /// Each system provides what the parity document says it has, and refuses what it says it has
    /// not: for good where the system has no such thing.
    #[test]
    fn the_table_says_what_the_parity_document_says() {
        let marks = Marks::read();
        let mut disagreements = Vec::new();
        for &(name, offers) in TABLE {
            for (column, offer) in [
                ("windows", offers.windows),
                ("macos", offers.macos),
                ("wayland", offers.linux),
                ("x11", offers.linux),
                ("ios", offers.ios),
                ("android", offers.android),
                ("web", offers.web),
            ] {
                let mark = marks.of(name, column);
                // A row may ask for more than the service, so one that is missing may be refused
                // for either reason.
                let agrees = match (mark, offer) {
                    (Mark::There, Offer::Provided) | (Mark::Missing, Offer::Refused(_)) => true,
                    (Mark::NoSuchThing, Offer::Refused(reason)) => {
                        reason == UnsupportedReason::NotOnThisPlatform
                    }
                    (Mark::There, Offer::Refused(_))
                    | (Mark::Missing | Mark::NoSuchThing, Offer::Provided) => false,
                };
                if !agrees {
                    disagreements.push(format!("{name} on {column}: {offer:?}, marked {mark:?}"));
                }
            }
        }
        assert!(disagreements.is_empty(), "{disagreements:#?}");
    }
}
