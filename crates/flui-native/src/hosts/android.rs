//! The Android host: NativeActivity through `android-activity`, and the
//! `FluiView` it installs (ADR-0348).

use std::rc::Rc;
use std::sync::{Arc, Weak};

use android_activity::AndroidApp;

use crate::accessibility::android::AndroidAccessibility;
use crate::clipboard::android::AndroidClipboard;
use crate::display::android::AndroidDisplays;
use crate::drag::android::AndroidTransfer;
use crate::error::PlatformError;
use crate::haptics::android::AndroidHaptics;
use crate::host::Host;
use crate::host::SharedClipboard;
use crate::input::android::AndroidInput;
use crate::lifecycle::android::ActivityRule;
use crate::lifecycle::notice::SystemNotices;
use crate::owner::android::activity_callbacks::ActivityCallbacks;
use crate::owner::android::java_view::{InputMethod, JavaView, ViewTransfer};
use crate::owner::android::ndk::{LoadedLibraries, SymbolSource};
use crate::owner::android::{
    ActivityInput, ActivityPreferences, AndroidHost, AndroidLoop, HostDisplays,
};
use crate::owner::app_delivery::AppDelivery;
use crate::owner::notices::NoticeChannel;
use crate::owner::signal::OwnerSignal;
use crate::platform::HostPlatform;
use crate::preferences::android::activity_preferences;
use crate::text::android::ViewInputMethod;
use crate::version::gate::android::AndroidApi;
use crate::window::android::{AndroidWindow, system_chrome::AndroidSystemChrome};

/// The Android host's table.
#[derive(Debug)]
pub struct Android;

impl Host for Android {
    const NAME: &'static str = "Android";

    type Loop = AndroidLoop;
    type Window = AndroidWindow;
    type Displays = AndroidLoop;
    type Input = AndroidLoop;
    type Text = ViewInputMethod;
    type Accessibility = AndroidAccessibility;
    // The loop holds the clipboard and the transport `AndroidHost` makes.
    type Clipboard = AndroidLoop;
    type PrimarySelection = crate::host::Absent<crate::host::position::PrimarySelection>;
    type Drag = AndroidLoop;
    type Haptics = AndroidHaptics;
    type Preferences = AndroidLoop;
    type Lifecycle = AndroidLoop;
    type Chrome = AndroidSystemChrome;
    type Storage = AndroidLoop;
}

impl AndroidHost for Android {
    /// The text feature's answer to the input method's calls.
    fn input_method() -> Box<dyn InputMethod> {
        Box::new(ViewInputMethod::default())
    }

    /// The system `ClipboardManager`, through JNI.
    fn clipboard(app: &AndroidApp, api: AndroidApi) -> Arc<dyn SharedClipboard> {
        Arc::new(AndroidClipboard::new(app.clone(), api))
    }

    /// `FluiView`'s drag and drop.
    fn transfer(view: Weak<JavaView>) -> Arc<dyn ViewTransfer> {
        AndroidTransfer::for_view(view)
    }

    fn displays(
        api: AndroidApi,
        library: Arc<dyn SymbolSource>,
        owner: Weak<OwnerSignal>,
    ) -> Arc<dyn HostDisplays> {
        Arc::new(AndroidDisplays::new(api, library, owner))
    }

    fn preferences(
        app: &AndroidApp,
        api: AndroidApi,
        signal: &Arc<OwnerSignal>,
    ) -> Arc<dyn ActivityPreferences> {
        Arc::new(activity_preferences(app, api, signal))
    }

    fn notices(app: &Rc<AppDelivery>) -> Rc<dyn NoticeChannel> {
        Rc::new(SystemNotices::new(Rc::clone(app)))
    }

    /// The lifecycle feature's reading of the Activity's callbacks.
    fn activity() -> Box<dyn ActivityCallbacks> {
        Box::new(ActivityRule::default())
    }

    /// The input feature's translation of the Activity's queue.
    fn input() -> Box<dyn ActivityInput> {
        Box::new(AndroidInput::default())
    }
}

impl HostPlatform<Android> {
    /// The Android platform over the Activity `android_main` was handed; the
    /// crate root's `android_platform` is its one caller.
    ///
    /// # Errors
    ///
    /// [`PlatformError::UnsupportedOs`] on an API level below FLUI's floor,
    /// as a second line behind `minSdk` (ADR-0244 §3);
    /// [`PlatformError::HostProtocol`] and [`PlatformError::Init`] when the
    /// APK's Java classes are another FLUI version's, missing, or not under a
    /// `FluiActivity` (ADR-0255 decision 5); [`PlatformError::SecondActivity`]
    /// over an instance that does not run FLUI (ADR-0366).
    pub(crate) fn try_new(app: AndroidApp) -> Result<Self, PlatformError> {
        // Opened once and kept for the platform's life by the loop.
        let library: Arc<dyn SymbolSource> = Arc::new(LoadedLibraries::open());
        let api = AndroidApi::detect(library.as_ref()).unwrap_or_else(|| {
            tracing::warn!(
                "Android: the API level could not be read; nothing above the floor is attempted"
            );
            AndroidApi::UNKNOWN
        });
        tracing::info!(api = %api, "Android API level");
        crate::version::gate::refuse_below_floor(api)?;
        crate::owner::android::java_host::verify(&app)?;
        // The epoch of this platform's requests for results: a platform whose
        // `FluiHost` cannot give one does not start.
        let epoch = crate::owner::android::result_bridge::next_epoch(&app)?;
        Ok(Self::from_parts(
            |positions| positions,
            |_| AndroidLoop::new::<Android>(app, library, api, epoch),
        ))
    }
}
