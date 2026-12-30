//! What UIKit asks a window's root view controller: the status-bar style its
//! content wants, whether the bar and the home indicator are hidden, and which
//! way up the screen may be.
//!
//! UIKit asks for `preferredStatusBarStyle` and the others (view-controller-based
//! appearance, the Info.plist default). The root controller is a
//! [`FluiViewController`] that answers from shared atomics and from the window's
//! [`SceneScreen`]; [`IOSSystemChrome`] stores a new style on the owner thread and
//! asks UIKit to read it again.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

use dispatch2::DispatchQueue;
use flui_platform::WindowId;

use super::PointerLocks;
use objc2::rc::Retained;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_foundation::NSObjectProtocol;
use objc2_ui_kit::{
    UIInterfaceOrientationMask, UIRectEdge, UIStatusBarStyle, UIViewController,
    UIWindowSceneGeometryPreferencesIOS,
};

use flui_painting::styling::OpaqueColor;
use flui_platform::{PlatformSystemChrome, SystemBar, SystemUiOverlayStyle};

use crate::owner::apple::ios::NativeOwner;
use crate::owner::panic_boundary::{AfterPanic, ContainedIvars, os_entry};
use crate::version::gate::Since;
use crate::version::gate::apple::AppleVersion;
use crate::window::apple::scene_screen::{GeometryRequests, OrientationLock, SceneScreen};
use crate::window::bar_icons::icons_over;

/// No style delivered yet: UIKit's own default stands.
const UNSET: u8 = 0;
const LIGHT_ICONS: u8 = 1;
const DARK_ICONS: u8 = 2;

fn encode(style: SystemUiOverlayStyle) -> u8 {
    match style {
        SystemUiOverlayStyle::Dark => DARK_ICONS,
        _ => LIGHT_ICONS,
    }
}

fn status_bar_style(code: u8) -> UIStatusBarStyle {
    match code {
        LIGHT_ICONS => UIStatusBarStyle::LightContent,
        // `DarkContent` arrived in iOS 13, below the floor.
        DARK_ICONS => UIStatusBarStyle::DarkContent,
        // The unset state: what a plain `UIViewController` reports, so an
        // unannotated window keeps the system's style.
        _ => UIStatusBarStyle::Default,
    }
}

/// The status bar's icons, as [`encode`] writes them.
#[derive(Default)]
struct BarIcons {
    /// What the content asked for.
    asked: AtomicU8,
    /// What is seen on the window's own colour, which the bar has while the content asks for none.
    ground: AtomicU8,
}

impl BarIcons {
    fn shown(&self) -> u8 {
        match self.asked.load(Ordering::Acquire) {
            UNSET => self.ground.load(Ordering::Acquire),
            asked => asked,
        }
    }
}

/// The root view controller's ivars: the status-bar style it reports and the
/// screen edges whose system gestures the application's exclusion regions
/// reach.
pub struct FluiViewControllerIvars {
    icons: Arc<BarIcons>,
    /// What the window asks of the screen.
    screen: Rc<SceneScreen>,
    deferred_edges: Cell<UIRectEdge>,
    /// The lock owner the controller answers `prefersPointerLocked` from,
    /// and its window; `None` on a device that locks no pointer.
    pointer_lock: Option<PreferredLock>,
}

/// Where a root controller reads whether it prefers the pointer locked:
/// the process's lock owner, reached weakly, and the controller's window.
#[derive(Clone)]
pub(super) struct PreferredLock {
    pub(super) locks: Weak<PointerLocks>,
    pub(super) window: WindowId,
}

define_class!(
    // SAFETY:
    // - `UIViewController` has no subclassing requirements beyond those the
    //   superclass already satisfies.
    // - The class does not implement `Drop`; its ivars are an `Arc`, an `Rc`,
    //   a `Cell` of a plain value and a `Weak`, destroyed inside the panic
    //   boundary like every class's (`ContainedIvars`).
    //
    /// The root view controller, reporting the status-bar style the content
    /// asked for, what the window asks of the screen and
    /// `preferredScreenEdgesDeferringSystemGestures` from its ivars, and
    /// `prefersPointerLocked` from the process's lock owner. One class serves
    /// them all: UIKit asks the root controller for each, and an Objective-C
    /// class name registers once per process.
    #[unsafe(super(UIViewController))]
    #[thread_kind = MainThreadOnly]
    #[name = "FluiViewController"]
    #[ivars = ContainedIvars<FluiViewControllerIvars>]
    pub(super) struct FluiViewController;

    // A panic answers what a plain `UIViewController` would: the default
    // style, and no deferred edges.
    impl FluiViewController {
        #[unsafe(method(preferredStatusBarStyle))]
        fn preferred_status_bar_style(&self) -> UIStatusBarStyle {
            os_entry(
                "preferredStatusBarStyle",
                (),
                AfterPanic::Answer(|()| UIStatusBarStyle::Default),
                || status_bar_style(self.ivars().icons.shown()),
            )
        }

        #[unsafe(method(prefersStatusBarHidden))]
        fn prefers_status_bar_hidden(&self) -> bool {
            os_entry(
                "prefersStatusBarHidden",
                (),
                AfterPanic::Answer(|()| false),
                || self.ivars().screen.wants_fullscreen(),
            )
        }

        #[unsafe(method(prefersHomeIndicatorAutoHidden))]
        fn prefers_home_indicator_auto_hidden(&self) -> bool {
            os_entry(
                "prefersHomeIndicatorAutoHidden",
                (),
                AfterPanic::Answer(|()| false),
                || self.ivars().screen.wants_fullscreen(),
            )
        }

        // A panic answers every orientation: an empty mask ends the process.
        #[unsafe(method(supportedInterfaceOrientations))]
        fn supported_interface_orientations(&self) -> UIInterfaceOrientationMask {
            os_entry(
                "supportedInterfaceOrientations",
                (),
                AfterPanic::Answer(|()| UIInterfaceOrientationMask::All),
                || UIInterfaceOrientationMask(self.ivars().screen.supported()),
            )
        }

        #[unsafe(method(prefersInterfaceOrientationLocked))]
        fn prefers_interface_orientation_locked(&self) -> bool {
            os_entry(
                "prefersInterfaceOrientationLocked",
                (),
                AfterPanic::Answer(|()| false),
                || self.ivars().screen.prefers_lock(),
            )
        }

        #[unsafe(method(preferredScreenEdgesDeferringSystemGestures))]
        fn preferred_screen_edges_deferring_system_gestures(&self) -> UIRectEdge {
            os_entry(
                "preferredScreenEdgesDeferringSystemGestures",
                (),
                AfterPanic::Answer(|()| UIRectEdge::empty()),
                || self.ivars().deferred_edges.get(),
            )
        }

        // A panic answers no lock, which holds nobody's pointer.
        #[unsafe(method(prefersPointerLocked))]
        fn prefers_pointer_locked(&self) -> bool {
            os_entry(
                "prefersPointerLocked",
                (),
                AfterPanic::Answer(|()| false),
                || {
                    self.ivars().pointer_lock.as_ref().is_some_and(|lock| {
                        lock.locks
                            .upgrade()
                            .is_some_and(|locks| locks.prefers(lock.window))
                    })
                },
            )
        }
    }

    // SAFETY: NSObjectProtocol has no additional requirements.
    unsafe impl NSObjectProtocol for FluiViewController {}
);

impl FluiViewController {
    fn new(
        mtm: MainThreadMarker,
        icons: Arc<BarIcons>,
        screen: Rc<SceneScreen>,
        deferred_edges: UIRectEdge,
        pointer_lock: Option<PreferredLock>,
    ) -> Retained<Self> {
        let this = mtm
            .alloc::<Self>()
            .set_ivars(ContainedIvars::new(FluiViewControllerIvars {
                icons,
                screen,
                deferred_edges: Cell::new(deferred_edges),
                pointer_lock,
            }));
        // SAFETY: `init` reaches UIViewController's designated initializer
        // with no nib; the receiver is the allocation whose ivars were set
        // above, which is the `define_class!` idiom.
        unsafe { msg_send![super(this), init] }
    }

    /// Defers `edges` from now on, and asks UIKit to read them again.
    pub(super) fn defer_edges(&self, edges: UIRectEdge) {
        if self.ivars().deferred_edges.replace(edges) != edges {
            self.setNeedsUpdateOfScreenEdgesDeferringSystemGestures();
        }
    }

    /// Ask UIKit to read `prefersPointerLocked` again (iPadOS 14, below the
    /// floor).
    fn refresh_pointer_lock(&self) {
        self.setNeedsUpdateOfPrefersPointerLocked();
    }
}

/// A window's requested status-bar style, the screen edges it defers, and
/// the controller reporting both.
pub(super) struct StatusBar {
    icons: Arc<BarIcons>,
    /// What the window asks of the screen, which each controller attached
    /// answers from.
    screen: NativeOwner<Rc<SceneScreen>>,
    controller: NativeOwner<RefCell<Option<Retained<FluiViewController>>>>,
    /// What each controller attached reads its lock preference from.
    pointer_lock: NativeOwner<Option<PreferredLock>>,
}

impl StatusBar {
    pub(super) fn new(
        mtm: MainThreadMarker,
        screen: SceneScreen,
        pointer_lock: Option<PreferredLock>,
    ) -> Arc<Self> {
        Arc::new(Self {
            icons: Arc::new(BarIcons::default()),
            screen: NativeOwner::new(Rc::new(screen), mtm),
            controller: NativeOwner::new(RefCell::new(None), mtm),
            pointer_lock: NativeOwner::new(pointer_lock, mtm),
        })
    }

    /// What the window asks of the screen.
    pub(super) fn screen(&self, mtm: MainThreadMarker) -> &SceneScreen {
        self.screen.get(mtm)
    }

    /// The window asks for the screen without its bars, or for them again: the
    /// attached controller has UIKit read both preferences.
    pub(super) fn refresh_bars(&self, mtm: MainThreadMarker) {
        let controller = self.controller.get(mtm).borrow().clone();
        if let Some(controller) = controller {
            controller.setNeedsStatusBarAppearanceUpdate();
            controller.setNeedsUpdateOfHomeIndicatorAutoHidden();
        }
    }

    /// The window holds the screen another way: the attached controller has
    /// UIKit read its orientations, and from iOS 16 its scene is asked to turn.
    pub(super) fn refresh_orientation(&self, mtm: MainThreadMarker, version: AppleVersion) {
        let controller = self.controller.get(mtm).borrow().clone();
        let Some(controller) = controller else {
            return;
        };
        let Some(_requests): Option<Since<GeometryRequests>> = version.since() else {
            #[expect(
                deprecated,
                reason = "iOS 15 has no other way to have the orientations read again"
            )]
            UIViewController::attemptRotationToDeviceOrientation(mtm);
            return;
        };
        controller.setNeedsUpdateOfSupportedInterfaceOrientations();
        if version.since::<OrientationLock>().is_some() {
            controller.setNeedsUpdateOfPrefersInterfaceOrientationLocked();
        }
        let scene = controller
            .viewIfLoaded()
            .and_then(|view| view.window())
            .and_then(|window| window.windowScene());
        if let Some(scene) = scene {
            let wanted = UIInterfaceOrientationMask(self.screen(mtm).requested());
            let preferences = UIWindowSceneGeometryPreferencesIOS::initWithInterfaceOrientations(
                mtm.alloc(),
                wanted,
            );
            scene.requestGeometryUpdateWithPreferences_errorHandler(&preferences, None);
        }
    }

    /// Defer `edges` from now on, on the main thread `mtm` proves, where
    /// the window that asks lives: the attached controller hears it at
    /// once, and the window hands the next one it attaches the same edges.
    pub(super) fn defer_edges(&self, mtm: MainThreadMarker, edges: UIRectEdge) {
        let controller = self.controller.get(mtm).borrow().clone();
        if let Some(controller) = controller {
            controller.defer_edges(edges);
        }
    }

    /// A root view controller reporting this window's style and deferring
    /// `deferred_edges`; it replaces the previous attachment's controller as
    /// the one to refresh.
    pub(super) fn attach_controller(
        &self,
        mtm: MainThreadMarker,
        deferred_edges: UIRectEdge,
    ) -> Retained<FluiViewController> {
        let controller = FluiViewController::new(
            mtm,
            Arc::clone(&self.icons),
            Rc::clone(self.screen.get(mtm)),
            deferred_edges,
            self.pointer_lock.get(mtm).clone(),
        );
        let replaced = self
            .controller
            .get(mtm)
            .borrow_mut()
            .replace(controller.clone());
        drop(replaced);
        controller
    }

    /// The lock owner changed whether the window prefers the lock, or the
    /// system let go of a lock the window still asks for: the attached
    /// controller asks UIKit to read the preference again, on the main
    /// thread `mtm` proves. A window not in a scene has no controller to
    /// tell; the next one reads the owner when UIKit asks.
    pub(super) fn refresh_pointer_lock(&self, mtm: MainThreadMarker) {
        // Cloned out first: no borrow is held while UIKit is messaged.
        let controller = self.controller.get(mtm).borrow().clone();
        if let Some(controller) = controller {
            controller.refresh_pointer_lock();
        }
    }

    /// Forget the detached controller.
    pub(super) fn detach_controller(&self, mtm: MainThreadMarker) {
        let retired = self.controller.get(mtm).borrow_mut().take();
        drop(retired);
    }

    /// The window's frames clear to `ground`: the bar draws the icons seen on it until the content
    /// asks for others.
    pub(super) fn stand_on(&self, mtm: MainThreadMarker, ground: OpaqueColor) {
        let icons = encode(icons_over(ground));
        if self.icons.ground.swap(icons, Ordering::AcqRel) != icons {
            self.refresh(mtm);
        }
    }

    fn refresh(&self, mtm: MainThreadMarker) {
        let controller = self.controller.get(mtm).borrow().clone();
        if let Some(controller) = controller {
            controller.setNeedsStatusBarAppearanceUpdate();
        }
    }
}

/// `PlatformSystemChrome` for one iOS window.
pub struct IOSSystemChrome(pub(super) Arc<StatusBar>);

impl std::fmt::Debug for IOSSystemChrome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IOSSystemChrome").finish_non_exhaustive()
    }
}

/// UIKit asks a window's root controller for its status bar, so the
/// chrome is the window's own: the position hands out what the window
/// keeps.
impl crate::host::Chrome<crate::owner::apple::ios::ViewRef> for IOSSystemChrome {
    fn for_window(
        window: &crate::owner::apple::ios::ViewRef,
    ) -> std::rc::Rc<dyn PlatformSystemChrome> {
        std::rc::Rc::clone(&window.chrome)
    }
}

impl PlatformSystemChrome for IOSSystemChrome {
    /// UIKit draws no navigation bar, and colours the home indicator itself.
    fn set_overlay_style(&self, bar: SystemBar, style: SystemUiOverlayStyle) {
        if bar != SystemBar::Status {
            return;
        }
        self.0.icons.asked.store(encode(style), Ordering::Release);
        if let Some(mtm) = MainThreadMarker::new() {
            self.0.refresh(mtm);
            return;
        }
        let status_bar = Arc::clone(&self.0);
        DispatchQueue::main().exec_async(move || {
            os_entry(
                "the status bar's refresh",
                (),
                AfterPanic::Answer(|()| ()),
                move || {
                    let mtm = MainThreadMarker::new()
                        .expect("BUG: the main queue runs on the main thread");
                    status_bar.refresh(mtm);
                },
            );
        });
    }
}
