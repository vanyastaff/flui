//! The Apple host: macOS (AppKit) and iOS (UIKit) share one table, and the
//! target operating system picks the type that fills each position.

use std::rc::Rc;
use std::sync::Arc;

#[cfg(target_os = "ios")]
use crate::accessibility::apple::IosAccessibility;
#[cfg(target_os = "macos")]
use crate::accessibility::apple::MacosAccessibility;
#[cfg(target_os = "ios")]
use crate::clipboard::apple::IOSClipboard;
#[cfg(target_os = "macos")]
use crate::clipboard::apple::MacOSClipboard;
#[cfg(target_os = "ios")]
use crate::display::apple::ios::IosDisplays;
#[cfg(target_os = "macos")]
use crate::display::apple::macos::MacosDisplays;
#[cfg(target_os = "macos")]
use crate::drag::apple::AppKitDrops;
use crate::error::PlatformError;
#[cfg(target_os = "ios")]
use crate::haptics::apple::IOSHaptics;
#[cfg(target_os = "macos")]
use crate::haptics::apple::MacHaptics;
use crate::host::{Absent, Host, position};
#[cfg(target_os = "ios")]
use crate::input::apple::ios::TouchInputState;
#[cfg(target_os = "macos")]
use crate::input::apple::macos::ViewInputs;
#[cfg(target_os = "macos")]
use crate::lifecycle::apple::macos::SystemNoticeSources;
use crate::lifecycle::notice::SystemNotices;
use crate::owner::app_delivery::AppDelivery;
#[cfg(target_os = "ios")]
use crate::owner::apple::IOSLoop;
#[cfg(target_os = "macos")]
use crate::owner::apple::MacOSLoop;
#[cfg(target_os = "ios")]
use crate::owner::apple::ios::{IosHost, UIKitPreferences, ViewTouches};
#[cfg(target_os = "macos")]
use crate::owner::apple::macos::content_view::ViewHooks;
#[cfg(target_os = "macos")]
use crate::owner::apple::macos::{LoopControl, MacosHost, NoticeSources};
use crate::owner::notices::NoticeChannel;
use crate::owner::signal::OwnerSignal;
#[cfg(target_os = "macos")]
use crate::owner::sources::SystemPreferenceSource;
use crate::platform::HostPlatform;
#[cfg(target_os = "ios")]
use crate::preferences::apple::ios::IOSPreferences;
#[cfg(target_os = "macos")]
use crate::preferences::apple::macos::appkit_preferences;
use crate::storage::UserDataDirs;
#[cfg(target_os = "ios")]
use crate::text::apple::ios::IosTextSizing;
#[cfg(target_os = "macos")]
use crate::text::apple::macos::{MacOSTextInput, TextView};
#[cfg(target_os = "ios")]
use crate::window::apple::ios::{IOSSystemChrome, IOSWindow, IOSWindows};
#[cfg(target_os = "macos")]
use crate::window::apple::macos::{MacOSWindow, MacOSWindows};

/// The Apple host's table.
#[derive(Debug)]
pub struct Apple;

impl Host for Apple {
    #[cfg(target_os = "macos")]
    const NAME: &'static str = "macOS (AppKit)";
    #[cfg(target_os = "ios")]
    const NAME: &'static str = "iOS (UIKit)";

    #[cfg(target_os = "macos")]
    type Loop = MacOSLoop;
    #[cfg(target_os = "ios")]
    type Loop = IOSLoop;

    #[cfg(target_os = "macos")]
    type Window = MacOSWindow;
    #[cfg(target_os = "ios")]
    type Window = IOSWindow;

    #[cfg(target_os = "macos")]
    type Displays = MacOSLoop;
    #[cfg(target_os = "ios")]
    type Displays = IOSLoop;

    #[cfg(target_os = "macos")]
    type Input = MacOSLoop;
    #[cfg(target_os = "ios")]
    type Input = Absent<position::Input>;

    #[cfg(target_os = "macos")]
    type Text = MacOSTextInput;
    #[cfg(target_os = "ios")]
    type Text = IosTextSizing;

    #[cfg(target_os = "macos")]
    type Accessibility = MacosAccessibility;
    #[cfg(target_os = "ios")]
    type Accessibility = IosAccessibility;

    #[cfg(target_os = "macos")]
    type Clipboard = MacOSClipboard;
    #[cfg(target_os = "ios")]
    type Clipboard = IOSClipboard;

    type PrimarySelection = Absent<position::PrimarySelection>;

    #[cfg(target_os = "macos")]
    type Drag = MacOSLoop;
    #[cfg(target_os = "ios")]
    type Drag = Absent<position::Drag>;

    #[cfg(target_os = "macos")]
    type Haptics = MacHaptics;
    #[cfg(target_os = "ios")]
    type Haptics = IOSHaptics;

    #[cfg(target_os = "macos")]
    type Preferences = MacOSLoop;
    #[cfg(target_os = "ios")]
    type Preferences = IOSLoop;

    #[cfg(target_os = "macos")]
    type Lifecycle = MacOSLoop;
    #[cfg(target_os = "ios")]
    type Lifecycle = IOSLoop;

    #[cfg(target_os = "macos")]
    type Chrome = Absent<position::Chrome>;
    #[cfg(target_os = "ios")]
    type Chrome = IOSSystemChrome;

    type Storage = UserDataDirs;
}

/// The macOS platform: AppKit windows, the `NSPasteboard` clipboard and the
/// `NSApplication` run loop.
///
/// The windows are AppKit's (`window::apple::macos`); their input reaches each
/// window's content view (`owner::apple::macos::content_view`), which hands
/// its events to the input (`input::apple::macos`) and its
/// `NSTextInputClient` methods to the text input (`text::apple::macos`,
/// ADR-0069): `keyDown:` is a gate, so one press reaches the application
/// exactly once, either as a composition or commit or as a key event. The displays are read
/// from `NSScreen.screens`, each keyed by its UUID with the refresh period of
/// its current mode, and read again after
/// `NSApplicationDidChangeScreenParametersNotification`. AppKit's loop takes
/// no instant to wake at, so the loop's wake pump delivers the wake deadline
/// the application asks for (`owner::apple::macos`).
///
/// ```rust,ignore
/// use flui_native::{MacOSPlatform, Platform};
///
/// let platform = MacOSPlatform::try_new()?;
/// // `App` implements `AppHandler`: its `ready` is the bootstrap.
/// Box::new(platform).run(Rc::new(App::default()))?;
/// ```
#[cfg(target_os = "macos")]
pub type MacOSPlatform = HostPlatform<Apple>;
// Owner-local (ADR-0327 §5): the platform belongs to the main thread that
// built it; another thread reaches it through its proxy.
#[cfg(target_os = "macos")]
static_assertions::assert_not_impl_any!(MacOSPlatform: Send, Sync);

/// The iOS platform: UIKit scenes and `UIApplicationMain`.
///
/// `UIApplicationMain` owns the main thread for the process's life, and UIKit
/// is main-thread-only, so every window, view and pasteboard access happens on
/// that thread; the only background work is Grand Central Dispatch's (the
/// loop's executor). The loop runs the bootstrap from the
/// application delegate and attaches each scene's window from the scene
/// delegate (`owner::apple::ios`); a `CADisplayLink` paces the frames.
///
/// The target is the iOS floor (`platform-support.toml`). `objc2`'s bindings
/// span later releases, so a call the SDK marks newer than the floor takes the
/// proof a version gate hands out (`version::gate`, ADR-0244):
/// `UIScreen.potentialEDRHeadroom` (iOS 16) is one, and before iOS 16 a screen
/// reports no extended-range headroom.
#[cfg(target_os = "ios")]
pub type IOSPlatform = HostPlatform<Apple>;

// Owner-local (ADR-0327 §5): the platform belongs to the main thread that
// built it; another thread reaches it through its proxy.
#[cfg(target_os = "ios")]
static_assertions::assert_not_impl_any!(IOSPlatform: Send, Sync);

#[cfg(target_os = "macos")]
impl MacosHost for Apple {
    fn displays(
        main: objc2::MainThreadMarker,
    ) -> Arc<dyn crate::owner::apple::macos::HostDisplays> {
        Arc::new(MacosDisplays::new(main))
    }

    fn preferences(signal: &Arc<OwnerSignal>) -> Box<dyn SystemPreferenceSource> {
        Box::new(appkit_preferences(signal))
    }

    fn notices(app: &Rc<AppDelivery>) -> Rc<dyn NoticeChannel> {
        Rc::new(SystemNotices::new(Rc::clone(app)))
    }

    fn notice_sources(
        notices: &Rc<dyn NoticeChannel>,
        control: &Arc<LoopControl>,
        main: objc2::MainThreadMarker,
    ) -> Box<dyn NoticeSources> {
        Box::new(SystemNoticeSources::new(notices, control, main))
    }

    fn view_hooks() -> ViewHooks {
        ViewHooks {
            input: || Box::new(ViewInputs::default()),
            text: || Box::new(TextView::default()),
            drops: Rc::new(AppKitDrops::default()),
        }
    }
}

#[cfg(target_os = "ios")]
impl IosHost for Apple {
    fn displays(
        marker: objc2::MainThreadMarker,
    ) -> Arc<dyn crate::owner::apple::ios::HostDisplays> {
        Arc::new(IosDisplays::new(marker))
    }

    fn preferences(
        signal: &Arc<OwnerSignal>,
        marker: objc2::MainThreadMarker,
    ) -> Box<dyn UIKitPreferences> {
        Box::new(IOSPreferences::new(signal, marker))
    }

    fn notices(app: &Rc<AppDelivery>) -> Rc<dyn NoticeChannel> {
        Rc::new(SystemNotices::new(Rc::clone(app)))
    }

    fn view_touches() -> Box<dyn ViewTouches> {
        Box::new(TouchInputState::default())
    }
}

#[cfg(target_os = "macos")]
impl HostPlatform<Apple> {
    /// Create a new macOS platform.
    ///
    /// # Errors
    ///
    /// [`PlatformError::UnsupportedOs`] on a release below FLUI's floor, as a
    /// second line behind the binary's own minimum (ADR-0244 §3);
    /// [`PlatformError::Init`] when the application or its loop cannot be set
    /// up.
    pub fn try_new() -> Result<Self, PlatformError> {
        crate::version::gate::refuse_below_floor(
            crate::version::gate::apple::MacOSVersion::from_reported(
                crate::version::gate::apple::AppleVersion::read(),
            ),
        )?;
        // The loop keeps the open windows itself; what they share is the
        // table's window-level positions.
        Self::try_from_parts(MacOSWindows::new, |_| MacOSLoop::try_new::<Apple>())
    }
}

#[cfg(target_os = "ios")]
impl HostPlatform<Apple> {
    /// Create a new iOS platform.
    ///
    /// # Errors
    ///
    /// Returns [`PlatformError::UnsupportedOs`] on a release below FLUI's
    /// floor, as a second line behind `MinimumOSVersion` (ADR-0244 §3), and
    /// [`PlatformError::Init`] if called off the main thread, which is where
    /// UIKit requires every window and view operation to run.
    pub fn try_new() -> Result<Self, PlatformError> {
        crate::version::gate::refuse_below_floor(crate::version::gate::apple::AppleVersion::read())?;
        Self::try_from_parts(IOSWindows::new, |windows| {
            IOSLoop::try_new::<Apple>(Rc::clone(windows) as _)
        })
    }
}
