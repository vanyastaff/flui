//! [`Platform`], the contract between the framework and the core host, and
//! [`HostPlatform`], its one implementation over a host's table (ADR-0151
//! §10).

use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::geometry::Size;
use flui_platform::transfer::DragTransport;
use flui_platform::{
    AppDataDir, DisplaySnapshot, OpenedItems, SessionEndAnswer, SessionEndPhase, SystemNotice,
    SystemPreferences, WindowCapabilities, WindowHandler, WindowOptions,
};

use crate::RefusedLinks;
use crate::error::{BootstrapError, PlatformError};
use crate::host::{
    self, Clipboard as _, Displays as _, Drag as _, Host, Launch as _, Lifecycle as _, Loop as _,
    Preferences as _, PrimarySelection as _, Storage as _, Window as _, WindowPositions,
    WindowRefOf,
};
use crate::host_window::{HostWindow, OwnerThreadToken};
use crate::owner::{OpenWindowError, OwnerPlatform};
#[cfg(not(target_arch = "wasm32"))]
use crate::storage::CacheFolder;
use crate::storage::DataStore;

/// What the platform tells and asks the application it runs, passed once to
/// [`Platform::run`] (ADR-0254 §4).
///
/// One method per obligation, none with a default body: a handler that does
/// not care about one says so in code. Every method is called on the owner
/// thread, through the one call point in `owner/`, with no lock or borrow of
/// the host held, so a method may quit, open a window or reach the platform in
/// any other way. `ready` hands over the owner capability by value; every other
/// method borrows it for the call, so a handler needs no copy of its own.
///
/// What the platform reports (a quit, a reopen, a host notice) is accepted
/// whether or not the handler can hear it yet: one that arrives before `ready`
/// has returned, while another of these methods runs, or on another thread,
/// waits in order and is delivered on the owner thread once the handler can
/// hear it. What the platform asks (a session end's answer, the exit policy,
/// the wake deadline) is asked at once, re-entrantly if need be; before `ready`
/// and after the loop ended the host answers it itself.
///
/// A panicking method is contained: what the platform had accepted behind it
/// is still delivered, each in its own containment, and the first panic is
/// raised afterwards. A second panic never replaces the first.
///
/// A trait of the host crate, not of the contract: it names
/// [`OwnerPlatform`], so what implements it is code that runs a host itself —
/// the composition root (`flui-app`), and an example or test that drives
/// `flui-native` directly (ADR-0151 §9). It is not `Send`: the handler lives
/// on the owner thread with the capability it receives.
pub trait AppHandler: 'static {
    /// The loop runs and windows can open: the application's bootstrap.
    /// Called once, before any other method, with the owner-thread capability
    /// (ADR-0039), which the application may keep for the loop's life.
    ///
    /// # Errors
    /// A bootstrap that failed (window creation, GPU initialisation, the root
    /// widget): [`Platform::run`] stops entering, or promptly exits, its loop
    /// and returns it as [`PlatformError::Bootstrap`].
    fn ready(&self, owner: OwnerPlatform) -> Result<(), BootstrapError>;

    /// The platform quits: its loop stopped, or is about to. Delivered once
    /// per run.
    fn quit_requested(&self, owner: &OwnerPlatform);

    /// The user or the system asked the application to quit, apart from a
    /// session end: AppKit's Quit (the Dock's menu, a quit Apple Event,
    /// `terminate:` from any sender). The answer decides whether the platform
    /// quits now ([`QuitAnswer`]). Asked on the owner thread outside the
    /// native callback that heard the request, which the platform has already
    /// answered by keeping the application running. The Win32, X11 and
    /// Wayland hosts hear no such request (each of their closes reaches one
    /// window's handler, and a session end reaches
    /// [`session_end`](Self::session_end)); iOS, Android and the web cannot
    /// be asked to quit; the headless host asks when a test reports one
    /// (`HeadlessHostEvents::quit`, with `scripted`).
    fn quit_asked(&self, owner: &OwnerPlatform) -> QuitAnswer;

    /// The user reopened the application: a click on its Dock icon (AppKit),
    /// or, on Linux and Windows, a later launch of one that keeps one
    /// instance which opens nothing, made while it shows no window: none is
    /// open, or each one is hidden. A later launch that opens URLs or files
    /// reaches [`opened`](Self::opened) alone (ADR-0339 §7).
    fn reopen(&self, owner: &OwnerPlatform);

    /// The operating system opened URLs or files with the application: a
    /// link, a custom-scheme URL, a document, at launch or while it runs.
    /// `opened_items` is bounded already ([`OpenedItems::bounded`]; the host logs what
    /// that dropped); what it carries is
    /// still untrusted text, which the UI runtime parses and admits
    /// (`UiRuntime::open_url`). Reported in order with the other reports, so
    /// one the operating system gives at launch is heard right after `ready`
    /// returns; of those that wait for the handler at once, the first
    /// sixteen are kept and a later one is dropped with a warning.
    fn opened(&self, owner: &OwnerPlatform, opened_items: OpenedItems);

    /// The links of `opened_items` the application does not open, and why, asked
    /// as a host that keeps one instance answers a later launch whose links
    /// they are: the later process says so and ends as a failure (ADR-0339
    /// §7). [`opened`](Self::opened) follows with the whole of it, where the
    /// same rule refuses the same links. `None` when the application cannot
    /// say: the launch is handed back to its process, which runs on its own.
    /// The answer opens nothing, waits for nothing and calls none of the
    /// application's callbacks: it can be asked while another of these
    /// methods runs, a handler inside a modal loop included.
    fn refused_links(
        &self,
        owner: &OwnerPlatform,
        opened_items: &OpenedItems,
    ) -> Option<RefusedLinks>;

    /// A phase of the user's session ending (log off, restart, shut down),
    /// possibly inside a nested native loop. The answer to
    /// [`SessionEndPhase::Query`] decides whether the platform asks the user to
    /// wait; it is read for no other phase. A host without session-end
    /// messages never asks.
    fn session_end(&self, owner: &OwnerPlatform, phase: SessionEndPhase) -> SessionEndAnswer;

    /// A system notice other than a session end's phases: sleep, wake, the
    /// session locking or unlocking, memory pressure. Before a
    /// [`SystemNotice::Wake`] is delivered, the platform marks its display
    /// snapshot and every window's published state stale.
    fn host_notice(&self, owner: &OwnerPlatform, notice: SystemNotice);

    /// Whether the platform may end its loop now that its own window
    /// bookkeeping holds no window ([`ExitAnswer`]). Asked by the Win32,
    /// AppKit, X11, Wayland and headless hosts when their last window closes, and
    /// again on [`Platform::request_exit_policy_reevaluation`]; Android, the
    /// web and iOS leave the end of the process to the Activity, the page and
    /// UIKit.
    fn exit_policy(&self, owner: &OwnerPlatform) -> ExitAnswer;

    /// The earliest wall-clock instant the loop is to wake at even with
    /// nothing else to do (a gesture's hold deadline, a timer), or `None`.
    /// Asked once per idle iteration by the hosts that wait idle (Win32,
    /// AppKit, X11, Wayland, Android, iOS); the headless and web hosts have no idle
    /// wait to bound. A loop that serves the deadline with frames wakes for it
    /// no sooner than a window can take one: the Wayland loop waits out a
    /// window's frame callback, and does not wake by time while every window
    /// waits for the compositor. The deadline stays armed until delivered.
    fn wake_deadline(&self, owner: &OwnerPlatform) -> Option<web_time::Instant>;

    /// The earliest wall-clock instant the owner must get a turn at, with or
    /// without a window open, for work that is no frame (a bounded wait, a
    /// held write), or `None` (ADR-0343 §1). At that instant the loop gives
    /// the owner one turn, as [`PlatformProxy::wake`](crate::PlatformProxy::wake)
    /// does, and asks no window for a frame. An instant delivered once is
    /// delivered again only after an owner turn ran, so the obligation stays
    /// until the handler moves it at its turn.
    ///
    /// Every host asks it after every owner turn: the Win32 loop and its modal
    /// loops and the X11, Wayland and Android loops before each wait, which
    /// follows every turn; AppKit, UIKit and the web after each turn and once
    /// the handler bootstrapped, through a timer of the main queue or the
    /// page; the headless host when a test drives
    /// `HeadlessOwnerTurns::drive_at` (with `scripted`).
    /// A handler that moves its turn deadline outside an owner turn asks for
    /// one ([`PlatformProxy::wake`](crate::PlatformProxy::wake)).
    fn turn_deadline(&self, owner: &OwnerPlatform) -> Option<web_time::Instant>;
}

/// The application's answer to [`AppHandler::exit_policy`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "each host acts on each answer, and a `_` arm would end or keep the loop by accident"
)]
pub enum ExitAnswer {
    /// The loop may end.
    End,
    /// The loop keeps running: another window is about to open, or a service
    /// holds the application.
    KeepRunning,
    /// The application has no policy of its own: the host decides as it does
    /// before `ready` and after the loop ended. The Win32, AppKit, X11 and Wayland
    /// hosts end the loop; the headless host keeps it running. A handler that
    /// panics is answered for this way too, on every host.
    HostDecides,
}

/// The application's answer to [`AppHandler::quit_asked`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a quit is carried out or it is not, and a `_` arm would quit or keep the application by accident"
)]
pub enum QuitAnswer {
    /// Quit now: the platform closes every window, past their handlers, and
    /// ends its loop. Also the answer before `ready` and after the loop
    /// ended, when no handler can be asked.
    Quit,
    /// Keep running. The application refused, or asks its windows first and
    /// quits itself ([`OwnerPlatform::quit`],
    /// [`PlatformProxy::request_quit`](crate::PlatformProxy::request_quit))
    /// once every one of them lets it. A handler that panics is answered for
    /// this way: a panic is no consent to lose what the windows hold.
    KeepRunning,
}

impl ExitAnswer {
    /// Whether the loop ends on this answer, for a host whose own default is
    /// `host_ends`.
    pub(crate) fn ends_loop(self, host_ends: bool) -> bool {
        match self {
            Self::End => true,
            Self::KeepRunning => false,
            Self::HostDecides => host_ends,
        }
    }
}

mod sealed {
    use std::rc::Rc;

    use flui_platform::AppDataDir;
    use flui_platform::transfer::DragTransport;

    use crate::host_window::OwnerThreadToken;
    #[cfg(not(target_arch = "wasm32"))]
    use crate::storage::CacheFolder;
    use crate::storage::DataStore;

    /// The seal of [`Platform`](super::Platform): public in a private module,
    /// so only this crate can implement it, and implemented for
    /// [`HostPlatform`](super::HostPlatform) alone.
    ///
    /// It also carries what only [`OwnerPlatform`](crate::OwnerPlatform)
    /// reaches of the host (ADR-0327 §1). A method of a supertrait is callable
    /// on a `dyn Platform` from any crate, so each takes an
    /// `OwnerThreadToken`, which no other crate can name or build.
    #[diagnostic::on_unimplemented(
        message = "`{Self}` cannot implement `Platform`: the trait is sealed",
        label = "not the platform of a host in `flui-native`",
        note = "`HostPlatform<H>` over a host's table is the one implementation of `Platform`; a new platform is a host table in `flui-native` (ADR-0151 §5, §10)"
    )]
    pub trait Sealed {
        /// [`OwnerPlatform::data_transfer`](crate::OwnerPlatform::data_transfer).
        /// Returns clones of ONE transport per platform instance: the
        /// transport owns connection-like state (the offer table) behind an
        /// `Rc`, never reconstructed per call, since two independently minted
        /// tables would split the id space and let cross-table ids pass each
        /// other's generation checks (ADR-0312 §2).
        fn data_transfer(&self, owner: OwnerThreadToken) -> Rc<dyn DragTransport>;

        /// [`OwnerPlatform::release_session_end`](crate::OwnerPlatform::release_session_end).
        fn release_session_end(&self, owner: OwnerThreadToken);

        /// [`OwnerPlatform::data_store`](crate::OwnerPlatform::data_store).
        fn data_store(&self, owner: OwnerThreadToken, app: &AppDataDir) -> Option<DataStore>;

        /// [`OwnerPlatform::cache_folder`](crate::OwnerPlatform::cache_folder).
        #[cfg(not(target_arch = "wasm32"))]
        fn cache_folder(&self, owner: OwnerThreadToken, app: &AppDataDir) -> Option<CacheFolder>;
    }
}

/// Core platform abstraction trait
///
/// This trait provides the complete interface for platform-specific operations.
/// Every host answers it as [`HostPlatform`] over the host's table (Win32,
/// AppKit, UIKit, Android, the web, X11, Wayland, headless).
///
/// # Architecture
///
/// The Platform trait follows several key design principles from GPUI:
///
/// - **Unified API**: Single trait for all platform operations
/// - **One handler per run**: what the platform tells and asks the
///   application goes to the [`AppHandler`] passed to [`run`](Self::run), and
///   what a window delivers to the handler it was opened with
/// - **Owner-local interior mutability**: Owner-thread state lives in `Rc`,
///   `Cell` and `RefCell` (ADR-0327 §1); cross-thread work enters through
///   [`PlatformProxy`](crate::PlatformProxy)
/// - **Type erasure**: Returns `Rc<dyn Trait>` on the owner thread and
///   `Arc<dyn Trait>` only for capabilities that cross threads
///
/// # Sealed (ADR-0151 §5)
///
/// A private supertrait, implemented for [`HostPlatform`] alone, keeps every
/// implementation in this crate: an outside `impl Platform` does not compile
/// (`trybuild_ui::ui_tests` pins the error). It could not have run either:
/// `run`'s [`AppHandler::ready`] receives an [`OwnerPlatform`], which only a
/// `pub(crate)` constructor here mints. A new platform is a host table in
/// `hosts/`, not another implementation of this trait.
pub trait Platform: sealed::Sealed + 'static {
    // ==================== Core System ====================

    // ==================== Lifecycle ====================

    /// Run the platform event loop, telling and asking `handler` what the
    /// platform has for the application (ADR-0254 §4).
    ///
    /// Takes the platform and the current thread, which becomes the owner
    /// thread. [`AppHandler::ready`] is called once, synchronously, on it,
    /// with the [`OwnerPlatform`] by value: it can open windows and reach every
    /// other owner-affine operation, and mint the [`PlatformProxy`](crate::PlatformProxy)
    /// another thread reaches the owner through. The handler is the one place
    /// a quit, a reopen, a session end, a host notice and the exit and
    /// wake-deadline questions go for the rest of the run; it is released when
    /// the loop ends.
    ///
    /// Takes `self: Box<Self>`: the run consumes the platform.
    ///
    /// Desktop event loops, including standalone AppKit, return after orderly
    /// shutdown. Backends tied to a page/process lifetime may not return.
    ///
    /// # Errors
    /// Propagates `ready`'s own `Err` as [`PlatformError::Bootstrap`], with
    /// the handler's error preserved as its `source` (a bootstrap failure —
    /// window creation, GPU init, root-widget attach — has no other return
    /// path back to `run`'s caller). Every backend stops entering, or promptly
    /// exits, its loop on that `Err` rather than continuing with a broken app:
    /// a returned error means the loop never ran a single iteration with the
    /// bootstrap incomplete. A backend may also return
    /// [`PlatformError::EventLoop`] for a platform-level failure unrelated to
    /// `ready`.
    fn run(self: Box<Self>, handler: Rc<dyn AppHandler>) -> Result<(), PlatformError>;

    /// Request the application to quit
    ///
    /// This may not quit immediately - the platform will clean up and then
    /// exit, and tell the handler ([`AppHandler::quit_requested`]).
    fn quit(&self);

    /// Ask the handler's [`AppHandler::exit_policy`] again on the event-loop
    /// owner thread, even though no window is closing right now.
    ///
    /// Exists because the exit policy is otherwise only asked when a window
    /// closes: an application whose *last window is already gone* can be held
    /// open by something the platform cannot see (issue #558's keep-alive
    /// application services), and when that holder releases — on a worker
    /// thread, with no window left to produce events — nothing would ever ask
    /// again, so the veto would be permanent and the process would linger
    /// forever. Backends that support this wake the owner loop; the owner then
    /// asks exactly as the window-close path does (only when its window
    /// bookkeeping is empty) and exits if the handler now allows it.
    ///
    /// Called on the owner thread: through [`OwnerPlatform`], or in the owner turn a
    /// [`PlatformProxy::request_exit_policy_reevaluation`](crate::PlatformProxy::request_exit_policy_reevaluation)
    /// from another thread posts. Coalesced (a burst of requests costs
    /// one re-check); always safe to over-call — a re-check while windows
    /// are still open, or while the handler still vetoes, is a no-op.
    ///
    /// The Win32, AppKit, X11 and Wayland hosts wake their owner loop to re-check.
    /// Android, the web and iOS have no exit policy to ask again, so a
    /// keep-alive holder's release does not end the process there until an
    /// explicit [`quit`](Self::quit). The headless host parks the request; its
    /// embedder drives the actual re-check on the owner thread
    /// (`HeadlessExitReevaluation::drive`).
    fn request_exit_policy_reevaluation(&self);

    // ==================== Window Management ====================

    /// Create and open a new window, whose deliveries go to `handler`
    /// (ADR-0254 §4).
    ///
    /// The handler exists before the window's first event: its first input
    /// is the window's capability snapshot, delivered before this call
    /// returns, and it is the one place the window's input, state changes,
    /// frame and close requests, close and surface changes go. Call it on the
    /// owner thread, which the handler lives on; a refused open drops it.
    ///
    /// Returns the canonical shared window identity. The platform event loop,
    /// presentation owner, and raster surface clone this same allocation; no
    /// boxed forwarding handle or duplicate window wrapper is created.
    ///
    /// # Errors
    /// [`OpenWindowError`] — the same typed taxonomy the
    /// [`OwnerPlatform`]/`PlatformProxy` capability surfaces use (ADR-0039):
    /// [`Backend`](OpenWindowError::Backend) when the OS-level creation
    /// itself fails; backends with an owner lane that defers additionally
    /// surface [`LaneFull`](OpenWindowError::LaneFull) /
    /// [`OwnerGone`](OpenWindowError::OwnerGone) /
    /// [`Unavailable`](OpenWindowError::Unavailable) for cross-thread
    /// lifecycle refusals.
    fn open_window(
        &self,
        options: WindowOptions,
        handler: Rc<dyn WindowHandler>,
    ) -> Result<Rc<dyn HostWindow>, OpenWindowError>;

    /// Read system preferences independently of any user window.
    ///
    /// Call on the platform owner thread. Backends without an observation
    /// mechanism return unknown fields, leaving fallback policy to consumers.
    /// Windows keeps native subscriptions for this host's lifetime and schedules
    /// an owner wake when a read is needed. A wake can combine other owner work;
    /// it is not itself a preference snapshot.
    ///
    /// # Errors
    /// Reports a failed native read or an unavailable owner. An error is not an
    /// observation that a setting has been disabled.
    fn preferences(&self) -> Result<flui_platform::SystemPreferences, PlatformError>;

    /// The application delivered `values`, which [`preferences`](Self::preferences)
    /// returned, to its runtimes. Call on the owner thread once the delivery
    /// is accepted. A host that counts a change as delivered only then (Windows,
    /// macOS, Android, the Web) reads a change it handed out and never heard confirmed
    /// again in the next owner turn; the rest ignore the call. A confirmation of
    /// a read older than one already confirmed is ignored.
    fn preferences_delivered(&self, values: &flui_platform::SystemPreferences);

    // ==================== Display Management ====================

    /// Sample every display (monitor) the platform knows right now.
    ///
    /// Call on the platform owner thread. The value is immutable: identity,
    /// name, bounds, usable bounds, scale factor and the refresh period of each
    /// display's current mode (`None` when the OS does not report one — never a
    /// guessed 60 Hz). A source that learns of a change from the OS invalidates
    /// this by waking the owner; the host then samples again, so a change
    /// between registering the source and the first sample is not lost. A
    /// failed read is an error, not an empty snapshot: the host keeps the last
    /// snapshot it accepted.
    ///
    /// Display ids come from the platform's own
    /// [`DisplayRegistry`](flui_platform::DisplayRegistry) and are
    /// comparable only with ids from this platform instance (ADR-0236).
    ///
    /// # Errors
    /// Reports a failed native read or a platform with no display source
    /// compiled in.
    fn display_snapshot(&self) -> Result<DisplaySnapshot, PlatformError>;

    // ==================== Clipboard and data transfer ====================

    /// The host's plain-text clipboard, owner-local: the application's
    /// clipboard provider builds its handles over it (ADR-0152).
    fn clipboard(&self) -> std::rc::Rc<dyn crate::NativeClipboard>;

    /// The host's primary selection, owner-local, where the platform has one
    /// (X11 and Wayland); `None` elsewhere. The application's primary
    /// selection provider builds its handles over it (ADR-0152).
    fn primary_selection(&self) -> Option<std::rc::Rc<dyn crate::NativePrimarySelection>>;

    // ==================== App Activation ====================

    /// Activate the application (bring to front).
    ///
    /// Every host does nothing on this call, on purpose: an application is
    /// brought forward through one of its windows (`WindowCommand::Activate`),
    /// under the OS's focus rules, which refuse an application the user is not
    /// working with and turn the request into one for the user's attention.
    /// Windows grants the foreground only to the process in front, one it
    /// started or handed the right (`AllowSetForegroundWindow`); Wayland only
    /// to a window whose `xdg-activation` token the compositor accepts. AppKit
    /// activates the application once, as its loop starts, not on this call;
    /// UIKit and Android decide which application is in front; the Web has
    /// no way to.
    fn activate(&self, ignoring_other_apps: bool);

    /// What this platform does for the application when the user's session
    /// ends: whether it holds the session for a [`SessionEndAnswer::Block`],
    /// waits a bounded time, or only tells.
    fn session_end_support(&self) -> flui_platform::SessionEndSupport;

    /// Which window commands and observations this platform's windows have,
    /// known before any window exists.
    ///
    /// It is the same set every window the platform opens reports through
    /// its state snapshot ([`WindowState::capabilities`](flui_platform::WindowState::capabilities)),
    /// so a caller can fit a remembered placement to what the window will be
    /// able to do (`WindowCapabilities::places_at_open`) before it opens one.
    fn window_capabilities(&self) -> flui_platform::WindowCapabilities;

    /// How much larger a decorated window's outer size is than its content
    /// size on a display of scale `scale_factor`, in logical pixels: the title
    /// bar and borders. Known before any window exists, so a remembered
    /// placement can be fitted by its outer size.
    ///
    /// Zero is exact for a platform whose windows have no non-client area
    /// (headless, mobile, web). Win32 and AppKit measure the frame of a
    /// window style. An X11 window's frame is its window manager's, so X11
    /// answers the one it last measured around a window: zero before the
    /// first, an under-estimate.
    fn window_frame_inset(
        &self,
        scale_factor: flui_foundation::geometry::DevicePixelRatio,
    ) -> flui_foundation::geometry::Size<f64>;

    /// The host's connection to its window system, for the life of the host
    /// (ADR-0305 §2): what the application's one GPU instance is made on, so
    /// every window's surface is made on the display its target answers.
    ///
    /// The X11 and Wayland connections answer the display handle every target
    /// of the host answers; the other hosts answer their pointerless display
    /// handle, and headless answers none.
    fn display_connection(&self) -> Arc<dyn flui_platform::DisplayConnection>;

    /// How the windows' thread waits for a raster thread of the application
    /// (ADR-0305 §9): `None` where a plain wait does, and on Win32 a wait
    /// that serves the messages the raster thread's DXGI calls send to the
    /// windows meanwhile.
    fn owner_wait(&self) -> Option<Arc<dyn flui_platform::OwnerWait>> {
        None
    }

    // ==================== Platform Info ====================

    /// Get the platform's name for debugging/logging
    fn name(&self) -> &'static str;

    /// The value the process was launched with under `key` (ADR-0288 §7): on Android the
    /// launching intent's string extra of that name; elsewhere the environment variable
    /// [`LaunchKey::environment_variable`](flui_platform::LaunchKey::environment_variable)
    /// spells, which on the iOS Simulator is what `simctl launch` passed as `SIMCTL_CHILD_`;
    /// on the web the string property of that name of the page's launch object
    /// ([`PAGE_LAUNCH_GLOBAL`](flui_platform::PAGE_LAUNCH_GLOBAL)), which the platform took off
    /// the page as it was made. `None` when the launch did not give it or gave it empty.
    ///
    /// Any thread may ask. Each ask reads the launch again, except on the web, where it reads
    /// the platform's copy.
    fn launch_value(&self, key: flui_platform::LaunchKey) -> Option<String>;

    /// The origin of the page the application runs in (`location.origin`:
    /// scheme, host and port) on the web, whose own address is how a page
    /// is opened; `None` on every other platform.
    fn page_origin(&self) -> Option<String>;

    /// Whether the desktop reaches the application through this process
    /// ([`OwnerPlatform::answers_the_desktop`](crate::OwnerPlatform::answers_the_desktop)).
    fn answers_the_desktop(&self) -> bool;

    /// Bring windows to the front with the right a service of the desktop gave
    /// ([`OwnerPlatform::keep_way_back`](crate::OwnerPlatform::keep_way_back)).
    fn keep_way_back(&self, way_back: flui_platform::capability::WayBack);

    /// Show `menu` on the application's Dock tile
    /// ([`OwnerPlatform::keep_dock_menu`](crate::OwnerPlatform::keep_dock_menu)).
    fn keep_dock_menu(&self, menu: flui_platform::capability::DockMenu);

    /// The desktop's bell
    /// ([`OwnerPlatform::bell`](crate::OwnerPlatform::bell)).
    fn bell(&self) -> Option<flui_platform::capability::Bell>;
}

// A platform stays on the thread that made it: another thread reaches it through its
// `PlatformProxy`.
static_assertions::assert_not_impl_any!(dyn Platform: Send, Sync);

/// The platform of host `H`: every [`Platform`] method answered by the
/// position of `H`'s table that holds it.
///
/// Built by the host's constructor in `hosts/`; the public names
/// (`WindowsPlatform`, `HeadlessPlatform`, …) are this type over each table.
pub struct HostPlatform<H: Host> {
    owner: Rc<H::Loop>,
    window_shared: Rc<WindowShared<H>>,
    host: PhantomData<fn() -> H>,
    /// What the platform answers the application's reads of the system with,
    /// journalled while a native capture is installed (ADR-0215 §4).
    #[cfg(all(debug_assertions, feature = "native-capture"))]
    journal: crate::journal::capture::Journal,
}

/// What the windows of host `H` share: its window position's
/// [`Shared`](host::Window::Shared).
pub(crate) type WindowShared<H> = <<H as Host>::Window as host::Window<<H as Host>::Loop>>::Shared;

impl<H: Host> HostPlatform<H> {
    /// The platform over what the host's windows share, which
    /// `window_shared` builds over the window-level positions of `H`'s table,
    /// and the loop `owner` builds over the same instance (the loop holds it
    /// as the hook it declares): what each host's constructor returns. The
    /// loop gets the one instance the platform keeps, so the two cannot see
    /// different windows; the positions are made here from `H`, so a window
    /// holds what its own table names.
    pub(crate) fn from_parts(
        window_shared: impl FnOnce(WindowPositions<WindowRefOf<H>>) -> WindowShared<H>,
        owner: impl FnOnce(&Rc<WindowShared<H>>) -> H::Loop,
    ) -> Self {
        let window_shared = Rc::new(window_shared(WindowPositions::of::<H>()));
        Self {
            owner: Rc::new(owner(&window_shared)),
            window_shared,
            host: PhantomData,
            #[cfg(all(debug_assertions, feature = "native-capture"))]
            journal: crate::journal::capture::Journal::open_stream(
                flui_protocol::native_recording::Stream::Platform,
            ),
        }
    }

    /// [`Self::from_parts`] for a loop whose construction can fail.
    ///
    /// # Errors
    /// What `owner` reports.
    #[cfg(any(windows, apple_host, target_arch = "wasm32", linux_host))]
    pub(crate) fn try_from_parts<E>(
        window_shared: impl FnOnce(WindowPositions<WindowRefOf<H>>) -> WindowShared<H>,
        owner: impl FnOnce(&Rc<WindowShared<H>>) -> Result<H::Loop, E>,
    ) -> Result<Self, E> {
        let window_shared = Rc::new(window_shared(WindowPositions::of::<H>()));
        Ok(Self {
            owner: Rc::new(owner(&window_shared)?),
            window_shared,
            host: PhantomData,
            #[cfg(all(debug_assertions, feature = "native-capture"))]
            journal: crate::journal::capture::Journal::open_stream(
                flui_protocol::native_recording::Stream::Platform,
            ),
        })
    }

    /// The host's loop, for what a host offers beyond [`Platform`] (test
    /// controls, a scene registration).
    #[cfg_attr(
        not(any(test, feature = "scripted", target_os = "ios", target_os = "android")),
        expect(
            dead_code,
            reason = "outside the headless host's test controls only the UIKit scene registration \
                      and the Android start reach a loop through its platform"
        )
    )]
    pub(crate) fn owner(&self) -> &H::Loop {
        &self.owner
    }

    /// What the host's windows share, for what its window position offers
    /// beyond [`Platform`] (headless test controls).
    #[cfg(feature = "scripted")]
    pub(crate) fn window_shared(&self) -> &Rc<WindowShared<H>> {
        &self.window_shared
    }

    /// Run the loop as [`Platform::run`] does, on a platform the caller keeps
    /// a handle on, to read the system or quit through it from a handler on
    /// the owner thread while the loop runs; another thread reaches the loop
    /// through its [`PlatformProxy`](crate::PlatformProxy) (ADR-0327 §5).
    ///
    /// # Errors
    /// Same contract as [`Platform::run`].
    pub fn run_shared(self: Rc<Self>, handler: Rc<dyn AppHandler>) -> Result<(), PlatformError> {
        let owner = Rc::clone(&self.owner);
        let platform: Rc<dyn Platform> = self;
        owner.run(platform, handler)
    }
}

impl<H: Host> std::fmt::Debug for HostPlatform<H>
where
    H::Loop: std::fmt::Debug,
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // What the windows share is the loop's to show: it holds it too.
        f.debug_struct("HostPlatform")
            .field("host", &H::NAME)
            .field("loop", &self.owner)
            .finish_non_exhaustive()
    }
}

impl<H: Host> sealed::Sealed for HostPlatform<H> {
    fn data_transfer(&self, _: OwnerThreadToken) -> Rc<dyn DragTransport> {
        H::Drag::data_transfer(&self.owner)
    }

    fn release_session_end(&self, _: OwnerThreadToken) {
        H::Lifecycle::release_session_end(&self.owner);
    }

    fn data_store(&self, _: OwnerThreadToken, app: &AppDataDir) -> Option<DataStore> {
        H::Storage::data_store(&self.owner, app)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn cache_folder(&self, _: OwnerThreadToken, app: &AppDataDir) -> Option<CacheFolder> {
        H::Storage::cache_folder(&self.owner, app)
    }
}

impl<H: Host> Platform for HostPlatform<H> {
    fn run(self: Box<Self>, handler: Rc<dyn AppHandler>) -> Result<(), PlatformError> {
        Rc::<Self>::from(self).run_shared(handler)
    }

    fn quit(&self) {
        self.owner.quit();
    }

    fn request_exit_policy_reevaluation(&self) {
        self.owner.request_exit_policy_reevaluation();
    }

    fn open_window(
        &self,
        options: WindowOptions,
        handler: Rc<dyn WindowHandler>,
    ) -> Result<Rc<dyn HostWindow>, OpenWindowError> {
        let window = H::Window::open(&self.owner, &self.window_shared, options, handler)?;
        // Every lock the open took is released: the handler hears its
        // window's capabilities now, before anything later.
        window.delivery().deliver_capability_snapshot();
        Ok(window)
    }

    fn preferences(&self) -> Result<SystemPreferences, PlatformError> {
        let read = H::Preferences::sample(&self.owner);
        #[cfg(all(debug_assertions, feature = "native-capture"))]
        self.journal
            .record(crate::journal::capture::CapturedCall::Preferences(
                read.as_ref(),
            ));
        read
    }

    fn preferences_delivered(&self, values: &SystemPreferences) {
        H::Preferences::delivered(&self.owner, values);
    }

    fn display_snapshot(&self) -> Result<DisplaySnapshot, PlatformError> {
        let read = H::Displays::snapshot(&self.owner);
        #[cfg(all(debug_assertions, feature = "native-capture"))]
        self.journal
            .record(crate::journal::capture::CapturedCall::Displays(
                read.as_ref(),
            ));
        read
    }

    fn clipboard(&self) -> std::rc::Rc<dyn crate::NativeClipboard> {
        H::Clipboard::clipboard(&self.owner)
    }

    fn primary_selection(&self) -> Option<std::rc::Rc<dyn crate::NativePrimarySelection>> {
        H::PrimarySelection::primary_selection(&self.owner)
    }

    fn activate(&self, ignoring_other_apps: bool) {
        H::Lifecycle::activate(&self.owner, ignoring_other_apps);
    }

    fn session_end_support(&self) -> flui_platform::SessionEndSupport {
        H::Lifecycle::session_end_support(&self.owner)
    }

    fn window_capabilities(&self) -> WindowCapabilities {
        H::Window::capabilities(&self.owner, &self.window_shared)
    }

    fn window_frame_inset(
        &self,
        scale_factor: flui_foundation::geometry::DevicePixelRatio,
    ) -> Size<f64> {
        H::Window::frame_inset(&self.owner, &self.window_shared, scale_factor)
    }

    fn display_connection(&self) -> Arc<dyn flui_platform::DisplayConnection> {
        H::Window::display_connection(&self.owner, &self.window_shared)
    }

    fn owner_wait(&self) -> Option<Arc<dyn flui_platform::OwnerWait>> {
        H::Window::owner_wait(&self.owner, &self.window_shared)
    }

    fn name(&self) -> &'static str {
        H::NAME
    }

    fn launch_value(&self, key: flui_platform::LaunchKey) -> Option<String> {
        self.owner.launch_value(key)
    }

    fn page_origin(&self) -> Option<String> {
        self.owner.page_origin()
    }

    fn answers_the_desktop(&self) -> bool {
        self.owner.answers_the_desktop()
    }

    fn keep_way_back(&self, way_back: flui_platform::capability::WayBack) {
        self.owner.keep_way_back(way_back);
    }

    fn keep_dock_menu(&self, menu: flui_platform::capability::DockMenu) {
        self.owner.keep_dock_menu(menu);
    }

    fn bell(&self) -> Option<flui_platform::capability::Bell> {
        self.owner.bell()
    }
}
