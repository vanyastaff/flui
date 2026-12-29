//! The macOS owner thread: the AppKit `NSApplication` loop and its delegate,
//! the owner lane every thread-affine AppKit call travels through, and the wake
//! pump that actuates the registered wake deadline.
//!
//! [`MacOSLoop`] is the loop of the macOS host's table. It tracks the open
//! windows as [`HostWindow`]s, the window feature's, without naming them
//! ([`WindowRegistry`]); the clipboard and the other features keep their code
//! in their own directories and reach the owner thread through what this
//! module re-exports. The loop holds the displays, the preference source, the
//! notice channel and the notice sources through the hooks the table makes
//! ([`MacosHost`]), and is the table's displays, input, preference and
//! lifecycle position; its input position, the keyboard layout, keeps its code
//! in the input's directory (`input::apple::macos::keyboard_layout`).

// `NSApplication.activateIgnoringOtherApps`, which the loop calls as the
// application starts, is deprecated in favour of `activate`, a macOS 14 method.
#![expect(
    deprecated,
    reason = "`NSApplication.activateIgnoringOtherApps` is deprecated in favour of `activate`, which only exists from macOS 14"
)]

pub(crate) mod bitmap;
pub(crate) mod content_view;
pub(crate) mod display_pass;
mod dock_menu;
mod loop_control;
pub(crate) mod menu_bar;
pub(crate) mod observation;
mod owner_lane;
pub(crate) mod popup_view;
mod wake_pump;

pub(crate) use loop_control::LoopControl;
pub(crate) use owner_lane::{
    LaneTimer, exec_after_on_owner, exec_async_on_owner, on_owner_thread, owner_queue,
    run_cleanup_guarded,
};
pub(crate) use wake_pump::WeakWakePump;

/// What the macOS host's table names for its owner thread (ADR-0151 §10): the
/// displays, the preference source, the notice channel and the notice sources
/// the loop holds. The owner reaches them through the hooks and names no
/// feature.
pub(crate) trait MacosHost: 'static {
    /// The displays, made once per loop: the loop holds them for the table's
    /// displays position and hands them to every window it opens.
    fn displays(main: MainThreadMarker) -> Arc<dyn HostDisplays>;

    /// The system preference source, for the table's preference position; it
    /// wakes the owner behind `signal` when what it reads changes.
    fn preferences(signal: &Arc<OwnerSignal>) -> Box<dyn SystemPreferenceSource>;

    /// The channel the host's system notices take to the application.
    fn notices(app: &Rc<AppDelivery>) -> Rc<dyn NoticeChannel>;

    /// The sources of those notices, for the loop whose channel is `notices`
    /// and whose control answers the terminate request; nothing listens until
    /// the loop starts them.
    fn notice_sources(
        notices: &Rc<dyn NoticeChannel>,
        control: &Arc<LoopControl>,
        main: MainThreadMarker,
    ) -> Box<dyn NoticeSources>;

    /// What each window's content view dispatches to: its input and its text
    /// input, made with the view.
    fn view_hooks() -> content_view::ViewHooks;
}

/// An AppKit rectangle as the geometry type the shared rules take.
pub(crate) fn bounds_of(rect: objc2_foundation::NSRect) -> flui_foundation::geometry::Bounds<f64> {
    flui_foundation::geometry::Bounds {
        origin: flui_foundation::geometry::Point::new(rect.origin.x, rect.origin.y),
        size: flui_foundation::geometry::Size::new(rect.size.width, rect.size.height),
    }
}

/// The sources of the macOS host's system notices, which the loop starts once
/// the application has bootstrapped: a notice that arrived earlier would find
/// no hook installed and be lost.
pub(crate) trait NoticeSources {
    /// Listen to the operating system until the returned watch is dropped.
    fn listen(&self) -> Watch;
}

/// The host's screens as the loop and the windows it opens reach them, which
/// the table makes ([`MacosHost::displays`]). A wake marks them stale.
pub(crate) trait HostDisplays: StaleOnWake {
    /// The displays now: the last sample while nothing has invalidated it,
    /// otherwise a fresh one.
    ///
    /// # Errors
    /// [`PlatformError::Displays`] when the snapshot revision space is used up.
    fn snapshot(&self, mtm: MainThreadMarker) -> Result<DisplaySnapshot, PlatformError>;

    /// Mark the snapshot stale; the next [`snapshot`](Self::snapshot) samples
    /// again. Any thread.
    fn invalidate(&self);

    /// The last published snapshot; never samples. What a window reads and
    /// places its position against: the displays an application read, so a
    /// position it was given converts back exactly.
    fn published(&self) -> DisplaySnapshot;

    /// The id of the display `screen` is on; `None` for a screen the source
    /// leaves out.
    fn id_of(&self, screen: &NSScreen) -> Option<DisplayId>;

    /// Mark the screens stale and wake the owner behind `signal` when AppKit
    /// reports a change of screen parameters, or Foundation a change of the
    /// power state (Low Power Mode, which changes a display's refresh
    /// period), until the watch is dropped.
    fn observe(self: Arc<Self>, signal: &Arc<OwnerSignal>) -> Watch;

    /// The macOS version the process runs on, read once (ADR-0244).
    fn version(&self) -> crate::version::gate::apple::MacOSVersion;
}

use std::{cell::OnceCell, rc::Rc, sync::Arc};

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSApplication, NSScreen};

use crate::host;
use crate::host_window::HostWindow;
use crate::owner::layout_callback::LayoutCallback;
use crate::owner::window_roster::WindowRoster;
use observation::Observation;

use crate::{
    error::PlatformError,
    owner::DirectOwnerHooks,
    owner::OwnerHooks,
    owner::OwnerPlatform,
    owner::app_delivery::AppDelivery,
    owner::apple::NativeOwner,
    owner::notices::{LifecycleHooks, NoticeChannel, StaleOnWake},
    owner::signal::OwnerSignal,
    owner::sources::SystemPreferenceSource,
    owner::watch::Watch,
    platform::AppHandler,
    platform::Platform,
};
use flui_platform::capability::DockMenu;
use flui_platform::transfer::data::DragTransport;
use flui_platform::{DisplayId, DisplaySnapshot, PlatformWindow, SystemPreferences};

/// The windows the macOS loop tracks: the window feature's, which the loop
/// holds without naming them (ADR-0151 §10). Each window adds itself when it
/// opens and leaves when it closes; the loop asks them for frames from the wake
/// pump and closes them when the application stops. A window is not `Send`
/// (ADR-0254 §5), so only the AppKit main thread, where every window is made,
/// holds or reaches them.
pub(crate) type WindowRegistry = Rc<WindowRoster<dyn HostWindow>>;

/// A macOS window as the features beside it reach it (ADR-0151 §3): its
/// content view, whether it has closed, and the owner lane every AppKit
/// message to it travels through. The table's text, accessibility and haptics
/// positions make the window's part of them from this, as the window opens.
///
/// Public where it is defined, so the host table can name it as the window's
/// reference; the module is private, so it is nameable only inside the crate.
#[derive(Clone)]
pub struct ContentViewRef {
    /// The window's content view. Not retained: it lives as long as its
    /// window, and `closed` says when a late message to it would be one to a
    /// window AppKit has been told to tear down.
    pub(crate) view: *mut objc2::runtime::AnyObject,
    /// Set once the window has closed; shared with the window.
    pub(crate) closed: Arc<std::sync::atomic::AtomicBool>,
    /// The lane every AppKit message to the view travels through.
    pub(crate) owner: &'static dispatch2::DispatchQueue,
    /// Whether `owner` is the main queue, so the main thread is the lane.
    pub(crate) owner_is_main: bool,
}

impl std::fmt::Debug for ContentViewRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ContentViewRef")
            .field("view", &self.view.addr())
            .field("closed", &self.closed)
            .finish_non_exhaustive()
    }
}

/// The macOS host's loop: the state every position of its table reads.
///
/// [`MacOSPlatform`](crate::MacOSPlatform) is its platform.
pub struct MacOSLoop {
    /// The process-wide `NSApplication` singleton, retained, reached only on
    /// the main thread a marker proves.
    pub(crate) app: NativeOwner<Retained<NSApplication>>,

    /// Open windows (keyed by NSWindow pointer as u64)
    pub(crate) windows: WindowRegistry,

    /// The application's menu bar, installed while the loop runs.
    pub(crate) menu_bar: Rc<menu_bar::MenuBar>,

    /// What the loop delivers to the application's handler, which `run` binds.
    app_delivery: Rc<AppDelivery>,

    /// Delivers the wake deadline the application's handler asks for, since
    /// AppKit's own loop takes no instant to wake at (see `wake_pump`). Each
    /// window holds a `Weak` back to its ticks and arms it from
    /// `request_redraw`.
    pub(crate) wake_pump: Rc<wake_pump::WakePump>,

    pub(crate) loop_control: Arc<LoopControl>,

    /// The system preference source the table built, with the observers that
    /// wake the owner when it changes.
    preferences: Box<dyn SystemPreferenceSource>,

    /// The sources of the host's system notices, as the table built them.
    notice_sources: Box<dyn NoticeSources>,

    /// The id registry and last snapshot of the displays, as the table made
    /// them; shared with every window so each names its screen by the same
    /// identity.
    pub(crate) displays: Arc<dyn HostDisplays>,

    /// Marks `displays` stale and wakes the owner when the screens' parameters
    /// or the power state change ([`HostDisplays::observe`]); removed when the
    /// platform is dropped.
    _screen_observer: NativeOwner<Watch>,

    /// Where sleep, wake, lock and memory notices go, and what a wake marks
    /// stale before the host hears of it.
    pub(crate) notices: Rc<dyn NoticeChannel>,

    /// What each window's content view dispatches to, as the table made it.
    pub(crate) view_hooks: content_view::ViewHooks,

    /// The observation of the selected keyboard input source that calls
    /// `layout_changed`, made at the first registration
    /// (`input::apple::macos::keyboard_layout`) and removed with the loop,
    /// before the callback goes.
    pub(crate) layout_observation: OnceCell<Observation>,

    /// The keyboard layout callback of the table's input position.
    pub(crate) layout_changed: Rc<LayoutCallback>,

    /// The proof that the loop is on the AppKit main thread, which made it:
    /// the loop is neither `Send` nor `Sync`, so whoever holds it is there,
    /// and every thread-affine AppKit call it makes takes this marker.
    pub(crate) main: MainThreadMarker,
}

// Owner-local (ADR-0327 §5): the loop belongs to the main thread, which
// alone reaches the application, its windows and its observers.
static_assertions::assert_not_impl_any!(MacOSLoop: Send, Sync);

impl std::fmt::Debug for MacOSLoop {
    // Hand-written: the remaining fields are raw platform handles and callback
    // payloads with no useful Debug form. The window count is the owner
    // thread's; anywhere else the map reads empty.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MacOSLoop")
            .field("windows", &self.windows)
            .finish_non_exhaustive()
    }
}

impl MacOSLoop {
    /// A loop over the displays `H` makes.
    ///
    /// # Errors
    ///
    /// [`PlatformError::Init`] off the AppKit main thread.
    pub(crate) fn try_new<H: MacosHost>() -> Result<Self, PlatformError> {
        // AppKit is touched below (`sharedApplication`,
        // `setActivationPolicy`), so the main-thread requirement starts HERE,
        // not at `run` — `MainThreadMarker::new()` both checks it and produces
        // the token objc2's AppKit API requires, which is why there is no
        // separate pre-check.
        let mtm = MainThreadMarker::new().ok_or_else(|| PlatformError::Init {
            message: "MacOSPlatform::try_new must run on the AppKit main thread".to_string(),
        })?;

        {
            // Initialize NSApplication (the process-wide singleton).
            let app = NSApplication::sharedApplication(mtm);

            // Bind the fields the wake pump needs as locals first: the pump is
            // passed a wake closure over the windows, and both must exist
            // before the struct literal that owns them.
            let windows: WindowRegistry = Rc::default();
            let app_delivery = Rc::new(AppDelivery::new());
            let wake_pump = wake_pump::WakePump::new(Rc::clone(&app_delivery), {
                let windows = Rc::clone(&windows);
                Box::new(move || {
                    for window in windows.walk() {
                        // A frame for a window whose surface is already
                        // gone is the renderer's to decline — this only
                        // asks, exactly as `FrameWakeHandle::wake_frame`
                        // does through the same method.
                        PlatformWindow::request_redraw(window.as_ref());
                    }
                })
            });
            wake_pump.bind_main(mtm);

            tracing::info!("macOS platform initialized with AppKit");

            let loop_control = LoopControl::new(
                Rc::clone(&windows),
                Rc::clone(&app_delivery),
                Rc::downgrade(&wake_pump),
                mtm,
            );
            wake_pump.follow_looks({
                let control = Arc::downgrade(&loop_control);
                Box::new(move || {
                    if let Some(control) = control.upgrade() {
                        control.schedule_turn_deadline(mtm);
                    }
                })
            });
            let preferences = H::preferences(&loop_control.owner_signal);
            let displays = H::displays(mtm);
            let screen_observer = NativeOwner::new(
                Arc::clone(&displays).observe(&loop_control.owner_signal),
                mtm,
            );
            let notices = H::notices(&app_delivery);
            notices.mark_held_stale_on_wake(Arc::downgrade(&displays) as _);
            let notice_sources = H::notice_sources(&notices, &loop_control, mtm);
            let platform = Self {
                loop_control,
                preferences,
                notice_sources,
                app: NativeOwner::new(app, mtm),
                menu_bar: menu_bar::MenuBar::new(Rc::clone(&windows)),
                windows,
                app_delivery,
                wake_pump,
                displays,
                _screen_observer: screen_observer,
                notices,
                view_hooks: H::view_hooks(),
                layout_observation: OnceCell::new(),
                layout_changed: Rc::default(),
                main: mtm,
            };
            Ok(platform)
        }
    }
}

impl host::Loop for MacOSLoop {
    fn run(
        self: Rc<Self>,
        platform: Rc<dyn Platform>,
        handler: Rc<dyn AppHandler>,
    ) -> Result<(), PlatformError> {
        // The loop was made on the main thread and cannot have left it.
        let main = self.main;

        // The delivery holds the platform and the hooks weakly: they live in
        // this frame, past the ownership guard that tells the handler of the
        // quit as it drops.
        let turn = self.loop_control.turn(main);
        let control = Arc::downgrade(&self.loop_control);
        let hooks: Rc<dyn OwnerHooks> = Rc::new(DirectOwnerHooks::with_signal(
            Rc::clone(&platform),
            Arc::clone(&self.loop_control.owner_signal),
            &turn,
            Arc::new(move || {
                if let (Some(control), Some(main)) = (control.upgrade(), MainThreadMarker::new()) {
                    control.request(main, false);
                }
            }),
        ));
        let ownership = loop_control::LoopOwnership::acquire(
            self.app.get(main),
            Arc::clone(&self.loop_control),
            &self.menu_bar,
            main,
        )?;
        self.app_delivery.bind(handler, &platform, &hooks);
        self.app_delivery
            .ready(OwnerPlatform::new(Rc::clone(&platform), Rc::clone(&hooks)))
            .map_err(PlatformError::bootstrap)?;
        // The handler is bound: the pump may ask it for its deadline, and the
        // loop for the owner turn its bootstrap may have asked for.
        self.wake_pump.arm();
        self.loop_control.schedule_turn_deadline(main);
        // The sources start listening once the application has bootstrapped;
        // a notice that arrived earlier waited for it.
        let notice_watch = self.notice_sources.listen();
        // AppKit returns through Rust cleanup: the exit policy's parked panic,
        // the run's first failure, comes out of `run` ahead of any later one
        // (`AppDelivery::resume_after_run`).
        let mut failure = flui_foundation::panic::FirstPanic::new();
        failure.contain(|| ownership.run());
        drop(notice_watch);
        drop(ownership);
        self.app_delivery.resume_after_run(failure);

        Ok(())
    }

    fn quit(&self) {
        tracing::info!("Requesting application quit");
        self.loop_control.quit(self.main);
    }

    fn request_exit_policy_reevaluation(&self) {
        self.loop_control.request(self.main, false);
    }
}

impl host::Launch for MacOSLoop {
    /// Only a page has an origin.
    fn page_origin(&self) -> Option<String> {
        None
    }

    fn answers_the_desktop(&self) -> bool {
        true
    }

    fn keep_dock_menu(&self, menu: DockMenu) {
        self.loop_control.keep_dock_menu(self.main, menu);
    }

    fn launch_value(&self, key: flui_platform::LaunchKey) -> Option<String> {
        host::environment_launch_value(key)
    }
}

/// The displays position is the loop's: it answers from the screens the table
/// made ([`MacosHost::displays`]), on the AppKit main thread.
impl host::Displays<MacOSLoop> for MacOSLoop {
    fn snapshot(owner: &MacOSLoop) -> Result<DisplaySnapshot, PlatformError> {
        owner.displays.snapshot(owner.main)
    }
}

/// The preference position is the loop's: it reads the source the table made
/// ([`MacosHost::preferences`]).
impl host::Preferences<MacOSLoop> for MacOSLoop {
    fn sample(owner: &MacOSLoop) -> Result<SystemPreferences, PlatformError> {
        owner.preferences.sample()
    }

    fn delivered(owner: &MacOSLoop, values: &SystemPreferences) {
        owner.preferences.delivered(values);
    }
}

/// The drag position: the drops the content views share, which the table made.
impl host::Drag<MacOSLoop> for MacOSLoop {
    fn data_transfer(owner: &MacOSLoop) -> Rc<dyn DragTransport> {
        Rc::clone(&owner.view_hooks.drops) as Rc<dyn DragTransport>
    }
}

/// AppKit tells the application delegate, which is the loop's, that the user
/// reopened the application; the notice sources tell the loop control a
/// session end is announced, and the control answers the terminate request.
/// The lifecycle feature's position reaches the hooks through this.
impl LifecycleHooks for MacOSLoop {
    fn release_session_end(&self) {
        self.loop_control.session_end_released();
    }
}

impl Drop for MacOSLoop {
    fn drop(&mut self) {
        tracing::debug!("Dropping MacOSLoop");
        // No change is heard once the observation goes, and the layout
        // callback the application gave is dropped contained, not with the
        // slot.
        drop(self.layout_observation.take());
        self.layout_changed.release();
        // NSApplication is a singleton, no need to release
    }
}
