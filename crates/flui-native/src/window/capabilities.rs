//! What the native windows honour, and why what they do not is missing: the
//! pure rules of the AppKit, UIKit and Activity windows, apart from the OS
//! reads their facts come from, so every host's tests run them.
//!
//! Each absence is the platform's, the device's or the host's
//! ([`CapabilityAbsence`]): a feature the OS gained in a version above the
//! floor is gated ([`Since`](crate::version::gate::Since)) and answers
//! `NotOnThisDevice` below it, and `NotYetOnThisHost` from it on while the
//! host does not drive it.
//!
//! The AppKit window reports when its frames reached the screen: its view is
//! backed by a `CAMetalLayer` whose drawables tell
//! (`owner::apple::metal_layer`), from macOS 10.15.4, below the floor, except
//! on a hypervisor's guest, whose virtual display tells nothing
//! ([`appkit_presentation`]). The UIKit and Activity windows do not yet
//! ([`PRESENTATION`]).

/// Why a UIKit or Activity window reports no presentation, though its
/// platform tells when a frame reached the screen. On iOS that is the
/// drawable's `addPresentedHandler`, which the view's own `CAMetalLayer`
/// would hand out as the AppKit view's does; with such a layer as the view's
/// layer the iOS Simulator showed nothing at all. On Android the presenting
/// swap chain's `VK_GOOGLE_display_timing` is wgpu's to read and it reads
/// none; the choreographer's frame timelines name when a frame is due on
/// screen, which is not that it was.
#[cfg(any(target_os = "ios", target_os = "android", test))]
pub(crate) const PRESENTATION: CapabilityAbsence = CapabilityAbsence::NOT_YET_ON_THIS_HOST;

#[cfg(any(target_os = "ios", target_os = "android", test))]
use flui_platform::Availability;
use flui_platform::{CapabilityAbsence, WindowCapabilities, WindowCapability};

#[cfg(any(target_os = "android", test))]
use crate::version::gate::android::{
    AndroidApi, BackgroundBlur, PointerCapture, PointerIcons, SystemGestureInsets,
};
#[cfg(any(target_os = "ios", test))]
use crate::version::gate::apple::AppleVersion;
#[cfg(any(target_os = "macos", test))]
use crate::version::gate::apple::MacOSVersion;
#[cfg(any(target_os = "macos", test))]
use crate::version::gate::{Gate, OsVersion};

// ---- UIKit -------------------------------------------------------------------

/// What the device leaves a scene's window without; `None` where it has it.
#[cfg(any(target_os = "ios", test))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct SceneFacts {
    /// Why the pointer is not locked ([`pointer_lock_absence`]).
    pub(crate) pointer_lock: Option<CapabilityAbsence>,
    /// Why the screen does not turn at the application's word
    /// ([`orientation_absences`](crate::window::apple::scene_screen::orientation_absences)).
    pub(crate) turning: Option<CapabilityAbsence>,
    /// Why the screen is not locked as it stands.
    pub(crate) orientation_lock: Option<CapabilityAbsence>,
}

#[cfg(any(target_os = "ios", test))]
impl SceneFacts {
    /// The facts of a device whose UIKit is `version`'s: an iPad shows a
    /// pointer.
    pub(crate) fn of(is_ipad: bool, tells_locks: bool, version: AppleVersion) -> Self {
        let (turning, orientation_lock) =
            crate::window::apple::scene_screen::orientation_absences(is_ipad, version);
        Self {
            pointer_lock: pointer_lock_absence(is_ipad, tells_locks),
            turning,
            orientation_lock,
        }
    }
}

/// What a scene's window honours: `UIWindow` has no title, frame, position or
/// commands, and observes nothing; the app may only ask the system to destroy
/// its scene session, and the display link takes a refresh-rate request.
/// UIKit draws a material behind a view (`UIVisualEffectView`), which this
/// host does not place yet. The window reports the keyboard's occlusion from
/// `UIKeyboardWillChangeFrameNotification`; UIKit names no system gesture
/// insets, only edges an app may defer. The status bar and the home indicator
/// go while the window is fullscreen. The pointer is locked, and the screen
/// turned and held, where `facts` name no absence.
#[cfg(any(target_os = "ios", test))]
pub(crate) const fn scene_capabilities(facts: SceneFacts) -> WindowCapabilities {
    const fn unless(absence: Option<CapabilityAbsence>) -> WindowCapability {
        match absence {
            Some(absence) => WindowCapability::Absent(absence),
            None => WindowCapability::Native,
        }
    }
    let mut capabilities = WindowCapabilities::NONE.into_parts();
    capabilities.enters_fullscreen = WindowCapability::Native;
    capabilities.turns_screen = unless(facts.turning);
    capabilities.locks_orientation = unless(facts.orientation_lock);
    capabilities.material = WindowCapability::Absent(CapabilityAbsence::NOT_YET_ON_THIS_HOST);
    capabilities.native_views = WindowCapability::Native;
    capabilities.reports_presentation = WindowCapability::Absent(PRESENTATION);
    capabilities.reports_keyboard_inset = WindowCapability::Native;
    capabilities.closes = WindowCapability::Native;
    // The application's idle timer, which its windows share.
    capabilities.keeps_screen_on = WindowCapability::Native;
    capabilities.frame_rate_hint = Availability::Native;
    // The root view controller prefers the pointer locked
    // (`prefersPointerLocked`); UIKit keeps no pointer inside a window short
    // of that.
    capabilities.locks_cursor = unless(facts.pointer_lock);
    capabilities.confines_cursor =
        WindowCapability::Absent(CapabilityAbsence::NOT_ON_THIS_PLATFORM);
    // A scene's window is not stacked among others, and the system sizes it.
    capabilities.keeps_on_top = WindowCapability::Absent(CapabilityAbsence::NOT_ON_THIS_PLATFORM);
    capabilities.keeps_on_bottom =
        WindowCapability::Absent(CapabilityAbsence::NOT_ON_THIS_PLATFORM);
    capabilities.sets_resize_increments =
        WindowCapability::Absent(CapabilityAbsence::NOT_ON_THIS_PLATFORM);
    capabilities.sets_aspect_ratio =
        WindowCapability::Absent(CapabilityAbsence::NOT_ON_THIS_PLATFORM);
    // The window sets no pointer shape at all (`pointer_absence`).
    capabilities.cursor_image = Availability::Unavailable;
    capabilities.into_capabilities()
}

/// Why a UIKit window does not set the pointer's shape; `None` when it does.
/// An iPad shows the pointer of a trackpad or mouse, whose style a view
/// chooses (`UIPointerInteraction` / `UIPointerStyle`, iOS 13.4, below the
/// floor); an iPhone shows none.
#[cfg(any(target_os = "ios", test))]
pub(crate) fn pointer_absence(shows_a_pointer: bool) -> Option<CapabilityAbsence> {
    if shows_a_pointer {
        None
    } else {
        Some(CapabilityAbsence::NOT_ON_THIS_DEVICE)
    }
}

/// Why a UIKit window does not lock the pointer, `None` where it does: an iPad
/// whose UIKit tells when it locks (`tells_locks`, its lock notification read
/// at run time). A full-screen scene's controller holds the pointer of a
/// trackpad or mouse in place and `GCMouse` reports its motion
/// (`UIViewController.prefersPointerLocked`,
/// `setNeedsUpdateOfPrefersPointerLocked` and
/// `UIWindowScene.pointerLockState`, iPadOS 14, below the floor). An iPhone
/// shows no pointer to lock, and a UIKit that tells nothing would leave the
/// snapshot guessing. A scene that does not fill its screen is refused at the
/// command (UIKit locks only a full-screen scene's pointer), as that changes
/// while the window lives.
#[cfg(any(target_os = "ios", test))]
pub(crate) fn pointer_lock_absence(
    shows_a_pointer: bool,
    tells_locks: bool,
) -> Option<CapabilityAbsence> {
    if shows_a_pointer && tells_locks {
        None
    } else {
        Some(CapabilityAbsence::NOT_ON_THIS_DEVICE)
    }
}

// ---- AppKit ------------------------------------------------------------------

/// What the system said that an AppKit window's capabilities rest on, read
/// once with the platform.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct AppKitFacts {
    /// Why the machine's display tells no window when its frames reached the
    /// screen; `None` where it tells.
    pub(crate) presentation: Option<CapabilityAbsence>,
    /// Why captures see a window that asks to be kept out of them; `None`
    /// where they do not.
    pub(crate) capture: Option<CapabilityAbsence>,
}

/// What every AppKit window honours and observes, known before one exists
/// (`Platform::window_capabilities`). Each field is named, so a command added
/// to the contract is unavailable here until `apply` carries it out. The
/// material is an `NSVisualEffectView` behind FLUI's view, on the main thread
/// every AppKit window is made on (`MacOSWindow::new_inner` takes its
/// `MainThreadMarker`). The
/// window reports when its frames reached the screen unless `presentation`
/// names why the machine's display cannot tell ([`appkit_presentation`]), and
/// is kept out of captures unless `capture` names why they see it all the same
/// ([`capture_absence`]).
#[cfg(any(target_os = "macos", test))]
pub(crate) const fn appkit_window_capabilities(
    AppKitFacts {
        presentation,
        capture,
    }: AppKitFacts,
) -> WindowCapabilities {
    use WindowCapability::{Absent, Native};
    use flui_platform::Availability;
    let mut capabilities = WindowCapabilities::NONE.into_parts();
    capabilities.reports_presentation = match presentation {
        Some(absence) => Absent(absence),
        None => Native,
    };
    capabilities.sets_title = Native;
    capabilities.sets_position = Native;
    capabilities.sets_size = Native;
    capabilities.sets_constraints = Native;
    capabilities.sets_resizable = Native;
    capabilities.sets_frame = Native;
    capabilities.minimizes = Native;
    capabilities.maximizes = Native;
    capabilities.enters_fullscreen = Native;
    capabilities.hides = Native;
    capabilities.shows = Native;
    capabilities.activates = Native;
    capabilities.closes = Native;
    capabilities.keeps_screen_on = Native;
    capabilities.menu_bar = Native;
    capabilities.native_views = Native;
    capabilities.popups = Native;
    capabilities.observes_position = Availability::Native;
    capabilities.observes_minimized = Availability::Native;
    capabilities.places_at_open = Availability::Native;
    // `occlusionState` loses `Visible` once other windows cover the window.
    capabilities.reports_occlusion = Native;
    // A title bar of the application's is drawn under the system's, made
    // transparent (`fullSizeContentView`), with the traffic lights over it.
    capabilities.app_title_bar = Native;
    capabilities.material = Native;
    // `NSCursor` takes an image of the application's (`macos::cursor`).
    capabilities.cursor_image = Availability::Native;
    // The pointer is held in place by detaching it from the mouse
    // (`CGAssociateMouseAndMouseCursorPosition`), its motion read from the
    // mouse events' deltas; AppKit and Quartz keep no pointer inside a
    // window's area.
    capabilities.locks_cursor = Native;
    capabilities.confines_cursor = Absent(CapabilityAbsence::NOT_ON_THIS_PLATFORM);
    // `NSWindow.level`: the floating level above, one under the normal
    // level below.
    capabilities.keeps_on_top = Native;
    capabilities.keeps_on_bottom = Native;
    // `contentResizeIncrements` and `contentAspectRatio`, which AppKit holds
    // the user's resize to.
    capabilities.sets_resize_increments = Native;
    capabilities.sets_aspect_ratio = Native;
    // The application's icon bounces in the Dock.
    capabilities.requests_attention = Native;
    capabilities.excludes_from_capture = match capture {
        Some(absence) => Absent(absence),
        None => Native,
    };
    capabilities.into_capabilities()
}

/// `ScreenCaptureKit` streams that read a window of `NSWindowSharingNone` all
/// the same, as developers report from macOS 15 on
/// (<https://developer.apple.com/forums/thread/859592>; one report names 15.4,
/// <https://developer.apple.com/forums/thread/792152>, where Apple answers that
/// no public call prevents a capture). The gate is the earlier version, since a
/// window that says it is kept out has to be. The captures of `CGWindowList`
/// leave such a window out on every version.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy)]
pub(crate) struct StreamsReadEveryWindow;

#[cfg(any(target_os = "macos", test))]
impl Gate for StreamsReadEveryWindow {
    type Version = MacOSVersion;
    const SINCE: u64 = MacOSVersion::new(15, 0, 0).rank();
}

/// Why captures see an AppKit window that asks to be kept out of them
/// ([`StreamsReadEveryWindow`]); `None` where they do not. A version that
/// could not be read promises nothing.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn capture_absence(version: MacOSVersion) -> Option<CapabilityAbsence> {
    let kept_out =
        version.ordinal().is_some() && version.since::<StreamsReadEveryWindow>().is_none();
    (!kept_out).then_some(CapabilityAbsence::NOT_ON_THIS_DEVICE)
}

/// Why an AppKit window reports no presentation on this machine; `None` where
/// its display tells when a drawable reached the screen.
///
/// A Mac that is a hypervisor's guest (`kern.hv_vmm_present`) shows its
/// windows on a virtual display: on a `macos-latest` runner (Apple Virtual
/// display at 60 Hz, Metal's Apple Paravirtual device) every drawable a
/// visible, unoccluded window presented was handed to its presented handler
/// with a `presentedTime` of 0, Metal's "never shown", so no frame is ever
/// reported.
///
/// The guest flag is a proxy: the cause is the virtual display, and a guest
/// whose display does stamp its drawables is told it reports nothing. It is
/// used because the answer is owed before any frame
/// (`Platform::window_capabilities` before a window exists, the snapshot at
/// open), and nothing readable then names the cause: Metal says whether a
/// drawable was shown only after it was presented, and the virtual display is
/// told apart from a real one only by a localized screen name or an EDID
/// vendor of 0, which a real display without EDID shares. Downgrading after
/// the first unstamped drawables would leave the claim untrue for those
/// frames and change a capability under a running window.
#[cfg(any(target_os = "macos", test))]
pub(crate) const fn appkit_presentation(hypervisor_guest: bool) -> Option<CapabilityAbsence> {
    if hypervisor_guest {
        Some(CapabilityAbsence::NOT_ON_THIS_DEVICE)
    } else {
        None
    }
}

/// `NSView.displayLink` (macOS 14), whose `preferredFrameRateRange` a
/// refresh-rate request rides on. Without it a window has no per-view display
/// link to ask.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy)]
pub(crate) struct ViewDisplayLink;

#[cfg(any(target_os = "macos", test))]
impl Gate for ViewDisplayLink {
    type Version = MacOSVersion;
    const SINCE: u64 = MacOSVersion::new(14, 0, 0).rank();
}

/// Why an AppKit window takes no refresh-rate request: below macOS 14 there
/// is no per-view display link to carry one; from 14 on there is, and this
/// host paces its frames without it. winit's macOS backend carries none either, and
/// answers the same.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn frame_rate_absence(version: MacOSVersion) -> CapabilityAbsence {
    match version.since::<ViewDisplayLink>() {
        Some(_) => CapabilityAbsence::NOT_YET_ON_THIS_HOST,
        None => CapabilityAbsence::NOT_ON_THIS_DEVICE,
    }
}

// ---- Activity ----------------------------------------------------------------

/// What the system said that an Activity's window capabilities rest on.
#[cfg(any(target_os = "android", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ActivityFacts {
    /// The running API level.
    pub(crate) api: AndroidApi,
    /// Whether the system takes a refresh-rate request
    /// (`ANativeWindow_setFrameRate`, API 30).
    pub(crate) frame_rate_hint: Availability,
    /// `WindowManager.isCrossWindowBlurEnabled`: the device blurs behind
    /// windows now (off on hardware without it, in battery saver, with the
    /// developer setting off). Read only from API 31.
    pub(crate) cross_window_blur: bool,
    /// Why captures see a window that asks to be kept out of them; `None`
    /// where the system took every request so far.
    pub(crate) captures: Option<CapabilityAbsence>,
}

/// What an Activity's window honours: to keep its content out of captures
/// (`FLAG_SECURE`), to have the screen without the system bars and to hold its
/// orientation, and a refresh-rate request where the system takes one. No other
/// command, as the system owns the surface and the Activity's lifetime.
/// The material is missing for the reason
/// [`material_absence`] gives. The window reports the keyboard's occlusion,
/// and the system gesture regions from API 29.
#[cfg(any(target_os = "android", test))]
pub(crate) fn activity_capabilities(facts: ActivityFacts) -> WindowCapabilities {
    let mut capabilities = WindowCapabilities::NONE.into_parts();
    capabilities.material =
        WindowCapability::Absent(material_absence(facts.api, facts.cross_window_blur));
    capabilities.native_views = WindowCapability::Absent(CapabilityAbsence::NOT_YET_ON_THIS_HOST);
    capabilities.reports_presentation = WindowCapability::Absent(PRESENTATION);
    capabilities.reports_keyboard_inset = WindowCapability::Native;
    capabilities.reports_system_gestures = match facts.api.since::<SystemGestureInsets>() {
        Some(_) => WindowCapability::Native,
        None => WindowCapability::Absent(CapabilityAbsence::NOT_ON_THIS_DEVICE),
    };
    capabilities.frame_rate_hint = facts.frame_rate_hint;
    // `FluiView` takes the mouse through pointer capture
    // (`View.requestPointerCapture`, API 26), whose relative motion reaches
    // the native input queue; nothing keeps the pointer inside a window
    // short of that.
    capabilities.locks_cursor = match facts.api.since::<PointerCapture>() {
        Some(_) => WindowCapability::Native,
        None => WindowCapability::Absent(CapabilityAbsence::NOT_ON_THIS_DEVICE),
    };
    capabilities.confines_cursor =
        WindowCapability::Absent(CapabilityAbsence::NOT_ON_THIS_PLATFORM);
    // The system stacks and sizes an Activity's window.
    capabilities.keeps_on_top = WindowCapability::Absent(CapabilityAbsence::NOT_ON_THIS_PLATFORM);
    capabilities.keeps_on_bottom =
        WindowCapability::Absent(CapabilityAbsence::NOT_ON_THIS_PLATFORM);
    capabilities.sets_resize_increments =
        WindowCapability::Absent(CapabilityAbsence::NOT_ON_THIS_PLATFORM);
    capabilities.sets_aspect_ratio =
        WindowCapability::Absent(CapabilityAbsence::NOT_ON_THIS_PLATFORM);
    capabilities.excludes_from_capture = match facts.captures {
        Some(absence) => WindowCapability::Absent(absence),
        None => WindowCapability::Native,
    };
    capabilities.keeps_screen_on = WindowCapability::Native;
    // Asked of the Activity, which a large display may leave as it is
    // (ADR-0567 §2): the content's size is the answer.
    capabilities.enters_fullscreen = WindowCapability::Native;
    capabilities.turns_screen = WindowCapability::Native;
    capabilities.locks_orientation = WindowCapability::Native;
    // The window sets no pointer icon at all (`pointer_icon_absence`).
    capabilities.cursor_image = Availability::Unavailable;
    capabilities.into_capabilities()
}

/// Why an Activity's window draws no material. From Android 12 (API 31) the
/// system blurs behind a window (`Window.setBackgroundBlurRadius`) where the
/// device blurs across windows, which this host does not ask for yet; below
/// API 31, or where cross-window blur is off, this device has none.
#[cfg(any(target_os = "android", test))]
pub(crate) fn material_absence(api: AndroidApi, cross_window_blur: bool) -> CapabilityAbsence {
    if api.since::<BackgroundBlur>().is_some() && cross_window_blur {
        CapabilityAbsence::NOT_YET_ON_THIS_HOST
    } else {
        CapabilityAbsence::NOT_ON_THIS_DEVICE
    }
}

/// Why an Activity's window does not set the pointer's icon; `None` when it
/// does. From API 24 a view shows a `PointerIcon` for a mouse or stylus; below
/// it the system draws its own pointer.
#[cfg(any(target_os = "android", test))]
pub(crate) fn pointer_icon_absence(api: AndroidApi) -> Option<CapabilityAbsence> {
    match api.since::<PointerIcons>() {
        Some(_) => None,
        None => Some(CapabilityAbsence::NOT_ON_THIS_DEVICE),
    }
}

/// A capability read the two ways a test compares it: how it is delivered,
/// and why it is missing.
#[cfg(test)]
pub(crate) trait CapabilityReading {
    /// How the capability is delivered, without the reason it is not.
    fn availability(self) -> flui_platform::Availability;
    /// Why the window lacks the capability; `None` while it has it.
    fn absence(self) -> Option<CapabilityAbsence>;
}

#[cfg(test)]
impl CapabilityReading for WindowCapability {
    fn availability(self) -> flui_platform::Availability {
        match self {
            Self::Native => flui_platform::Availability::Native,
            Self::Emulated => flui_platform::Availability::Emulated,
            Self::Absent(_) => flui_platform::Availability::Unavailable,
        }
    }

    fn absence(self) -> Option<CapabilityAbsence> {
        match self {
            Self::Absent(absence) => Some(absence),
            Self::Native | Self::Emulated => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use flui_platform::{Availability, CapabilityAbsence};

    use super::CapabilityReading as _;

    use super::{
        ActivityFacts, AppKitFacts, MacOSVersion, SceneFacts, ViewDisplayLink,
        activity_capabilities, appkit_presentation, appkit_window_capabilities, capture_absence,
        frame_rate_absence, pointer_absence, pointer_icon_absence, scene_capabilities,
    };
    use crate::version::gate::android::AndroidApi;
    use crate::version::gate::apple::AppleVersion;
    use crate::version::gate::testing::row;

    fn on_display(hypervisor_guest: bool) -> AppKitFacts {
        AppKitFacts {
            presentation: appkit_presentation(hypervisor_guest),
            ..AppKitFacts::default()
        }
    }

    /// A window is kept out of captures up to the macOS whose captures read
    /// every one, and nothing is promised for a version nobody could read.
    ///
    /// Red-check: move the gate, or take an unread version for an old one.
    /// ```diff
    /// src/window/capabilities.rs
    ///  impl Gate for StreamsReadEveryWindow {
    ///      type Version = MacOSVersion;
    /// -    const SINCE: u64 = MacOSVersion::new(15, 0, 0).rank();
    /// +    const SINCE: u64 = MacOSVersion::new(16, 0, 0).rank();
    /// ```
    /// ```diff
    /// src/window/capabilities.rs
    /// -        version.ordinal().is_some() && version.since::<StreamsReadEveryWindow>().is_none();
    /// +        version.since::<StreamsReadEveryWindow>().is_none();
    /// ```
    #[test]
    fn captures_leave_a_window_out_until_macos_15() {
        let cases = [
            (MacOSVersion::new(13, 6, 0), None),
            (MacOSVersion::new(14, 99, 99), None),
            (
                MacOSVersion::new(15, 0, 0),
                Some(CapabilityAbsence::NOT_ON_THIS_DEVICE),
            ),
            (
                MacOSVersion::new(27, 3, 1),
                Some(CapabilityAbsence::NOT_ON_THIS_DEVICE),
            ),
            (
                MacOSVersion::from_reported(AppleVersion::UNKNOWN),
                Some(CapabilityAbsence::NOT_ON_THIS_DEVICE),
            ),
        ];
        for (version, absence) in cases {
            assert_eq!(capture_absence(version), absence, "{version:?}");
            let facts = AppKitFacts {
                capture: capture_absence(version),
                ..AppKitFacts::default()
            };
            assert_eq!(
                appkit_window_capabilities(facts)
                    .excludes_from_capture()
                    .absence(),
                absence
            );
        }
    }

    fn activity(level: u32, cross_window_blur: bool) -> ActivityFacts {
        ActivityFacts {
            api: AndroidApi::from_level(level),
            frame_rate_hint: Availability::Unavailable,
            cross_window_blur,
            captures: None,
        }
    }

    /// Each site, at a version where it matters, and the absence it answers;
    /// `None` where the capability is there.
    #[test]
    fn native_capability_absences() {
        const DEVICE: CapabilityAbsence = CapabilityAbsence::NOT_ON_THIS_DEVICE;
        const HOST: CapabilityAbsence = CapabilityAbsence::NOT_YET_ON_THIS_HOST;
        let macos = MacOSVersion::new;
        let api = AndroidApi::from_level;
        const PLATFORM: CapabilityAbsence = CapabilityAbsence::NOT_ON_THIS_PLATFORM;
        let scene = |is_ipad, tells_locks| {
            SceneFacts::of(is_ipad, tells_locks, AppleVersion::new(18, 0, 0))
        };
        let rows: [(&str, Option<CapabilityAbsence>, Option<CapabilityAbsence>); 35] = [
            (
                "an iPad turns with the user alone",
                scene_capabilities(scene(true, true))
                    .turns_screen()
                    .absence(),
                Some(DEVICE),
            ),
            (
                "an iPad locks no orientation before iPadOS 26",
                scene_capabilities(scene(true, true))
                    .locks_orientation()
                    .absence(),
                Some(DEVICE),
            ),
            (
                "an iPhone turns",
                scene_capabilities(scene(false, true))
                    .turns_screen()
                    .absence(),
                None,
            ),
            (
                "an iPhone locks its orientation",
                scene_capabilities(scene(false, true))
                    .locks_orientation()
                    .absence(),
                None,
            ),
            (
                "UIKit pointer lock on an iPad",
                scene_capabilities(scene(true, true))
                    .locks_cursor()
                    .absence(),
                None,
            ),
            (
                "UIKit pointer lock on an iPhone",
                scene_capabilities(scene(false, true))
                    .locks_cursor()
                    .absence(),
                Some(DEVICE),
            ),
            (
                "UIKit pointer lock where UIKit tells no lock",
                scene_capabilities(scene(true, false))
                    .locks_cursor()
                    .absence(),
                Some(DEVICE),
            ),
            (
                "UIKit pointer confinement",
                scene_capabilities(SceneFacts::default())
                    .confines_cursor()
                    .absence(),
                Some(PLATFORM),
            ),
            (
                "AppKit pointer lock",
                appkit_window_capabilities(AppKitFacts::default())
                    .locks_cursor()
                    .absence(),
                None,
            ),
            (
                "AppKit pointer confinement",
                appkit_window_capabilities(AppKitFacts::default())
                    .confines_cursor()
                    .absence(),
                Some(PLATFORM),
            ),
            (
                "Activity pointer lock, API 26",
                activity_capabilities(activity(26, false))
                    .locks_cursor()
                    .absence(),
                None,
            ),
            (
                "Activity pointer lock, API 25",
                activity_capabilities(activity(25, false))
                    .locks_cursor()
                    .absence(),
                Some(DEVICE),
            ),
            (
                "UIKit material",
                scene_capabilities(SceneFacts::default())
                    .material()
                    .absence(),
                Some(HOST),
            ),
            ("UIKit pointer on an iPad", pointer_absence(true), None),
            (
                "UIKit pointer on an iPhone",
                pointer_absence(false),
                Some(DEVICE),
            ),
            (
                "AppKit material",
                appkit_window_capabilities(AppKitFacts::default())
                    .material()
                    .absence(),
                None,
            ),
            (
                "AppKit title bar of the application's",
                appkit_window_capabilities(AppKitFacts::default())
                    .app_title_bar()
                    .absence(),
                None,
            ),
            (
                "AppKit frame rate on macOS 13",
                Some(frame_rate_absence(macos(13, 6, 0))),
                Some(DEVICE),
            ),
            (
                "AppKit frame rate on macOS 14",
                Some(frame_rate_absence(macos(14, 0, 0))),
                Some(HOST),
            ),
            (
                "AppKit frame rate on an unread macOS",
                Some(frame_rate_absence(MacOSVersion::UNKNOWN)),
                Some(DEVICE),
            ),
            (
                "Activity material, API 30",
                activity_capabilities(activity(30, true))
                    .material()
                    .absence(),
                Some(DEVICE),
            ),
            (
                "Activity material, API 31 with cross-window blur",
                activity_capabilities(activity(31, true))
                    .material()
                    .absence(),
                Some(HOST),
            ),
            (
                "UIKit keyboard inset",
                scene_capabilities(SceneFacts::default())
                    .reports_keyboard_inset()
                    .absence(),
                None,
            ),
            (
                "UIKit presentation report",
                scene_capabilities(SceneFacts::default())
                    .reports_presentation()
                    .absence(),
                Some(HOST),
            ),
            (
                "AppKit presentation report on a Mac",
                appkit_window_capabilities(on_display(false))
                    .reports_presentation()
                    .absence(),
                None,
            ),
            (
                "AppKit presentation report on a hypervisor's guest",
                appkit_window_capabilities(on_display(true))
                    .reports_presentation()
                    .absence(),
                Some(DEVICE),
            ),
            (
                "Activity keyboard inset, API 23",
                activity_capabilities(activity(23, false))
                    .reports_keyboard_inset()
                    .absence(),
                None,
            ),
            (
                "Activity system gestures, API 28",
                activity_capabilities(activity(28, false))
                    .reports_system_gestures()
                    .absence(),
                Some(DEVICE),
            ),
            (
                "Activity system gestures, API 29",
                activity_capabilities(activity(29, false))
                    .reports_system_gestures()
                    .absence(),
                None,
            ),
            (
                "Activity presentation report",
                activity_capabilities(activity(33, true))
                    .reports_presentation()
                    .absence(),
                Some(HOST),
            ),
            (
                "Activity material, API 31 with cross-window blur off",
                activity_capabilities(activity(31, false))
                    .material()
                    .absence(),
                Some(DEVICE),
            ),
            (
                "Activity material, unknown API",
                activity_capabilities(ActivityFacts {
                    api: AndroidApi::UNKNOWN,
                    ..activity(31, true)
                })
                .material()
                .absence(),
                Some(DEVICE),
            ),
            (
                "Activity pointer icon, API 23",
                pointer_icon_absence(api(23)),
                Some(DEVICE),
            ),
            (
                "Activity pointer icon, API 24",
                pointer_icon_absence(api(24)),
                None,
            ),
            (
                "Activity pointer icon, unknown API",
                pointer_icon_absence(AndroidApi::UNKNOWN),
                Some(DEVICE),
            ),
        ];
        let failures: Vec<String> = rows
            .iter()
            .filter(|(_, got, want)| got != want)
            .map(|(site, got, want)| format!("{site}: {got:?}, expected {want:?}"))
            .collect();
        assert!(failures.is_empty(), "{failures:#?}");
    }

    /// An Activity's window is kept out of captures until the system refuses it.
    #[test]
    fn a_refused_activity_is_in_captures() {
        for captures in [None, Some(CapabilityAbsence::NOT_ON_THIS_DEVICE)] {
            let capabilities = activity_capabilities(ActivityFacts {
                captures,
                ..activity(31, true)
            });
            assert_eq!(capabilities.excludes_from_capture().absence(), captures);
        }
    }

    /// The Activity's refresh-rate capability is the system's, as read.
    #[test]
    fn the_activity_frame_rate_capability_is_the_systems() {
        for availability in [Availability::Native, Availability::Unavailable] {
            let capabilities = activity_capabilities(ActivityFacts {
                frame_rate_hint: availability,
                ..activity(31, true)
            });
            assert_eq!(capabilities.frame_rate_hint(), availability);
        }
    }

    /// The gate declared here, beside the table of the other markers
    /// (`version::gate`).
    #[test]
    fn native_window_gate_table() {
        let failures = row::<ViewDisplayLink>(
            "ViewDisplayLink",
            MacOSVersion::new(13, 99, 99),
            MacOSVersion::new(14, 0, 0),
            MacOSVersion::UNKNOWN,
        );
        assert!(failures.is_empty(), "{failures:#?}");
    }
}
