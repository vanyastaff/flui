//! The owner thread: the thread that runs a host's event loop, and what
//! proves, schedules and guards work on it (ADR-0151 §10).
//!
//! - this module: the owner-thread platform capability (ADR-0039) and the
//!   cross-thread handles minted from it;
//! - [`signal`]: coalesced owner turns and quit admission;
//! - [`panic_boundary`]: the containment a panic in user code meets before it
//!   reaches the operating system;
//! - [`call_point`]: the one point where the platform calls an application or
//!   window handler, with no lock or borrow held;
//! - `app_delivery`: what a loop delivers to the application's handler, the
//!   one passed to `run`, through one causal queue;
//! - [`frame_timing`]: a frame's times on the event clock: the frame request
//!   a host stamps, a platform's stamp rebased onto it, and the presentation
//!   reports a window's next request carries; `OpenWindows`, beside the
//!   capability, is what a loop asks of the windows it holds;
//! - `window_delivery`: what a window delivers to the handler it was opened
//!   with, through one causal queue;
//! - [`notices`]: the channel a loop pushes system notices through, which the
//!   lifecycle feature implements;
//! - `sources`: what a loop keeps of its host's preference source;
//! - `watch`: an observation a feature started for a loop, which the loop
//!   ends by dropping it;
//! - `hwnd_affinity`: the Win32 rules for which thread may reach a window
//!   and when its user data is torn down, which the owner control and the
//!   loop apply (on Windows, and in tests on every host);
//! - `windows`, `apple`, `android`, `web`, `linux` (Wayland and X11)
//!   and [`headless`]: each platform's loop, its wakes and what it owns of the
//!   thread, each on the targets its host runs on (headless everywhere);
//!   `redraw_poll`, the redraw decision around one native poll,
//!   `frame_asked`, since when a desktop window wants its next frame, `frame_hold`,
//!   how long that waits for its present to be taken, `frame_turns`, which refreshes are
//!   its own and which show what its renderer draws alone, `counted_room`, how the two
//!   share a swap chain, `frame_lead`, how long before
//!   its refresh it starts, `frame_pace`, for how many refreshes each is shown,
//!   `frame_times`, how long each took,
//!   `wake_deadline`, the rules by which a loop arms and delivers the
//!   application's turn and wake deadlines, and `modal_pace`, when a
//!   Windows modal loop asks for frames, each pure and checked on every host. A loop
//!   that serves several features through one operating-system object
//!   dispatches through hooks declared beside it, which the host registers. A
//!   feature's state or object the loop keeps (the displays, the preference
//!   source, the notice channel, a clipboard, a drag-and-drop transport) it
//!   holds in a field typed by a hook declared beside it, which the host's
//!   table fills through the loop's host trait, and it answers that position
//!   itself where it can; an observation a feature starts for the loop it keeps
//!   as a `watch::Watch`.
//!
//! [`OwnerPlatform`] carries every `Platform` operation that is owner-affine
//! on at least one real OS: window creation, display queries, activation,
//! appearance/keyboard queries, and quit. It is minted only by a backend, on
//! the thread that owns — or, before the loop starts, will own — its event
//! loop, and handed to [`AppHandler::ready`](crate::AppHandler::ready).
//! `!Send + !Sync` by phantom marker: possession proves the thread, so a
//! wrong-thread call becomes a compile error instead of a runtime assert (the
//! [`OwnerAffinity`] backstop `flui-foundation` carries).
//!
//! [`OwnerAffinity`]: flui_foundation::OwnerAffinity
//!
//! Not [`Clone`] (ADR-0039 §1): the sanctioned way to
//! hold this across owner-thread callbacks is `flui-app`'s loop-scoped
//! `OWNER_PLATFORM_HOST` TLS slot, read through its `with_owner_platform`
//! borrow-style accessor — never a durable owned copy squirreled away
//! outside that fenced accessor. [`PlatformProxy`] is how a *worker* thread
//! reaches the owner; it is `Clone` by design, since it carries no
//! thread-affine capability, only a bounded, typed, cross-thread request
//! channel.
//!
//! Only the `pub(crate)` constructor here mints an `OwnerPlatform`, so only a
//! host in this crate can hand `ready` the capability it needs; `Platform`
//! is sealed to say so in its type (ADR-0151 §5).

#[cfg(any(target_os = "ios", test))]
pub(crate) mod accessibility_slot;
#[cfg(any(target_os = "android", test))]
pub(crate) mod android;
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) mod animation_frame;
pub(crate) mod app_delivery;
#[cfg(any(apple_host, test))]
pub(crate) mod apple;
#[cfg(any(target_os = "android", target_os = "ios", test))]
pub(crate) mod background;
pub(crate) mod call_point;
#[cfg(any(x11_host, test))]
pub(crate) mod chain_presents;
#[cfg(any(windows, test))]
pub(crate) mod counted_room;
#[cfg(any(windows, linux_host, apple_host, target_os = "android", test))]
pub(crate) mod file_uri;
#[cfg(any(lead_host, test))]
pub(crate) mod frame_asked;
#[cfg(any(target_os = "android", target_os = "ios", target_arch = "wasm32", test))]
pub(crate) mod frame_demand;
#[cfg(any(lead_host, test))]
pub(crate) mod frame_hold;
#[cfg(any(lead_host, test))]
pub(crate) mod frame_lead;
#[cfg(any(lead_host, test))]
pub(crate) mod frame_pace;
#[cfg(any(lead_host, test))]
pub(crate) mod frame_times;
pub mod frame_timing;
#[cfg(any(windows, linux_host, test))]
pub(crate) mod frame_turns;
pub(crate) mod headless;
#[cfg(any(windows, linux_host, test))]
pub(crate) mod launch_arguments;
pub(crate) mod layout_callback;
#[cfg(any(linux_host, test))]
pub(crate) mod linux;
#[cfg(any(test, windows))]
pub(crate) mod modal_pace;
pub(crate) mod notices;
#[cfg(any(native_loop, test))]
pub(crate) mod opened;
// The rules by which the Win32 loop and its windows reach a window's context
// across threads: pure, so `test` compiles them on every host. Beside the
// loop's module rather than in it, which is Windows' alone.
#[cfg(any(windows, test))]
pub(crate) mod hwnd_affinity;
// The web host's launch values and URL strategy: pure, so `test` checks them on every host.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) mod page_launch;
pub(crate) mod panic_boundary;
#[cfg(any(test, target_os = "android"))]
pub(crate) mod redraw_poll;
pub(crate) mod signal;
#[cfg(any(windows, linux_host, test))]
pub(crate) mod single_instance;
#[cfg(any(windows, test))]
pub(crate) mod slot;
#[cfg(any(target_os = "macos", windows, test))]
pub(crate) mod timed_frame;
pub(crate) mod wake_deadline;
#[cfg(any(apple_host, target_os = "android", target_arch = "wasm32", linux_host))]
pub(crate) mod watch;
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) mod web_url;
pub(crate) mod window_delivery;
#[cfg(any(windows, linux_host, target_os = "macos", test))]
pub(crate) mod window_roster;
// Every native host keeps a source; the headless host keeps none, so a Linux
// build without a Linux host has no loop to keep one.
#[cfg(native_loop)]
pub(crate) mod sources;
#[cfg(target_arch = "wasm32")]
pub(crate) mod web;
#[cfg(windows)]
pub(crate) mod windows;

use std::fmt;
use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::Arc;
use std::thread::ThreadId;

use flui_foundation::{ClaimHandle, ClaimOutcome};
use flui_platform::capability::{Bell, DockMenu, WayBack};
use flui_platform::text::store::TextStoreHost;
use static_assertions::{assert_impl_all, assert_not_impl_any};

use crate::error::PlatformError;
use crate::host_window::{HostWindow, OwnerThreadToken};
use crate::platform::Platform;
use flui_platform::transfer::DragTransport;
use flui_platform::{WindowHandler, WindowId, WindowOptions};
use signal::{OwnerSignal, OwnerTurnSlot, SignalTransport};

/// The windows a loop holds through its hook, as one object: the window
/// feature's. Each loop's hook extends it with what that loop asks of them.
pub(crate) trait OpenWindows {
    /// Whether no window is open.
    fn is_empty(&self) -> bool;
}

// ============================================================================
// OwnerPlatform
// ============================================================================

/// Owner-thread platform capability. See the module docs for the full
/// contract.
///
/// It is neither `Send` nor `Sync`, which an assertion in this file holds, and
/// `tests/ui_pass/` compiles the valid owner-local and thread-safe residual callers
/// (`tests/compiler_guards.rs`).
pub struct OwnerPlatform {
    platform: Rc<dyn Platform>,
    hooks: Rc<dyn OwnerHooks>,
    /// What the operating system opened the application with before its
    /// handler was ready; only the capability `AppHandler::ready` receives
    /// has one, and what `ready` leaves is reported after it returns.
    launch: Option<Rc<std::cell::Cell<Option<flui_platform::OpenedItems>>>>,
    // `_owner_affine` makes the type `!Send + !Sync`, so owner-thread state stays
    // on the thread that created it; the fields stay private so a caller cannot
    // swap the backend or hooks out from under that affinity.
    _owner_affine: PhantomData<*const ()>,
}

impl fmt::Debug for OwnerPlatform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OwnerPlatform")
            .field("platform", &self.platform.name())
            .finish_non_exhaustive()
    }
}

impl OwnerPlatform {
    /// Minted only by a backend — at `on_ready`, or (on backends whose
    /// owner thread may create directly outside callbacks) at any later
    /// point on that same thread. `pub(crate)`: not part of the public
    /// constructor surface (see the module docs' crate-seal note).
    pub(crate) fn new(platform: Rc<dyn Platform>, hooks: Rc<dyn OwnerHooks>) -> Self {
        Self {
            platform,
            hooks,
            launch: None,
            _owner_affine: PhantomData,
        }
    }

    /// The capability `AppHandler::ready` receives, carrying what the
    /// operating system opened the application with before it was ready.
    pub(crate) fn with_launch(
        mut self,
        launch: Rc<std::cell::Cell<Option<flui_platform::OpenedItems>>>,
    ) -> Self {
        self.launch = Some(launch);
        self
    }

    /// What the operating system launched the application with: the links
    /// and files it opened before the application was ready (AppKit's
    /// `application:openURLs:` before `applicationDidFinishLaunching:`, a
    /// launch's arguments), as Flutter's initial route is read at startup.
    /// Only the capability [`AppHandler::ready`](crate::AppHandler::ready)
    /// receives has it, taken once: a bootstrap that takes it before it
    /// builds its first window opens that window on the link. What `ready`
    /// does not take reaches [`AppHandler::opened`](crate::AppHandler::opened)
    /// after it returns, so nothing the operating system opened is lost.
    #[must_use]
    pub fn take_launch_opened(&self) -> Option<flui_platform::OpenedItems> {
        self.launch.as_ref()?.take()
    }

    /// Install the loop's owner-turn callback, which replaces and drops the
    /// one before it. Worker proxies send only wake signals.
    ///
    /// Delivery is deferred, coalesced and independent of visible windows.
    /// Every host has owner turns. Once the loop stops accepting owner work
    /// (after a quit, or once its owner is gone) no turn comes, so the
    /// callback is dropped here, with its drop contained, and never runs:
    /// the same answer the loop gives a callback installed before the quit.
    pub fn on_wake(&self, callback: Box<dyn FnMut()>) {
        self.hooks.on_wake(callback);
    }

    /// The host's plain-text clipboard, owner-local: the application's
    /// clipboard provider builds its handles over it (ADR-0152).
    #[must_use]
    pub fn clipboard(&self) -> std::rc::Rc<dyn crate::NativeClipboard> {
        self.platform.clipboard()
    }

    /// The host's primary selection, owner-local, where the platform has
    /// one: the application's primary selection provider builds its handles
    /// over it (ADR-0152).
    #[must_use]
    pub fn primary_selection(&self) -> Option<std::rc::Rc<dyn crate::NativePrimarySelection>> {
        self.platform.primary_selection()
    }

    /// Tell the platform the application is done holding a session end it
    /// answered [`SessionEndAnswer::Block`](flui_platform::SessionEndAnswer::Block)
    /// to, so the session may go on: the last
    /// [`SessionEndBlock`](flui_platform::SessionEndBlock) was released. A
    /// host that holds the session open (Windows' `ShutdownBlockReason`) lets
    /// go here; one that answered synchronously has nothing to undo.
    pub fn release_session_end(&self) {
        self.platform.release_session_end(OwnerThreadToken::new());
    }

    /// What the platform does for the application when the user's session
    /// ends. See [`Platform::session_end_support`].
    #[must_use]
    pub fn session_end_support(&self) -> flui_platform::SessionEndSupport {
        self.platform.session_end_support()
    }

    /// The commands and observations every window of this platform has, known
    /// before one opens. See [`Platform::window_capabilities`].
    #[must_use]
    pub fn window_capabilities(&self) -> flui_platform::WindowCapabilities {
        self.platform.window_capabilities()
    }

    /// The title bar and border a decorated window adds to its content size on a
    /// display of scale `scale_factor`. See [`Platform::window_frame_inset`].
    #[must_use]
    pub fn window_frame_inset(
        &self,
        scale_factor: flui_foundation::geometry::DevicePixelRatio,
    ) -> flui_foundation::geometry::Size<f64> {
        self.platform.window_frame_inset(scale_factor)
    }

    /// The host's connection to its window system, which the application's
    /// one GPU instance is made on (ADR-0305 §2). See
    /// [`Platform::display_connection`].
    #[must_use]
    pub fn display_connection(&self) -> Arc<dyn flui_platform::DisplayConnection> {
        self.platform.display_connection()
    }

    /// How this thread waits for a raster thread of the application
    /// (ADR-0305 §9). See [`Platform::owner_wait`].
    #[must_use]
    pub fn owner_wait(&self) -> Option<Arc<dyn flui_platform::OwnerWait>> {
        self.platform.owner_wait()
    }

    /// Open a window whose deliveries go to `handler` (ADR-0254 §4). `Ready`
    /// is guaranteed inside `on_ready`; afterwards the backend may defer
    /// through its owner lane (where one exists), returning `Pending`.
    ///
    /// The handler exists before the window's first event: its first input
    /// is the window's capability snapshot. A refused open drops it here.
    ///
    /// # Errors
    /// See [`OpenWindowError`].
    pub fn open_window(
        &self,
        options: WindowOptions,
        handler: Rc<dyn WindowHandler>,
    ) -> Result<WindowOpen, OpenWindowError> {
        self.hooks.open_owner_window(options, handler)
    }

    /// Read the host's system preferences without choosing a user window.
    ///
    /// # Errors
    /// Forwards native read and owner-lifetime failures.
    pub fn preferences(&self) -> Result<flui_platform::SystemPreferences, PlatformError> {
        self.platform.preferences()
    }

    /// The application delivered `values`, read through
    /// [`preferences`](Self::preferences), to its runtimes
    /// ([`Platform::preferences_delivered`]).
    pub fn preferences_delivered(&self, values: &flui_platform::SystemPreferences) {
        self.platform.preferences_delivered(values);
    }

    /// Sample every display (monitor) the platform knows right now.
    ///
    /// # Errors
    /// Forwards a failed native read.
    pub fn display_snapshot(&self) -> Result<flui_platform::DisplaySnapshot, PlatformError> {
        self.platform.display_snapshot()
    }

    /// Activate the application (bring to front).
    pub fn activate(&self, ignoring_other_apps: bool) {
        self.platform.activate(ignoring_other_apps);
    }

    /// Request the application to quit.
    pub fn quit(&self) {
        self.platform.quit();
    }

    /// Ask the application handler's exit policy again, in the owner's
    /// coming turn; see [`Platform::request_exit_policy_reevaluation`].
    /// Another thread asks through
    /// [`PlatformProxy::request_exit_policy_reevaluation`].
    pub fn request_exit_policy_reevaluation(&self) {
        self.platform.request_exit_policy_reevaluation();
    }

    /// The value the process was launched with under `key`; see
    /// [`Platform::launch_value`].
    #[must_use]
    pub fn launch_value(&self, key: flui_platform::LaunchKey) -> Option<String> {
        self.platform.launch_value(key)
    }

    /// The origin of the page the application runs in on the web; see
    /// [`Platform::page_origin`].
    #[must_use]
    pub fn page_origin(&self) -> Option<String> {
        self.platform.page_origin()
    }

    /// Whether the desktop reaches the application through this process, or
    /// starts one that it reaches. Only a Linux desktop may not: it calls the
    /// application's name on the session bus, which this process does not own
    /// when it runs beside another instance or could not claim it.
    #[must_use]
    pub fn answers_the_desktop(&self) -> bool {
        self.platform.answers_the_desktop()
    }

    /// Bring windows to the front with what `way_back` holds: where the user chose
    /// something of the application's outside its windows, the desktop gave a right
    /// to come forward, which the next window activated or shown spends.
    pub fn keep_way_back(&self, way_back: WayBack) {
        self.platform.keep_way_back(way_back);
    }

    /// Show the entries of `menu` on the application's Dock tile, beside the system's
    /// own, as they are whenever the user opens it. Only macOS has a Dock.
    pub fn keep_dock_menu(&self, menu: DockMenu) {
        self.platform.keep_dock_menu(menu);
    }

    /// The desktop's bell, where it is rung through the connection to the window
    /// server: X11, and Wayland under a compositor that offers
    /// `xdg_system_bell_v1`. It rings nothing once the platform is gone.
    #[must_use]
    pub fn bell(&self) -> Option<Bell> {
        self.platform.bell()
    }

    /// Where the application `app` keeps its data on this platform.
    ///
    /// Every host but Android and headless answers with a store under the
    /// current user's data directories, its container's for a sandboxed
    /// process ([`DataStore::of_process`](crate::storage::DataStore::of_process)):
    /// they are found at the store's first call, on the thread the host runs
    /// it on, never the owner thread, and a platform that names none refuses
    /// each call (`StorageError::Inaccessible`), so such a host never answers
    /// `None`. Android answers with its process's own folders, and `None` only
    /// when the Activity reports no internal data path; headless keeps the
    /// values in memory unless a test gives it a root
    /// (`HeadlessPlatform::with_data_root`, with `scripted`).
    #[must_use]
    pub fn data_store(&self, app: &flui_platform::AppDataDir) -> Option<crate::storage::DataStore> {
        self.platform.data_store(OwnerThreadToken::new(), app)
    }

    /// The folder in which the application `app` keeps what may be lost, such
    /// as the answers of its servers: its path is found on the thread that
    /// asks it for one. `None` when an Activity reports no data path, and on a
    /// headless host unless a test gives it a root.
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub fn cache_folder(
        &self,
        app: &flui_platform::AppDataDir,
    ) -> Option<crate::storage::CacheFolder> {
        self.platform.cache_folder(OwnerThreadToken::new(), app)
    }

    /// The drag-and-drop transport (ADR-0312 §4): clones of the one
    /// transport the platform holds, whose offer table every window of the
    /// platform shares. A host without drag and drop answers
    /// [`NullDragTransport`](flui_platform::transfer::NullDragTransport).
    ///
    /// Outside this crate, reached only here (and, for a platform a test
    /// never runs, through `testing::data_transfer`): the host's own method
    /// takes a token no other
    /// crate can build, so a `dyn Platform` does not answer it.
    ///
    /// `tests/ui/platform_data_transfer_takes_a_private_token.rs` pins the diagnostic (`tests/compiler_guards.rs`).
    #[must_use]
    pub fn data_transfer(&self) -> Rc<dyn DragTransport> {
        self.platform.data_transfer(OwnerThreadToken::new())
    }

    /// The live window a deferred open built ([`PendingWindow`]), resolved on
    /// the owner thread while the window is still open. `None` if the window
    /// closed before the caller reached it or belongs to another owner.
    #[must_use]
    pub fn opened_window(&self, opened: &OpenedWindow) -> Option<Rc<dyn HostWindow>> {
        self.hooks.opened_window(opened)
    }

    /// Mints a cross-thread capability, handed to workers, UI runtimes, or
    /// tasks that need to reach the owner from off-thread.
    #[must_use]
    pub fn proxy(&self) -> PlatformProxy {
        PlatformProxy::new(self.hooks.transport())
    }

    /// `window`'s text-store host (ADR-0135): the pull-model input-method
    /// integration the presentation tells which field's store to serve.
    /// `None` when the backend offers none (a push-model backend reports
    /// its input through [`PlatformWindow::text_input`] instead).
    ///
    /// Here because the host is owner-thread state and this type proves the
    /// thread; it moves to the owner-minted window registrar of ADR-0082 §4
    /// step 2 once that exists. The runner reads it once, where it reads the
    /// accessibility bridge (`runner::presentation_window`).
    ///
    /// [`PlatformWindow::text_input`]: flui_platform::PlatformWindow::text_input
    ///
    /// In debug builds with `native-capture`, a host read while a capture
    /// was installed as the window opened journals into the window's stream
    /// what its input method does to each store it serves (ADR-0215 §4).
    #[must_use]
    pub fn text_store_host(&self, window: &Rc<dyn HostWindow>) -> Option<Rc<dyn TextStoreHost>> {
        let host = window.text_store_host(OwnerThreadToken::new())?;
        #[cfg(all(debug_assertions, feature = "native-capture"))]
        let host = crate::host_window::delivery_of(&**window).journaled_store_host(host);
        Some(host)
    }
}

// The evidence that wrong-thread owner ops are compile errors — expanded
// by every `cargo check`, including cross-typecheck on win/mac, because
// `static_assertions` is a real (non-dev) dependency (see Cargo.toml).
assert_not_impl_any!(OwnerPlatform: Send, Sync);

/// Result of an owner-thread window-open request.
#[must_use = "a Pending window creation must be waited on or polled; \
              dropping it abandons the request (the owner unwinds or skips)"]
#[expect(clippy::exhaustive_enums, reason = "a window opens at once or later")]
pub enum WindowOpen {
    /// Created synchronously. Always the case inside `on_ready`, and on
    /// backends whose owner thread may create directly outside callbacks.
    Ready(Rc<dyn HostWindow>),
    /// Enqueued on the owner lane; resolves at the loop's next drain
    /// anchor.
    Pending(PendingWindow),
}

impl fmt::Debug for WindowOpen {
    // Manual impl: `HostWindow` carries no blanket `Debug`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ready(_) => f.debug_tuple("Ready").field(&"<dyn HostWindow>").finish(),
            Self::Pending(pending) => f.debug_tuple("Pending").field(pending).finish(),
        }
    }
}

impl WindowOpen {
    /// Bootstrap convenience: unwrap `Ready`; typed error otherwise.
    /// Guaranteed to succeed inside `on_ready`.
    ///
    /// # Errors
    /// [`OpenWindowError::NotReady`] if this call is deferred (never the
    /// case inside `on_ready`).
    pub fn try_ready(self) -> Result<Rc<dyn HostWindow>, OpenWindowError> {
        match self {
            Self::Ready(window) => Ok(window),
            Self::Pending(pending) => Err(OpenWindowError::NotReady(pending)),
        }
    }
}

/// Failure to open a window through [`OwnerPlatform`], [`PlatformProxy`],
/// or [`Platform::open_window`] itself — the trait method adopted this
/// typed taxonomy when `anyhow` was retired from the crate's public API
/// (the growth ADR-0039 forecast for the methods leaving `Platform`).
///
/// `#[non_exhaustive]`: the taxonomy still grows as backends gain
/// capabilities; additions are not breaks.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum OpenWindowError {
    /// The owner lane is at capacity. `rejected` is returned so the
    /// producer can retry without rebuilding the options.
    #[error("owner lane is full (capacity {capacity})")]
    LaneFull {
        /// The lane's fixed capacity.
        capacity: usize,
        /// The options that could not be enqueued.
        rejected: Box<WindowOptions>,
    },
    /// The event-loop owner is gone. `rejected` is `Some` when refusal
    /// happens at enqueue (the producer can retry without rebuilding
    /// options) and `None` when the loop died after the request was
    /// already accepted.
    #[error("event-loop owner is gone")]
    OwnerGone {
        /// The options that could not be delivered, if known at refusal.
        rejected: Option<Box<WindowOptions>>,
    },
    /// The backend could not create the window.
    #[error("the backend could not create the window: {message}")]
    Backend {
        /// The backend's own error message.
        message: String,
    },
    /// This host opens no windows: its table's window position is absent.
    #[error("this host opens no windows: {0}")]
    Unsupported(#[from] flui_platform::Unsupported),
    /// An option asks for numbers a command setting them would be refused
    /// for: a size or position that is not finite, a size or limit that
    /// encloses no area, a minimum above the maximum
    /// ([`WindowOptions::geometry`]). The error names the option.
    #[error("{0}")]
    InvalidOption(#[from] flui_platform::InvalidWindowOption),
    /// This host issued every [`WindowId`] it can:
    /// it opens no window again, rather than give one an id another window
    /// had.
    #[error("this host has issued every window id")]
    IdsExhausted(#[from] flui_foundation::IdExhausted),
    /// The event loop cannot service window creation from this call site in
    /// its current lifecycle state: called before `Platform::run` started
    /// the loop, from another thread while bootstrap (`on_ready`) is still
    /// running, or on the owner thread where blocking on the very lane the
    /// owner drains would deadlock. Distinct from
    /// [`OwnerGone`](Self::OwnerGone) — the loop has not died; this call
    /// site simply cannot be serviced right now. The message names the
    /// exact condition and the sanctioned alternative.
    #[error("window creation is unavailable from this call site: {message}")]
    Unavailable {
        /// The exact lifecycle condition, in the backend's own words.
        message: String,
    },
    /// Window creation was deferred; this call site requires `Ready`.
    #[error("window creation was deferred; this call site requires Ready")]
    NotReady(PendingWindow),
    /// An earlier [`try_take`](PendingWindow::try_take) on this same
    /// `PendingWindow` already claimed the result — there is nothing left
    /// to hand back. Not a slot-invariant violation, just a
    /// caller-sequencing fact (mirrors [`WaitError::AlreadyClaimed`]):
    /// `try_take` takes `&mut self`, so nothing stops a caller from
    /// following a successful `try_take` with a poll of the `Future` impl
    /// on the same handle.
    #[error("the pending window was already claimed by an earlier try_take call")]
    AlreadyClaimed,
}

// ============================================================================
// PlatformProxy
// ============================================================================

/// Builds a window's handler on the owner thread, for a window opened from
/// another thread ([`PlatformProxy::open_window`]): the handler is an `Rc`,
/// which cannot cross threads, so the request carries what builds it.
pub type WindowHandlerFactory = Box<dyn FnOnce() -> Rc<dyn WindowHandler> + Send>;

/// A window opened from another thread: its options, and what builds its
/// handler on the owner thread. A refused request hands both back.
pub struct MainWindowReceipt {
    /// The window's options.
    pub options: WindowOptions,
    /// Builds the window's handler, once, on the owner thread.
    pub handler: WindowHandlerFactory,
}

impl MainWindowReceipt {
    /// A request for a window with `options`, whose handler `handler` builds
    /// on the owner thread.
    #[must_use]
    pub fn new(
        options: WindowOptions,
        handler: impl FnOnce() -> Rc<dyn WindowHandler> + Send + 'static,
    ) -> Self {
        Self {
            options,
            handler: Box::new(handler),
        }
    }
}

impl MainWindowReceipt {
    /// Run the factory, once, on the owner thread: the window's options and
    /// its handler. The factory is application code: its panic is contained
    /// here (logged, its payload discarded) and the open fails with what it
    /// said, so a loop draining requests carries on.
    pub(crate) fn build_on_owner(
        self,
    ) -> Result<(WindowOptions, Rc<dyn WindowHandler>), OpenWindowError> {
        let Self { options, handler } = self;
        match flui_foundation::panic::catch(handler) {
            Ok(handler) => Ok((options, handler)),
            Err(failure) => {
                let message = format!(
                    "the window's handler factory panicked: {}",
                    failure.text().unwrap_or("non-string panic payload")
                );
                panic_boundary::contain_owner_callback(|| tracing::error!("{message}"));
                drop(failure);
                Err(OpenWindowError::Backend { message })
            }
        }
    }
}

impl fmt::Debug for MainWindowReceipt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MainWindowReceipt")
            .field("options", &self.options)
            .finish_non_exhaustive()
    }
}

/// Cross-thread request capability. `Clone + Send + Sync`. Enqueue-and-wake
/// with bounded backpressure; never blocks the sender. The one closure it
/// carries is a window's handler factory (ADR-0254 §4), run once on the
/// owner; every other request is a closed vocabulary (ADR-0037 §3).
#[derive(Clone)]
pub struct PlatformProxy {
    transport: Arc<dyn ProxyTransport>,
}

impl fmt::Debug for PlatformProxy {
    // Manual impl: `transport` is `Arc<dyn ProxyTransport>`, and trait
    // objects carry no blanket `Debug` impl.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlatformProxy")
            .field("is_owner_thread", &self.is_owner_thread())
            .finish_non_exhaustive()
    }
}

impl PlatformProxy {
    pub(crate) fn new(transport: Arc<dyn ProxyTransport>) -> Self {
        Self { transport }
    }

    /// Request a coalesced owner turn without requiring a window.
    /// # Errors
    /// Returns a closed/unsupported transport or native wake-posting failure.
    pub fn wake(&self) -> Result<(), ProxySendError<()>> {
        self.transport.wake()
    }

    /// Enqueues a window-open request. Never blocks — on any thread,
    /// including the owner (the blocking hazard lives in
    /// [`PendingWindow::wait`], which is where it is refused). In its next
    /// turn the owner runs the request's handler factory, once, and opens
    /// the window, which it keeps until the window closes; the
    /// [`PendingWindow`] gets its identity, or why it did not open. Requests
    /// open in the order they were made. Fails fast with the rejected request
    /// returned so the producer can retry without rebuilding it; a full
    /// queue refuses it with [`ProxySendError::Full`], which names its capacity.
    ///
    /// # Errors
    /// See [`ProxySendError`].
    #[expect(
        clippy::result_large_err,
        reason = "the rejection hands the caller's request back for a retry; a window open is not a hot path"
    )]
    pub fn open_window(
        &self,
        request: MainWindowReceipt,
    ) -> Result<PendingWindow, ProxySendError<MainWindowReceipt>> {
        self.transport.open_window(request)
    }

    /// Coalesced quit signal, independent of window-command queue capacity.
    /// Immediately fences new wake/window admission. A failed native post may
    /// be retried; admission remains fenced until the owner stops.
    ///
    /// # Errors
    /// `OwnerGone` after shutdown, or `WakeFailed` when physical notification
    /// fails.
    pub fn request_quit(&self) -> Result<(), ProxySendError<()>> {
        self.transport.request_quit()
    }

    /// Ask the owner to ask the application handler's exit policy again: what
    /// a keep-alive service ending on a worker thread asks, since a veto the
    /// policy gave while the service held the application is stale once it
    /// lets go (see [`Platform::request_exit_policy_reevaluation`]). From
    /// another thread the owner asks in its next turn, and a burst costs one
    /// turn; on the owner the platform is asked at once.
    ///
    /// # Errors
    /// `OwnerGone` once the owner stopped, `Unsupported` on a backend whose
    /// owner asks no exit policy for other threads, `WakeFailed` when the
    /// turn could not be posted (the request stays owed).
    pub fn request_exit_policy_reevaluation(&self) -> Result<(), ProxySendError<()>> {
        self.transport.request_exit_policy_reevaluation()
    }

    /// True iff the calling thread is the event-loop owner. Diagnostic
    /// only — correctness never depends on it (the types carry the
    /// guarantee).
    #[must_use]
    pub fn is_owner_thread(&self) -> bool {
        self.transport.owner_thread() == std::thread::current().id()
    }
}

assert_impl_all!(PlatformProxy: Clone, Send, Sync);

/// Failure to enqueue a cross-thread request through [`PlatformProxy`].
///
/// Exhaustive: a deliberately closed cross-thread vocabulary (ADR-0027 §4,
/// ADR-0037 §3) — `Unsupported` completes it (ADR-0039 §3
/// revision). Support is operation-specific; absent window creation does not
/// imply absent wake or quit transport.
#[derive(Debug, thiserror::Error)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a deliberately closed cross-thread vocabulary (ADR-0027 §4, ADR-0037 §3)"
)]
pub enum ProxySendError<T: fmt::Debug> {
    /// Native wake submission failed while admitting this request.
    #[error("native owner wake failed: {source}")]
    WakeFailed {
        /// The request whose wake could not be submitted.
        rejected: T,
        /// The backend's posting failure.
        #[source]
        source: PlatformError,
    },
    /// The owner lane is at capacity.
    #[error("platform owner lane is full (capacity {capacity})")]
    Full {
        /// The lane's fixed capacity.
        capacity: usize,
        /// The value that could not be enqueued.
        rejected: T,
    },
    /// The event-loop owner is gone: a lane existed and its loop has since
    /// died. Strictly transient-loop-death, never "no lane at all" — see
    /// [`Unsupported`](Self::Unsupported) for that case.
    #[error("event-loop owner is gone")]
    OwnerGone {
        /// The value that could not be delivered.
        rejected: T,
    },
    /// This owner cannot take the request from another thread at all — not
    /// "the queue is full", not "the loop died", but "not implemented here".
    /// **Permanent**: do not retry. Every host takes wakes, quits and window
    /// opens; only an owner the headless deferred-open test mode drives
    /// refuses a window open. Treat it as a standing capability signal, the
    /// same way a missing OS feature would be reported, not a request to back
    /// off and try again.
    #[error("cross-thread platform requests are unsupported on this backend")]
    Unsupported {
        /// The value that could not be enqueued or delivered.
        rejected: T,
    },
}

// ============================================================================
// PendingWindow
// ============================================================================

/// A window a deferred open built (ADR-0254 §4): its identity and the owner
/// that built it, which any thread may hold, while the window itself stays on
/// the owner thread and is reached through [`OwnerPlatform::opened_window`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct OpenedWindow {
    owner_id: std::num::NonZeroU64,
    id: WindowId,
}

impl OpenedWindow {
    /// The opened window's owner-scoped identity.
    pub(crate) const fn new(owner_id: std::num::NonZeroU64, id: WindowId) -> Self {
        Self { owner_id, id }
    }

    pub(crate) const fn owner_id(&self) -> std::num::NonZeroU64 {
        self.owner_id
    }

    /// The window's identity.
    #[must_use]
    pub const fn id(&self) -> WindowId {
        self.id
    }
}

impl fmt::Debug for OpenedWindow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenedWindow")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

assert_impl_all!(OpenedWindow: Send, Sync);

/// A deferred window-open request in flight on the owner lane.
///
/// Dropping a `PendingWindow` disclaims the request: the owner skips
/// creation (if it has not started) or unwinds the created window (if
/// delivery already landed) — see `flui-foundation`'s `ClaimSlot` module
/// docs for the full state machine this wraps.
#[must_use = "dropping a PendingWindow disclaims the request; the owner \
              skips or unwinds the window"]
pub struct PendingWindow {
    handle: ClaimHandle<Result<OpenedWindow, OpenWindowError>>,
    owner_thread: ThreadId,
}

impl fmt::Debug for PendingWindow {
    // Manual impl: the wrapped `ClaimHandle` carries a wake callback with
    // no blanket `Debug` impl.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PendingWindow").finish_non_exhaustive()
    }
}

impl PendingWindow {
    pub(crate) fn new(
        handle: ClaimHandle<Result<OpenedWindow, OpenWindowError>>,
        owner_thread: ThreadId,
    ) -> Self {
        Self {
            handle,
            owner_thread,
        }
    }

    /// Blocking wait — worker threads only — for the identity of the opened
    /// window; the window itself stays on the owner (ADR-0254 §4). On the
    /// owner thread this
    /// returns [`WaitError::WouldBlockOwner`] instead of deadlocking on the
    /// lane the caller itself drains.
    ///
    /// # Errors
    /// See [`WaitError`]. Notably [`WaitError::AlreadyClaimed`] if an
    /// earlier [`try_take`](Self::try_take) on this same `PendingWindow`
    /// already claimed the result — `try_take` takes `&mut self`, so
    /// nothing stops a caller from following a successful `try_take` with a
    /// `wait` on the same handle; there is nothing left to wait for.
    pub fn wait(self) -> Result<WindowId, WaitError> {
        if self.owner_thread == std::thread::current().id() {
            return Err(WaitError::WouldBlockOwner(self));
        }
        match self.handle.wait() {
            ClaimOutcome::Delivered(result) => {
                result.map(|opened| opened.id()).map_err(WaitError::Open)
            }
            ClaimOutcome::AlreadyClaimed => Err(WaitError::AlreadyClaimed),
            ClaimOutcome::OwnerGone => Err(WaitError::Open(OpenWindowError::OwnerGone {
                rejected: None,
            })),
        }
    }

    /// Non-blocking poll; safe on any thread. `None` while the owner has not
    /// answered, and again once an earlier poll took the answer; an owner
    /// that stopped before answering answers [`OpenWindowError::OwnerGone`].
    #[must_use = "discarding Some(_) strands whatever the owner delivered \
                  (a live window, or the typed error explaining why not)"]
    pub fn try_take(&mut self) -> Option<Result<OpenedWindow, OpenWindowError>> {
        match self.handle.try_claim()? {
            ClaimOutcome::Delivered(result) => Some(result),
            ClaimOutcome::OwnerGone => Some(Err(OpenWindowError::OwnerGone { rejected: None })),
            ClaimOutcome::AlreadyClaimed => None,
        }
    }
}

impl std::future::Future for PendingWindow {
    type Output = Result<OpenedWindow, OpenWindowError>;

    /// Non-blocking poll — safe on any thread, including the owner (unlike
    /// [`wait`](Self::wait), which refuses there because it would block on
    /// the very lane the owner itself drains). Intended usage: poll from
    /// `Idle` (or drive this future via the framework's async driver);
    /// never from inside a pipeline hot path (build/layout/paint/
    /// composite) — the same fence every other owner-thread capability in
    /// this crate observes.
    ///
    /// Resolves on delivery, on owner disconnection
    /// ([`OpenWindowError::OwnerGone`], woken by the underlying
    /// `flui-foundation` `ClaimSlot`'s `Drop`), or immediately if this
    /// `PendingWindow` was already resolved by an earlier
    /// [`try_take`](Self::try_take) call
    /// ([`OpenWindowError::AlreadyClaimed`] — a typed caller-sequencing
    /// fact, not a fabricated backend failure: there is nothing left to
    /// hand back, and this is not the backend's fault).
    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        ctx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        match std::future::Future::poll(std::pin::Pin::new(&mut self.handle), ctx) {
            std::task::Poll::Ready(ClaimOutcome::Delivered(result)) => {
                std::task::Poll::Ready(result)
            }
            std::task::Poll::Ready(ClaimOutcome::OwnerGone) => {
                std::task::Poll::Ready(Err(OpenWindowError::OwnerGone { rejected: None }))
            }
            std::task::Poll::Ready(ClaimOutcome::AlreadyClaimed) => {
                std::task::Poll::Ready(Err(OpenWindowError::AlreadyClaimed))
            }
            std::task::Poll::Pending => std::task::Poll::Pending,
        }
    }
}

assert_impl_all!(PendingWindow: Send);

/// Failure to wait on a [`PendingWindow`].
///
/// `#[non_exhaustive]`: growth pressure via the `#[from] OpenWindowError`
/// arm and possible future wait modes.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum WaitError {
    /// Waiting on the owner thread would deadlock the lane it drains. The
    /// handle is returned so the caller can still poll with `try_take`.
    #[error(
        "waiting on the owner thread would deadlock the lane it drains; poll with try_take instead"
    )]
    WouldBlockOwner(PendingWindow),
    /// The request itself failed.
    #[error(transparent)]
    Open(#[from] OpenWindowError),
    /// An earlier `try_take` on this same `PendingWindow` already claimed
    /// the result — there is nothing left for `wait` to return. Not a
    /// slot-invariant violation, just a caller-sequencing fact: `try_take`
    /// takes `&mut self`, so nothing stops a caller from following a
    /// successful poll with a `wait` call on the same handle.
    #[error("the pending window was already claimed by an earlier try_take call")]
    AlreadyClaimed,
}

// ============================================================================
// pub(crate) seams
// ============================================================================

/// Backend-specific window-open dispatch behind [`OwnerPlatform`], kept
/// `pub(crate)` alongside [`OwnerPlatform`]'s own private fields.
pub(crate) trait OwnerHooks {
    /// Installs the loop's owner-turn callback, or drops it, contained, when
    /// the loop no longer accepts owner work: see [`OwnerPlatform::on_wake`].
    fn on_wake(&self, callback: Box<dyn FnMut()>);

    /// Creates or enqueues a window from the owner thread. Backends with an
    /// owner lane may enqueue when called outside `on_ready`; every
    /// other backend creates directly and always returns `Ready`.
    fn open_owner_window(
        &self,
        options: WindowOptions,
        handler: Rc<dyn WindowHandler>,
    ) -> Result<WindowOpen, OpenWindowError>;

    /// Resolves a window opened asynchronously on this owner while it remains
    /// open.
    fn opened_window(&self, opened: &OpenedWindow) -> Option<Rc<dyn HostWindow>>;

    /// The cross-thread transport backing [`PlatformProxy`]. Operation support
    /// is independent: a signal-only transport need not support window creation.
    fn transport(&self) -> Arc<dyn ProxyTransport>;
}

/// Direct-creation [`OwnerHooks`]: every `open_owner_window` call on the
/// owner creates synchronously via the wrapped [`Platform`] and is always
/// `Ready`. [`Platform::open_window`] itself returns the typed
/// [`OpenWindowError`] taxonomy, so its failure passes through unmapped. A
/// window another thread asks for ([`PlatformProxy::open_window`]) opens
/// through the same platform in the owner's next turn.
pub(crate) struct DirectOwnerHooks {
    signal: Arc<OwnerSignal>,
    /// The loop's owner-turn slot, held weakly so `OwnerHooks` never extends
    /// the slot's life past the loop's teardown.
    turn: std::rc::Weak<OwnerTurnSlot>,
    platform: Rc<dyn Platform>,
}

impl DirectOwnerHooks {
    /// Captures the calling thread as the permanent owner — call this from
    /// the backend's `on_ready` (or wherever it mints its `OwnerPlatform`),
    /// on the owner thread, which keeps the windows other threads open.
    /// `turn` is the slot the loop drives its turns over.
    pub(crate) fn with_signal(
        platform: Rc<dyn Platform>,
        signal: Arc<OwnerSignal>,
        turn: &Rc<OwnerTurnSlot>,
        immediate_exit: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        signal.open_windows_through_in(turn, &platform, immediate_exit);
        Self {
            signal,
            turn: Rc::downgrade(turn),
            platform,
        }
    }
}

impl OwnerHooks for DirectOwnerHooks {
    fn on_wake(&self, callback: Box<dyn FnMut()>) {
        // The loop dropped its turn slot as it ended: no turn comes.
        let Some(turn) = self.turn.upgrade() else {
            panic_boundary::contain_owner_callback(|| drop(callback));
            return;
        };
        self.signal.register_in(&turn, callback);
    }

    fn open_owner_window(
        &self,
        options: WindowOptions,
        handler: Rc<dyn WindowHandler>,
    ) -> Result<WindowOpen, OpenWindowError> {
        if !self.signal.accepting() {
            panic_boundary::contain_owner_callback(|| drop(handler));
            return Err(OpenWindowError::OwnerGone {
                rejected: Some(Box::new(options)),
            });
        }
        self.platform
            .open_window(options, handler)
            .map(WindowOpen::Ready)
    }

    fn opened_window(&self, opened: &OpenedWindow) -> Option<Rc<dyn HostWindow>> {
        self.turn.upgrade()?.opened_window(opened)
    }

    fn transport(&self) -> Arc<dyn ProxyTransport> {
        Arc::new(SignalTransport::new(&self.signal))
    }
}

/// Cross-thread transport behind [`PlatformProxy`]: signals, quit and window
/// opens, each answered in an owner turn.
pub(crate) trait ProxyTransport: Send + Sync {
    fn wake(&self) -> Result<(), ProxySendError<()>> {
        Err(ProxySendError::Unsupported { rejected: () })
    }

    /// Enqueues a window-open request from a worker thread.
    #[expect(
        clippy::result_large_err,
        reason = "the rejection hands the caller's request back for a retry; a window open is not a hot path"
    )]
    fn open_window(
        &self,
        request: MainWindowReceipt,
    ) -> Result<PendingWindow, ProxySendError<MainWindowReceipt>>;

    /// Requests application quit — coalesced, non-starvable.
    ///
    /// # Errors
    /// See [`ProxySendError`]. [`ProxySendError::Unsupported`] on a
    /// lane-less backend is **permanent** — not a transient condition.
    fn request_quit(&self) -> Result<(), ProxySendError<()>>;

    /// Asks the owner to ask the exit policy again — coalesced.
    fn request_exit_policy_reevaluation(&self) -> Result<(), ProxySendError<()>>;

    /// The thread identity of the event-loop owner (diagnostic only).
    fn owner_thread(&self) -> ThreadId;
}
