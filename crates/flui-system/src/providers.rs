//! What a platform answers for each of the crate's capabilities.
//!
//! A platform states its answers as one [`Providers`] literal, a field per
//! capability, so a capability added to the crate does not compile until
//! every platform says whether it provides it or refuses it and why
//! (ADR-0154 §10: a refusal, never a stand-in). The plugin registers the
//! literal and decides nothing itself.

use flui_platform::capability::{
    Capability, CapabilityProvider, CapabilityRegistrar, ProviderContext,
};
use flui_platform::launch::LauncherCapability;
use flui_platform::sound::SoundCapability;
use flui_platform::text::spelling::SpellingCapability;
use flui_platform::{Unsupported, UnsupportedReason};

use crate::autostart::AutostartCapability;
use crate::dialog::{FileDialogCapability, MessageBoxCapability};
use crate::grant::GrantCapability;
use crate::notifications::NotificationCapability;
use crate::offer::{Offer, OfferedCapability};
use crate::os::OsCapability;
use crate::quick_actions::QuickActionCapability;
use crate::secrets::SecretCapability;
use crate::share::ShareCapability;
use crate::shortcuts::GlobalShortcutCapability;
use crate::status_icon::StatusIconCapability;
use crate::taskbar::TaskbarCapability;
use crate::user_dirs::UserDirCapability;

/// What a service that finds the application's things by its id answers one
/// that has none.
#[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
pub(crate) const NO_APP_ID: UnsupportedReason = UnsupportedReason::NotDeclared {
    what: "the application id ([app] id in flui.toml)",
};

/// A platform's answer for `C`.
pub(crate) enum Provision<C: Capability> {
    /// A provider, asked once per acquisition.
    Provided(Box<dyn CapabilityProvider<C>>),
    /// Every acquisition is refused, for this reason.
    Refused(UnsupportedReason),
}

impl<C: OfferedCapability> Provision<C> {
    /// `provider` answers for `C`. Does not build where [`OfferedCapability`] says this system has
    /// no `C`.
    pub(crate) fn provided(provider: impl CapabilityProvider<C>) -> Self {
        const {
            assert!(
                matches!(C::OFFERS.here(), Offer::Provided),
                "the table of `offer.rs` says this system refuses the service"
            );
        }
        Self::Provided(Box::new(provider))
    }

    /// This system has no `C`, for the reason [`OfferedCapability`] gives. Does not build where it
    /// has one.
    #[cfg_attr(
        any(windows, target_os = "macos"),
        expect(dead_code, reason = "Windows and macOS provide every service")
    )]
    pub(crate) fn refused() -> Self {
        Self::Refused(
            const {
                match C::OFFERS.here() {
                    Offer::Refused(reason) => reason,
                    Offer::Provided => {
                        panic!("the table of `offer.rs` says this system has the service")
                    }
                }
            },
        )
    }
}

impl<C: Capability> Provision<C> {
    /// A double answers for `C`, on any system.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn scripted(provider: impl CapabilityProvider<C>) -> Self {
        Self::Provided(Box::new(provider))
    }

    /// This system has `C`, and this process cannot reach it.
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    pub(crate) fn unavailable(reason: UnsupportedReason) -> Self {
        Self::Refused(reason)
    }

    fn register(self, registrar: &mut CapabilityRegistrar) {
        match self {
            Self::Provided(provider) => {
                registrar.provide::<C>(move |ctx: &ProviderContext<'_>| provider.provide(ctx));
            }
            Self::Refused(reason) => {
                registrar.provide::<C>(move |_: &ProviderContext<'_>| {
                    Err::<C::Handle, _>(Unsupported::of::<C>(reason))
                });
            }
        }
    }
}

/// A platform's answer for every capability of the crate.
pub(crate) struct Providers {
    pub(crate) launcher: Provision<LauncherCapability>,
    pub(crate) file_dialogs: Provision<FileDialogCapability>,
    pub(crate) message_boxes: Provision<MessageBoxCapability>,
    pub(crate) share: Provision<ShareCapability>,
    pub(crate) autostart: Provision<AutostartCapability>,
    pub(crate) global_shortcuts: Provision<GlobalShortcutCapability>,
    pub(crate) taskbar: Provision<TaskbarCapability>,
    pub(crate) user_dirs: Provision<UserDirCapability>,
    pub(crate) quick_actions: Provision<QuickActionCapability>,
    pub(crate) os: Provision<OsCapability>,
    pub(crate) grants: Provision<GrantCapability>,
    pub(crate) secrets: Provision<SecretCapability>,
    pub(crate) notifications: Provision<NotificationCapability>,
    pub(crate) status_icons: Provision<StatusIconCapability>,
    pub(crate) spelling: Provision<SpellingCapability>,
    pub(crate) sounds: Provision<SoundCapability>,
}

impl Providers {
    /// Register every answer.
    pub(crate) fn register(self, registrar: &mut CapabilityRegistrar) {
        // Destructured, so a field added to the struct is a field registered.
        let Self {
            launcher,
            file_dialogs,
            message_boxes,
            share,
            autostart,
            global_shortcuts,
            taskbar,
            user_dirs,
            quick_actions,
            os,
            grants,
            secrets,
            notifications,
            status_icons,
            spelling,
            sounds,
        } = self;
        launcher.register(registrar);
        file_dialogs.register(registrar);
        message_boxes.register(registrar);
        share.register(registrar);
        autostart.register(registrar);
        global_shortcuts.register(registrar);
        taskbar.register(registrar);
        user_dirs.register(registrar);
        quick_actions.register(registrar);
        os.register(registrar);
        grants.register(registrar);
        secrets.register(registrar);
        notifications.register(registrar);
        status_icons.register(registrar);
        spelling.register(registrar);
        sounds.register(registrar);
    }
}
