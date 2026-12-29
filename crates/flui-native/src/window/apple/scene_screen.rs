//! What a scene's window asks of the screen (ADR-0567): to have it without the
//! status bar and the home indicator, and to hold its orientation. The record
//! the scene's root controller answers UIKit from, apart from UIKit, so every
//! host's tests run it.

#![forbid(unsafe_code)]

use std::cell::Cell;

use flui_platform::{CapabilityAbsence, ScreenOrientation};

use crate::version::gate::Gate;
use crate::version::gate::apple::AppleVersion;

/// `UIInterfaceOrientationMask`.
pub(crate) type Orientations = usize;

const PORTRAIT: Orientations = 1 << 1;
const UPSIDE_DOWN: Orientations = 1 << 2;
const LANDSCAPE: Orientations = (1 << 3) | (1 << 4);
/// `UIInterfaceOrientationMaskAll`.
const EVERY_ORIENTATION: Orientations = PORTRAIT | UPSIDE_DOWN | LANDSCAPE;

/// `UIWindowScene.requestGeometryUpdate` and
/// `UIViewController.setNeedsUpdateOfSupportedInterfaceOrientations` (iOS 16).
/// Without them a scene turns only as the user turns the device.
#[cfg(target_os = "ios")]
#[derive(Debug, Clone, Copy)]
pub(crate) struct GeometryRequests;

#[cfg(target_os = "ios")]
impl Gate for GeometryRequests {
    type Version = AppleVersion;
    const SINCE: u64 = AppleVersion::new(16, 0, 0).rank();
}

/// `UIViewController.prefersInterfaceOrientationLocked` (iOS 26), the one hold
/// an iPad honours.
#[derive(Debug, Clone, Copy)]
pub(crate) struct OrientationLock;

impl Gate for OrientationLock {
    type Version = AppleVersion;
    const SINCE: u64 = AppleVersion::new(26, 0, 0).rank();
}

/// The orientations the package lists (`UISupportedInterfaceOrientations`), of
/// the `names` in it. With none listed, what a plain `UIViewController` answers.
pub(crate) fn package_orientations<'n>(
    names: impl IntoIterator<Item = &'n str>,
    is_ipad: bool,
) -> Orientations {
    let listed = names.into_iter().fold(0, |listed, name| match name {
        "UIInterfaceOrientationPortrait" => listed | PORTRAIT,
        "UIInterfaceOrientationPortraitUpsideDown" => listed | UPSIDE_DOWN,
        "UIInterfaceOrientationLandscapeLeft" => listed | (1 << 4),
        "UIInterfaceOrientationLandscapeRight" => listed | (1 << 3),
        _ => listed,
    });
    match listed {
        0 if is_ipad => EVERY_ORIENTATION,
        0 => EVERY_ORIENTATION & !UPSIDE_DOWN,
        listed => listed,
    }
}

/// Why a scene does not turn at the application's word, and why it does not lock
/// as it stands; `None` where it does. An iPad's windows share the screen, so it
/// turns with the user alone, and honours the lock from iPadOS 26.
pub(crate) fn orientation_absences(
    is_ipad: bool,
    version: AppleVersion,
) -> (Option<CapabilityAbsence>, Option<CapabilityAbsence>) {
    const DEVICE: CapabilityAbsence = CapabilityAbsence::NOT_ON_THIS_DEVICE;
    if is_ipad {
        let locks = version.since::<OrientationLock>().is_some();
        (Some(DEVICE), (!locks).then_some(DEVICE))
    } else {
        (None, None)
    }
}

/// What the window asks, read by the root controller of each attachment.
#[derive(Debug)]
pub(crate) struct SceneScreen {
    package: Orientations,
    /// Whether the system has the lock of [`OrientationLock`].
    has_lock: bool,
    fullscreen: Cell<bool>,
    held: Cell<Option<ScreenOrientation>>,
    /// The scene's `UIInterfaceOrientation` as [`ScreenOrientation::Current`]
    /// was asked for; 0 while UIKit knows none.
    stood: Cell<u32>,
}

impl SceneScreen {
    pub(crate) fn new(package: Orientations, version: AppleVersion) -> Self {
        Self {
            package,
            has_lock: version.since::<OrientationLock>().is_some(),
            fullscreen: Cell::new(false),
            held: Cell::new(None),
            stood: Cell::new(0),
        }
    }

    /// Whether that asks for something new.
    pub(crate) fn ask_fullscreen(&self, fullscreen: bool) -> bool {
        self.fullscreen.replace(fullscreen) != fullscreen
    }

    pub(crate) fn wants_fullscreen(&self) -> bool {
        self.fullscreen.get()
    }

    /// Hold `orientation`, of a scene that `stands` in a
    /// `UIInterfaceOrientation` now. Whether that asks for something new: a
    /// screen locked as it was stays so.
    pub(crate) fn hold(&self, orientation: Option<ScreenOrientation>, stands: u32) -> bool {
        if self.held.replace(orientation) == orientation {
            return false;
        }
        self.stood.set(stands);
        true
    }

    /// Whether the controller prefers its orientation locked.
    pub(crate) fn prefers_lock(&self) -> bool {
        self.held.get() == Some(ScreenOrientation::Current)
    }

    /// The controller's `supportedInterfaceOrientations`.
    pub(crate) fn supported(&self) -> Orientations {
        match self.held.get() {
            Some(ScreenOrientation::Portrait) => PORTRAIT,
            Some(ScreenOrientation::Landscape) => LANDSCAPE,
            Some(ScreenOrientation::Current) if !self.has_lock => {
                match 1_usize.checked_shl(self.stood.get()).unwrap_or(0) & EVERY_ORIENTATION {
                    0 => self.package,
                    stands => stands,
                }
            }
            Some(ScreenOrientation::Current) | None => self.package,
        }
    }

    /// The orientations to ask the scene to turn to; empty for no preference.
    pub(crate) fn requested(&self) -> Orientations {
        match self.held.get() {
            Some(ScreenOrientation::Portrait | ScreenOrientation::Landscape) => self.supported(),
            Some(ScreenOrientation::Current) | None => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use flui_platform::ScreenOrientation::{Current, Landscape, Portrait};

    use super::*;

    const IOS_18: AppleVersion = AppleVersion::new(18, 0, 0);
    const IOS_26: AppleVersion = AppleVersion::new(26, 0, 0);

    /// The package's list, and UIKit's own answer where it lists nothing.
    #[test]
    fn the_package_names_the_orientations_without_a_hold() {
        let sideways = [
            "UIInterfaceOrientationLandscapeLeft",
            "UIInterfaceOrientationLandscapeRight",
        ];
        assert_eq!(package_orientations(sideways, false), 24);
        assert_eq!(
            package_orientations(["UIInterfaceOrientationPortrait"], true),
            2
        );
        assert_eq!(package_orientations([], false), 26, "but upside down");
        assert_eq!(package_orientations(["Sideways"], true), 30);
    }

    /// A hold is what the controller supports, past the package's list; given
    /// back, the list stands again.
    #[test]
    fn a_hold_stands_in_for_the_packages_list() {
        let screen = SceneScreen::new(PORTRAIT, IOS_26);
        assert_eq!((screen.supported(), screen.requested()), (2, 0));
        assert!(screen.hold(Some(Landscape), 1));
        assert!(!screen.hold(Some(Landscape), 3), "asked once");
        assert_eq!((screen.supported(), screen.requested()), (24, 24));
        assert!(screen.hold(Some(Portrait), 3));
        assert_eq!((screen.supported(), screen.requested()), (2, 2));
        assert!(screen.hold(None, 1));
        assert_eq!((screen.supported(), screen.requested()), (2, 0));
    }

    /// `Current` is UIKit's lock from iOS 26, and before it the one orientation
    /// the scene had as it was asked; where UIKit knows none, nothing is held.
    #[test]
    fn a_screen_is_locked_as_it_stands() {
        let screen = SceneScreen::new(26, IOS_26);
        assert!(screen.hold(Some(Current), 3));
        assert!(screen.prefers_lock());
        assert_eq!((screen.supported(), screen.requested()), (26, 0));

        let screen = SceneScreen::new(26, IOS_18);
        assert!(screen.hold(Some(Current), 3));
        assert_eq!((screen.supported(), screen.requested()), (8, 0));
        assert!(!screen.hold(Some(Current), 4));
        assert_eq!(screen.supported(), 8, "as it stood then");
        for not_known in [0, 5, 64, u32::MAX] {
            let unknown = SceneScreen::new(26, IOS_18);
            assert!(unknown.hold(Some(Current), not_known));
            assert_eq!(unknown.supported(), 26, "{not_known}");
        }
    }

    /// The bars are asked away once, whatever way up the screen is held.
    #[test]
    fn fullscreen_is_asked_once() {
        let screen = SceneScreen::new(26, IOS_26);
        assert!(!screen.wants_fullscreen());
        assert!(!screen.ask_fullscreen(false), "nothing to give back");
        assert!(screen.ask_fullscreen(true));
        assert!(!screen.ask_fullscreen(true), "asked once");
        assert!(screen.hold(Some(Landscape), 1));
        assert!(screen.wants_fullscreen());
        assert!(screen.ask_fullscreen(false));
        assert!(!screen.wants_fullscreen());
    }

    /// An iPhone turns and locks; an iPad only locks, from iPadOS 26.
    #[test]
    fn an_ipad_only_locks_its_orientation() {
        const NO: Option<CapabilityAbsence> = Some(CapabilityAbsence::NOT_ON_THIS_DEVICE);
        assert_eq!(orientation_absences(false, IOS_18), (None, None));
        assert_eq!(orientation_absences(true, IOS_18), (NO, NO));
        assert_eq!(orientation_absences(true, IOS_26), (NO, None));
    }
}
