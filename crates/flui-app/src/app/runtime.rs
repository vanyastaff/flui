//! `AppRuntime` — the loop-scoped composition root.
//!
//! Owns the installed logical/native host bridge, platform-loop capabilities,
//! application services and host fonts. The runtime's `OwnerHost` owns logical
//! membership, ordered delivery and checkout; runner entry points route native
//! callbacks through the installed host. Active callbacks retain that host
//! independently of replacement in the thread-local slot.
//!
//! [`SharedEngineServices`] supplies the shared font collection and its host
//! feed. System preferences belong to the installed host's observation source
//! (ADR-0172); semantics collection belongs to each presentation.

mod application_scope;
mod fallback_rescan;

use std::sync::atomic::Ordering;

use rustc_hash::FxHashSet;
use std::borrow::Cow;
use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Receiver;

use flui_foundation::sync::CrossThreadMutex;
use flui_native::OwnerPlatform;
use flui_painting::{FallbackOrder, FontCollection, HostFaceCache, HostFontFeed};
use flui_platform::{PlatformWindow, RedrawRequester};

#[cfg(not(target_arch = "wasm32"))]
use super::lifecycle::{
    PreparedService, ServiceAdmission, ServiceDefinition, ServiceLaunch, ServiceShutdownReport,
    ServiceStartError,
};
use super::runner::{FontRegistrationError, InstalledHost};
pub(crate) use application_scope::ApplicationScope;
// Read by the owner-dispatch tests, which are not built for Android or the web.
#[cfg(all(test, not(target_os = "android"), not(target_arch = "wasm32")))]
pub(super) use fallback_rescan::Request as FallbackRequest;
use fallback_rescan::{AskHost, FallbackRescan, Request};
#[cfg(not(target_arch = "wasm32"))]
use flui_runtime::execution::SpawnError;
use flui_runtime::execution::{ExecutionServices, HostExecutors};

/// Host font services, resolved **once** per owner thread in
/// [`SharedEngineServices::resolve`] — never re-resolved on every access, and
/// never reached ambiently from inside `UiRuntime`.
///
/// Owns the app's one [`FontCollection`] (ADR-0416 §2), which every UI runtime builds its own
/// `TextContext` from. The collection holds the bundled faces from the
/// start; the host's are added off the owner thread by the feed it was
/// built with ([`FontCollection::with_host_feed`], ADR-0416 §7), so text
/// measures, paints and places its carets in the host's faces wherever the
/// bundled ones lack a family once that feed lands. "Per owner thread" is per app while
/// ADR-0091 fixes one owner thread per process. Semantics state belongs
/// to each presentation's `SemanticsHost`; scheduling belongs to each UI runtime
/// (see `flui_runtime`'s `RuntimeServices::construct`). System settings belong
/// to the installed host's `SystemPreferences` source (ADR-0172), independently
/// of the semantics tree's collection and platform delivery.
pub(crate) struct SharedEngineServices {
    /// The app's font collection, fed from one host scan. Every UI runtime
    /// built on this thread gets a clone (`UiRuntime::try_new`'s `fonts`) and owns
    /// a `TextContext` over it, so a face registered here reaches every
    /// UI runtime, and the host's faces are read once per app, not per UI runtime.
    /// A development restart replaces it with a fresh one
    /// ([`AppRuntime::renew_font_collection`]), whose registrations are the
    /// later application's alone.
    pub(super) fonts: RefCell<FontCollection>,
    /// The host's faces as the feed delivered them, which a fresh collection
    /// is built from without scanning the host again.
    #[cfg_attr(
        // The tests that use it are not built for iOS either.
        any(
            target_os = "ios",
            all(any(target_os = "android", target_arch = "wasm32"), not(test))
        ),
        expect(
            dead_code,
            reason = "a development restart runs on the desktop loop alone"
        )
    )]
    host_faces: HostFaceCache,
    /// The feed that adds the host's faces to `fonts`, until
    /// [`AppRuntime::resolved_services`] launches it.
    host_feed: Cell<Option<HostFontFeed>>,
    /// Where the app asks for the fallback order of a new locale
    /// (ADR-0271 §4).
    fallback: FallbackRescan,
    /// The requests the feed's thread serves once it has run, launched with
    /// the feed.
    fallback_requests: Cell<Option<Receiver<Request>>>,
    /// The host's fallback query, asked by the feed and by every rescan.
    ask_host: AskHost,
}

impl SharedEngineServices {
    /// Resolves the process-level services that survive a scheduler that is
    /// no longer process-global. Called once per owner thread
    /// (`ensure_services`'s `OnceCell::get_or_init`), the same steal-proof,
    /// idempotent guarantee the retired `AppBinding::instance()`'s
    /// thread-local initializer gave.
    fn resolve() -> Self {
        // Reached only through `AppRuntime::ensure_services()` and
        // `AppRuntime::font_collection()`, just before the first ui_runtime is
        // built. The collection holds the bundled faces now; the host scan
        // and the feed run later, off the owner thread
        // (`AppRuntime::resolved_services` launches them), and the faces they
        // add are announced like a registration's: the collection's
        // generation rises once, and every ui_runtime lays out again the text it
        // measured before. The feed drops the scan once it has fed the
        // collection; the faces it found stay in `host_faces`, which these
        // services own, for a restart's fresh collection. The feed asks
        // the host which faces it falls back on, on its own thread, and puts
        // that answer ahead of FLUI's tables (ADR-0271).
        // The thread the feed runs on keeps the fallback order it hands
        // on, and asks the host again when the app's locale changes.
        let ask_host: AskHost = Arc::new(flui_native::fonts::system_fallback);
        let (fonts, feed) = FontCollection::with_host_feed();
        // A browser hands out no files of its faces, and draws with them.
        #[cfg(target_arch = "wasm32")]
        fonts.set_host_glyphs(Arc::new(flui_native::fonts::BrowserGlyphs::new()));
        let feed = feed.with_system_fallback({
            let ask = Arc::clone(&ask_host);
            move |locale: &str| ask(locale)
        });
        let (fallback, requests) = FallbackRescan::new();
        let host_faces = feed.cache();

        Self {
            fonts: RefCell::new(fonts),
            host_faces,
            host_feed: Cell::new(Some(feed)),
            fallback,
            fallback_requests: Cell::new(Some(requests)),
            ask_host,
        }
    }
}

/// What identifies a registered font's bytes: a hash of them and their
/// length.
type FontDigest = (u64, usize);

/// The fonts [`AppRuntime::register_font`] accepted on this thread.
#[derive(Default)]
struct FontRegistrations {
    /// Every accepted font, by digest, so the same bytes are never added
    /// twice.
    digests: FxHashSet<FontDigest>,
    /// Fonts accepted before this thread resolved its services, registered
    /// on the collection when it is built. On a thread that never builds a
    /// UI runtime they stay here, and no collection gains them.
    pending: Vec<Cow<'static, [u8]>>,
}

fn font_digest(font_bytes: &[u8]) -> FontDigest {
    use std::hash::{Hash, Hasher};

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    font_bytes.hash(&mut hasher);
    (hasher.finish(), font_bytes.len())
}

// ============================================================================
// Multi-ui_runtime hosting
// ============================================================================

/// Governs when the platform loop should exit once every hosted UI runtime's
/// window has closed — the embedder-facing policy knob for the "new
/// independent desktop window ⇒ new UI runtime" production policy (ADR-0027).
///
/// Consulted through `AppRuntime::should_exit`, which drains any deferred
/// UI runtime-map mutation FIRST (the drain-before-decide rule): a
/// queued "open another window" install — e.g. a splash screen's dispose
/// callback requesting the main window — is applied before the
/// empty-registry check, so it vetoes exit instead of racing it. Without
/// that ordering, a splash-close and a main-window-open landing in the same
/// idle tick could observe "no UI runtimes installed" and exit before the queued
/// install ever lands.
///
/// `#[non_exhaustive]`: a future variant (e.g. "never exit automatically;
/// the embedder calls `quit()` itself") must not be a breaking change for a
/// caller that already matches exhaustively — the same precedent
/// `AttachError` set (`binding.rs`).
///
/// **Live-wired**: `AppConfig::
/// exit_policy` carries this to `run_desktop`'s bootstrap, which routes the
/// application handler's exit policy to it (`install_exit_policy_hook` in
/// `runner/host.rs`). The native hosts' close handling and the
/// headless backend's window `WindowCommand::Close` and `simulate_close()`
/// both ask that handler (`flui_native::AppHandler::exit_policy`) instead of
/// deciding from their own native window count alone; see
/// `closing_the_last_window_reentrantly_from_inside_a_dispatch_still_exits`
/// (`owner_dispatch/tests.rs`), which closes the last window through the
/// real platform. Android, the web and iOS never ask the exit policy, and
/// their bootstraps route none — stated, not silently assumed.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExitPolicy {
    /// Exit once every hosted UI runtime has closed and none is queued to open.
    /// The default policy.
    #[default]
    OnLastWindowClosed,
    /// Remain alive without windows until explicitly asked to quit.
    ExplicitQuit,
}

/// Cross-thread wake capability for the platform event loop.
///
/// Setting `needs_redraw` and poking a live window are two independent
/// effects `AppRuntime::wake_frame` used to perform directly against its own
/// fields; this handle exists so the SAME two effects can be captured into a
/// `Send + Sync` closure — the scheduler's `on_frame_scheduled` hook and the
/// async-driver's task waker each fire from possibly-any thread (an executor
/// thread completing an image-decode future, for instance), never
/// necessarily the owner thread that hosts `AppRuntime`'s thread-local slot.
/// A hook that re-resolved `APP_RUNTIME` at fire time would, on a non-owner
/// thread, either find no runtime at all or (worse, on a future multi-runtime
/// host) find the WRONG one — this handle's `Arc` clones sidestep thread-local
/// resolution entirely, so firing it only ever touches shared, thread-safe
/// state and always reaches the intended owner.
///
/// The window itself is the owner thread's (ADR-0254 §5): what this handle
/// pokes is the window's redraw requester.
/// Immutable Copy-on-Write snapshot of registered redraw requesters so
/// `FrameWakeHandle::wake_frame` takes one `Arc::clone` with zero heap
/// allocations on every frame wake.
type RedrawSnapshot = Arc<[(flui_platform::WindowId, Arc<dyn RedrawRequester>)]>;

type RedrawRequesters = Arc<CrossThreadMutex<RedrawSnapshot>>;

/// Window and requester handles displaced or removed from [`RedrawRegistry`],
/// returned so callers drop them only after releasing `APP_RUNTIME` and mutex
/// borrows (ADR-0287).
#[must_use = "drop released redraw handles only after releasing TLS borrows"]
#[derive(Default)]
pub(super) struct ReleasedRedraw {
    windows: Vec<Rc<dyn PlatformWindow>>,
    requesters: Vec<RedrawSnapshot>,
}

impl ReleasedRedraw {
    /// Only the desktop host's delivery tests read this.
    #[cfg(all(
        test,
        not(target_os = "android"),
        not(target_os = "ios"),
        not(target_arch = "wasm32")
    ))]
    pub(super) fn has_window(&self) -> bool {
        !self.windows.is_empty()
    }
}

/// Owner-thread windows and their cross-thread redraw requesters registered for
/// loop-level wakes (`AppRuntime::frame_wake_callback`), kept in sync under one
/// owner keyed by `WindowId`.
struct RedrawRegistry {
    windows: Rc<RefCell<Vec<Rc<dyn PlatformWindow>>>>,
    requesters: RedrawRequesters,
}

impl Default for RedrawRegistry {
    fn default() -> Self {
        Self {
            windows: Rc::default(),
            requesters: Arc::new(CrossThreadMutex::new(Arc::from([]))),
        }
    }
}

impl RedrawRegistry {
    fn upsert(&self, window: Rc<dyn PlatformWindow>) -> ReleasedRedraw {
        let id = window.id();
        let requester = window.redraw_requester();
        let mut released = ReleasedRedraw::default();
        {
            let mut slot = self.requesters.lock();
            let mut next: Vec<_> = slot.iter().cloned().collect();
            if let Some(existing) = next.iter_mut().find(|(existing_id, _)| *existing_id == id) {
                existing.1 = requester;
            } else {
                next.push((id, requester));
            }
            let previous = std::mem::replace(&mut *slot, Arc::from(next));
            released.requesters.push(previous);
        }
        {
            let mut windows = self.windows.borrow_mut();
            if let Some(slot) = windows.iter_mut().find(|existing| existing.id() == id) {
                released.windows.push(std::mem::replace(slot, window));
            } else {
                windows.push(window);
            }
        }
        released
    }

    fn remove(&self, id: flui_platform::WindowId) -> ReleasedRedraw {
        let mut released = ReleasedRedraw::default();
        {
            let mut slot = self.requesters.lock();
            if let Some(index) = slot.iter().position(|(existing_id, _)| *existing_id == id) {
                let mut next: Vec<_> = slot.iter().cloned().collect();
                next.remove(index);
                let previous = std::mem::replace(&mut *slot, Arc::from(next));
                released.requesters.push(previous);
            }
        }
        {
            let mut windows = self.windows.borrow_mut();
            if let Some(index) = windows.iter().position(|window| window.id() == id) {
                released.windows.push(windows.remove(index));
            }
        }
        released
    }

    fn take_all(&self) -> ReleasedRedraw {
        let previous = std::mem::replace(&mut *self.requesters.lock(), Arc::from([]));
        let windows = std::mem::take(&mut *self.windows.borrow_mut());
        ReleasedRedraw {
            windows,
            requesters: vec![previous],
        }
    }

    #[cfg(test)]
    fn snapshot_windows(&self) -> Vec<Rc<dyn PlatformWindow>> {
        self.windows.borrow().iter().cloned().collect()
    }
}

#[derive(Clone)]
struct FrameWakeHandle {
    needs_redraw: Arc<AtomicBool>,
    redraw: RedrawRequesters,
}

impl FrameWakeHandle {
    fn wake_frame(&self) {
        self.needs_redraw.store(true, Ordering::Relaxed);
        let requesters = Arc::clone(&*self.redraw.lock());
        let mut first = flui_foundation::panic::FirstPanic::new();
        for (_, redraw) in requesters.iter() {
            first.contain(|| {
                redraw.request_redraw();
                tracing::trace!("wake_frame: platform window request_redraw sent");
            });
        }
        first.resume();
    }

    fn into_callback(self) -> Arc<dyn Fn() + Send + Sync> {
        Arc::new(move || self.wake_frame())
    }
}

/// Owner-loop quit notification progress; reset only when installing a new owner.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum QuitNotification {
    Active,
    Requested,
    Notifying,
    Notified,
}

/// The platform instance's data-transfer source and its nonce, handed to every
/// UI runtime the host builds so their drags name one platform instance.
#[derive(Clone)]
pub(crate) struct PlatformDataTransfer {
    pub(crate) source: Rc<dyn flui_platform::transfer::DragTransport>,
    pub(crate) nonce: flui_platform::transfer::drag::ProcessNonce,
}

/// The host's byte store for a run, and who reaches it.
pub(super) enum HostStore {
    /// The application's own: the host's and its widgets'.
    Shared(flui_native::storage::DataStore),
    /// The engine's alone, for the compiled code of its pipelines; widgets hear why they have none.
    Engine(flui_native::storage::DataStore, flui_platform::Unsupported),
    None(flui_platform::Unsupported),
}

/// The loop-scoped composition root: installed host, platform event-loop
/// capabilities and the once-resolved [`SharedEngineServices`].
///
/// Holds loop-scoped platform capabilities and services plus the current
/// installed host. OwnerHost owns runtime membership, delivery and checkout;
/// active callbacks retain their installed host independently of this TLS slot.
/// Runtime replacement preserves the platform loop and its services.
pub(crate) struct AppRuntime {
    /// Secondary-window opens and installations between owner turns. Each
    /// caller clones the `Rc` out of a shared borrow and releases the borrow,
    /// so the polls, installers and replies the queue's drain runs find this
    /// cell free. Never replaced: the quit notification and a development
    /// restart cancel its entries (`cancel_pending_secondary_windows`).
    /// Declared first, so entries left at thread exit drop before the
    /// installed host and the owner platform that made their windows.
    #[cfg(all(
        not(target_os = "android"),
        not(target_os = "ios"),
        not(target_arch = "wasm32")
    ))]
    pub(super) secondary_windows: Rc<super::runner::SecondaryWindowQueue>,
    /// One strong logical/native owner, retained by active callback completion.
    pub(super) installed_host: InstalledHost,
    pub(super) owner_turn_wake: Option<Rc<dyn Fn() -> bool>>,
    /// The pace of the turns of runtimes that run no frames (ADR-0507).
    pub(super) background_pace: super::runner::BackgroundPace,
    /// The next turn that destroys what left the trees (ADR-0541 §3).
    pub(super) freeing_turn: super::runner::FreeingTurn,
    /// How much of what left the trees each runtime built here destroys at a
    /// time (ADR-0541 §3).
    pub(super) free_budget: std::cell::Cell<flui_runtime::ui_runtime::FreeBudget>,
    /// The commands application code queued for its windows; applied at the
    /// start of each owner turn.
    pub(super) window_commands: Rc<super::window_control::WindowCommandQueues>,
    /// The windows the runner presents, as the host handed them out, for the
    /// escape hatch (`flui_app::native::with_window`): the window a command
    /// queue reaches is found here by allocation, never by a numeric id the
    /// operating system may reuse.
    #[cfg(feature = "native")]
    pub(super) native_windows: std::cell::RefCell<Vec<std::rc::Weak<dyn flui_native::HostWindow>>>,
    /// The `AndroidApp` the `android_main` that `#[flui::main]` writes was
    /// handed, kept until `Application::run` on the same thread takes it: the
    /// system starts an Android application with it, and nothing between that
    /// entry and the run carries it.
    #[cfg(target_os = "android")]
    pub(crate) android_entry: Option<android_activity::AndroidApp>,
    /// What the entry function `#[flui::main]` marks declares it opens, read
    /// from its crate's `[package.metadata.flui.declares]` and recorded while
    /// that function runs, for an application that set no
    /// `Application::declares`.
    pub(super) entry_declarations: Option<flui_view::navigation::OpenDeclarations>,
    /// The development hand-over a restart runs the application's entry with
    /// (ADR-0393 §4 step 2): open only while that entry runs.
    #[cfg(all(
        not(target_os = "android"),
        not(target_os = "ios"),
        not(target_arch = "wasm32")
    ))]
    pub(super) hand_over: crate::app::hot_reload::EntrySlot,
    /// The URL scheme registration an unpackaged Windows run makes once its
    /// main window shows its first frame, taken by that frame.
    #[cfg(windows)]
    pub(super) pending_registration: Option<super::runner::PendingRegistration>,
    /// The session end the host is answering: the query's request every
    /// presentation's subscribers hold their blocks on, and the windows that
    /// refused it, kept until the session end is cancelled or happens.
    pub(super) session_end: Rc<flui_runtime::owner_turn::SessionEnd>,
    /// What a phone's session end left unstored holds the process in the
    /// background until a thread of its own has stored it or its window
    /// passed: set by that thread when it ends, however it ends, and
    /// released to the platform on the owner's next turn. A later session
    /// end replaces it, so an earlier trip's writes never release a later
    /// trip's hold.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) background_writes: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// Whether this thread hosts a loop: set when the first UI runtime is
    /// installed and cleared at teardown. `APP_RUNTIME` is thread-local, so the
    /// thread that hosts the loop is always the thread reading this; see
    /// [`Self::loop_thread`].
    pub(super) hosts_loop: bool,
    /// The loop-scoped owner-thread platform capability (ADR-0039 §6).
    /// Deliberately *not* cleared by UI runtime teardown — the loop may host
    /// another UI runtime before it exits (hot-restart does exactly this).
    pub(super) owner_platform: Option<std::rc::Rc<OwnerPlatform>>,
    pub(super) owner_install_generation: u64,
    /// Where the bootstrap of each run on this thread sets the routes its
    /// application handler owns, innermost last. The routes live in the
    /// handler; a run whose handler is gone leaves a dead entry the next
    /// lookup prunes.
    pub(crate) run_routes: Vec<std::rc::Weak<std::cell::RefCell<super::runner::AppRoutes>>>,
    #[cfg(all(
        not(target_os = "android"),
        not(target_os = "ios"),
        not(target_arch = "wasm32")
    ))]
    pub(super) quit_notification: QuitNotification,
    #[cfg(all(not(target_os = "android"), not(target_os = "ios")))]
    pub(super) loop_identity: Arc<()>,
    /// What the loop built from the running application (ADR-0393 §4), which
    /// a development restart drops and builds again. Declared before the
    /// raster host, the engine services and the execution pools, so a
    /// teardown that leaves it installed drops it while they still live.
    pub(super) application: ApplicationScope,
    /// What this desktop loop keeps for every application it composes, its
    /// development reload among it, across a restart; `None` until the loop
    /// starts and after its exit.
    #[cfg(all(
        not(target_os = "android"),
        not(target_os = "ios"),
        not(target_arch = "wasm32")
    ))]
    pub(super) desktop_loop: Option<crate::app::runner::main_window::DesktopLoop>,
    /// Where this loop's windows get their renderers.
    pub(super) raster_host: super::runner::raster_host::SharedRasterHost,
    #[cfg(target_os = "ios")]
    pub(super) ios_controller: Option<super::runner::ios::IOSController>,
    #[cfg(target_os = "ios")]
    pub(super) ios_running: bool,
    /// The development agents this loop attached, the application's and the
    /// driver agent (ADR-0288 §7): every window the loop installs is handed to
    /// them, whatever configuration the application opened it with. Ended with
    /// the loop.
    pub(super) loop_dev_agent: super::dev_agent::LoopAgents,
    /// The native journal of a debug build serving the driver agent (ADR-0288 §11), installed
    /// before the loop's platform and ended when no agent is served.
    #[cfg(native_journal)]
    pub(super) native_journal: Option<super::runner::native_journal::NativeJournal>,
    #[cfg(all(
        not(target_os = "android"),
        not(target_os = "ios"),
        not(target_arch = "wasm32")
    ))]
    pub(super) main_host_lifecycle: flui_scheduler::AppLifecycleState,
    /// Accepted loop-owned window requests, including currently polled/installing entries.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) pending_window_reservations: Arc<std::sync::atomic::AtomicUsize>,
    /// Process-level engine services. Deliberately **not** resolved in
    /// [`AppRuntime::new`] -- see [`AppRuntime::ensure_services`] for why.
    services: OnceCell<SharedEngineServices>,
    /// How the services' host font feed starts when they resolve.
    launch_host_feed: Cell<LaunchHostFeed>,
    /// The collection's generation the UI runtimes were last told of
    /// ([`Self::take_font_change`]).
    fonts_announced: Cell<u64>,
    /// The locale the fallback order should follow, accepted before
    /// `services` resolved; handed to them when they do.
    fallback_locale: RefCell<Option<String>>,
    /// How many preference reads have started, so a locale from a read that
    /// a later, re-entrant one overtook is not sent after the newer one.
    preference_reads: Cell<u64>,
    /// The loop-scoped background execution services: both
    /// background work-class lanes, their bounded admission, and the
    /// shutdown protocol. Built at UI runtime install
    /// ([`Self::ensure_execution`]) from either the host-injected
    /// [`HostExecutors`] stashed by [`Self::install_host_executors`] or the
    /// lazily-started default pools. Loop-scoped like `owner_platform`:
    /// hot-restart hosts a fresh UI runtime on the same loop and must not
    /// rebuild pools, so UI runtime teardown never touches this — only full
    /// loop-exit teardown shuts it down AND clears this slot
    /// ([`Self::shutdown_execution`]), so a later second loop on this same
    /// thread re-resolves fresh services instead of inheriting a dead
    /// instance.
    /// `Arc`ed so the lifecycle layer can hold the services
    /// weakly: a `TaskSpawner` that outlives this loop refuses with
    /// `SpawnError::ShuttingDown` when its upgrade fails, instead of
    /// keeping dead pools alive or reaching ambient state.
    execution: OnceCell<Arc<ExecutionServices>>,
    /// Host executors received from `AppConfig` before the first UI runtime
    /// install resolves `execution`. Taken by [`Self::ensure_execution`];
    /// ignored (with a warning) if execution services already exist.
    pending_host_executors: Option<HostExecutors>,
    /// Whether a redraw has been requested since the last
    /// `mark_rendered` — the loop-scoped half of the retired
    /// `AppBinding.needs_redraw` flag, re-homed here as part of `AppBinding`'s
    /// dissolution. Loop-scoped, not UI runtime-scoped: a hot-restart that tears
    /// down and reinstalls a UI runtime on this same thread must not lose a
    /// pending redraw request, and [`Self::frame_wake_callback`] hands a
    /// clone of this exact `Arc` to callbacks that may fire from any thread.
    needs_redraw: Arc<AtomicBool>,
    /// The open windows and cross-thread redraw requesters registered for
    /// loop-level wakes ([`Self::frame_wake_callback`]).
    redraw_registry: RedrawRegistry,
    /// The platform's clipboard capability, moved here from the retired
    /// `AppBinding` — a process/loop-scoped OS-session capability,
    /// vended to presentations rather than owned by one. `set_platform_clipboard`/
    /// `clear_platform_clipboard` are the install/teardown symmetry: without
    /// the clear half, a live platform resource (arboard on X11 owns a live
    /// X11 connection) would stay pinned behind this `Arc` past the event
    /// loop's exit. See [`Drop`]'s impl below for the last-resort third clear
    /// path. The slot holds the clipboard with the expiring entries owed a
    /// clear on it (ADR-0363), whose times are part of [`Self::turn_deadline`].
    platform_clipboard: crate::app::capability::ClipboardSlot,
    /// The platform's primary selection, installed and cleared with the
    /// clipboard; empty where the platform has none.
    platform_primary_selection: crate::app::capability::PrimarySelectionSlot,
    /// What the installed platform offers capability providers beyond the
    /// window (its Android Activity), installed and cleared with the
    /// clipboard; every registry this host builds reads it.
    host_bridge: flui_platform::capability::HostBridge,
    /// The platform instance's data-transfer source and the nonce that names
    /// this platform instance's drags (ADR-0211 §3), installed and cleared
    /// with the clipboard. Every UI runtime this host builds takes both.
    platform_data_transfer: RefCell<Option<PlatformDataTransfer>>,
    /// The run's execution services as the background capability reaches
    /// them, filled by [`Self::ensure_execution`].
    execution_slot: crate::app::capability::ExecutionSlot,
    /// The answers of servers the run keeps on the disk, filled by
    /// [`Self::install_kept_answers`].
    #[cfg(all(feature = "http", not(target_arch = "wasm32")))]
    kept_answers: crate::app::http_host::KeptAnswersSlot,
    /// The application's assets every UI runtime this host builds hands its
    /// widgets (ADR-0384): the process's package, or the APK's assets the
    /// Android run installs.
    pub(super) assets: crate::app::asset_host::AssetSlot,
    /// The loop's terminal failure (ADR-0258 §2): the first panic nothing is
    /// left to continue after, as text, held until the exit order has
    /// written what the application persisted and then resumed.
    pub(super) terminal: Option<Box<dyn std::any::Any + Send>>,
    /// What this host gives back on a memory-pressure notice: the receivers the
    /// run start installs, reclaimed by the owner's turn for the notice.
    pub(super) host_memory: Rc<super::host_memory::HostMemory>,
    /// Every window this runner opened, with the handler it was opened with
    /// (`runner::window_routes`).
    pub(super) window_routes: super::runner::window_routes::RouteBook,
    /// The clock this run reads time from: every deadline, backoff and frame time the loop and
    /// its UI runtimes measure. The system's in every runner; a headless run started with
    /// a `ManualClock` reads that one, so its test advances time instead of sleeping.
    pub(super) clock: flui_scheduler::ClockSource,
}

impl AppRuntime {
    /// The thread the dispatchers of this loop are minted for: the current
    /// one, when it hosts a loop.
    pub(super) fn loop_thread(&self) -> Option<std::thread::ThreadId> {
        self.hosts_loop.then(|| std::thread::current().id())
    }

    /// Construct the composition root: cheap, side-effect-free.
    /// Called as the `APP_RUNTIME` TLS slot's own initializer (`runner.rs`),
    /// so simply *touching* the thread-local -- for any reason, on any
    /// thread -- can never itself run singleton construction or full
    /// system-font enumeration. Real service resolution happens only when a
    /// UI runtime is built or installed -- [`Self::font_collection`] for
    /// `UiRuntime::try_new`, or the explicit [`Self::ensure_services`] call from
    /// `install_platform_ui_runtime` -- never from an incidental
    /// first touch such as `OwnerHostClearGuard::drop` unwinding through a
    /// virgin thread, and never from `install_owner_platform` either (every
    /// backend calls that before a UI runtime exists, and it needs none of
    /// these services).
    ///
    /// Not `const fn`: the wake/clipboard fields below need their own
    /// independent `Arc` allocations (three small ones), which the allocator
    /// makes non-const-evaluable. That is a cheap, ordinary heap allocation,
    /// not the singleton construction or system-font enumeration this
    /// function's side-effect-free contract is actually about — `services`
    /// (the `OnceCell`) staying unresolved is what that contract depends on,
    /// and this change does not touch it.
    pub(super) fn new() -> Self {
        Self {
            installed_host: InstalledHost::new(),
            clock: flui_scheduler::ClockSource::Platform,
            owner_turn_wake: None,
            background_pace: super::runner::BackgroundPace::default(),
            freeing_turn: super::runner::FreeingTurn::default(),
            free_budget: std::cell::Cell::default(),
            hosts_loop: false,
            owner_platform: None,
            owner_install_generation: 0,
            run_routes: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            pending_window_reservations: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            #[cfg(all(
                not(target_os = "android"),
                not(target_os = "ios"),
                not(target_arch = "wasm32")
            ))]
            quit_notification: QuitNotification::Active,
            #[cfg(all(not(target_os = "android"), not(target_os = "ios")))]
            loop_identity: Arc::new(()),
            #[cfg(all(
                not(target_os = "android"),
                not(target_os = "ios"),
                not(target_arch = "wasm32")
            ))]
            secondary_windows: Rc::default(),
            raster_host: super::runner::raster_host::SharedRasterHost::default(),
            #[cfg(target_os = "ios")]
            ios_controller: None,
            #[cfg(target_os = "ios")]
            ios_running: false,
            loop_dev_agent: super::dev_agent::LoopAgents::None,
            #[cfg(native_journal)]
            native_journal: None,
            #[cfg(all(
                not(target_os = "android"),
                not(target_os = "ios"),
                not(target_arch = "wasm32")
            ))]
            main_host_lifecycle: flui_scheduler::AppLifecycleState::Detached,
            services: OnceCell::new(),
            launch_host_feed: Cell::new(LAUNCH_HOST_FEED),
            fonts_announced: Cell::new(0),
            fallback_locale: RefCell::new(None),
            preference_reads: Cell::new(0),
            execution: OnceCell::new(),
            pending_host_executors: None,
            needs_redraw: Arc::new(AtomicBool::new(false)),
            redraw_registry: RedrawRegistry::default(),
            platform_clipboard: Rc::default(),
            platform_primary_selection: Rc::default(),
            host_bridge: flui_platform::capability::HostBridge::new(),
            platform_data_transfer: RefCell::new(None),
            execution_slot: Rc::default(),
            #[cfg(all(feature = "http", not(target_arch = "wasm32")))]
            kept_answers: Rc::default(),
            terminal: None,
            window_commands: Rc::default(),
            #[cfg(feature = "native")]
            native_windows: std::cell::RefCell::default(),
            #[cfg(target_os = "android")]
            android_entry: None,
            entry_declarations: None,
            #[cfg(all(
                not(target_os = "android"),
                not(target_os = "ios"),
                not(target_arch = "wasm32")
            ))]
            hand_over: crate::app::hot_reload::EntrySlot::Closed,
            #[cfg(windows)]
            pending_registration: None,
            session_end: Rc::default(),
            #[cfg(not(target_arch = "wasm32"))]
            background_writes: None,
            host_memory: Rc::default(),
            window_routes: super::runner::window_routes::RouteBook::default(),
            application: ApplicationScope::default(),
            #[cfg(all(
                not(target_os = "android"),
                not(target_os = "ios"),
                not(target_arch = "wasm32")
            ))]
            desktop_loop: None,
            assets: crate::app::asset_host::AssetSlot::default(),
        }
    }

    /// The routes the window `window` was opened with, while it is open.
    pub(super) fn window_routes(
        &self,
        window: flui_platform::WindowId,
    ) -> Option<Rc<super::runner::window_routes::WindowRoutes>> {
        self.window_routes.find(window)
    }

    /// Record `window`, opened with `routes`; returns the closed windows the
    /// book let go, for the caller to drop outside the borrow.
    pub(super) fn adopt_window_routes(
        &mut self,
        window: Rc<dyn flui_native::HostWindow>,
        routes: std::rc::Weak<super::runner::window_routes::WindowRoutes>,
    ) -> Vec<Rc<dyn flui_native::HostWindow>> {
        self.window_routes.adopt(window, routes)
    }

    /// Every window the runner opened that has not closed, in the order it
    /// opened.
    #[cfg_attr(
        any(target_os = "android", target_os = "ios", target_arch = "wasm32"),
        expect(dead_code, reason = "only the desktop loop restarts its application")
    )]
    pub(super) fn open_windows(&self) -> Vec<Rc<dyn flui_native::HostWindow>> {
        self.window_routes.open_windows()
    }

    /// Resolves and caches [`SharedEngineServices`] on first call; returns
    /// the cached value on every later call. Called from
    /// `install_platform_ui_runtime`, when a UI runtime is actually about to be
    /// installed on this thread; [`Self::font_collection`] resolves the same
    /// cell a step earlier, when the runner builds that UI runtime --
    /// `install_owner_platform` deliberately
    /// does NOT call this (see its own doc): every backend calls that before
    /// a UI runtime exists, and it consumes no
    /// painting/semantics/scheduler services, so
    /// resolving there would pay for singleton construction and full
    /// system-font enumeration for nothing.
    ///
    /// This is the fix for a real hazard the previous shape had: when
    /// `AppRuntime::new()` itself resolved `SharedEngineServices` (singleton
    /// construction plus eager system-font enumeration), *any* first touch
    /// of the TLS slot ran that work -- including
    /// `OwnerHostClearGuard::drop` firing during an unwind on a thread that
    /// never got past platform init. A panic inside that resolution path
    /// would then be a second panic during an unwind already in progress,
    /// i.e. an abort that masks the original panic. Making `AppRuntime::new`
    /// infallible/side-effect-free and resolving services only from this
    /// explicit call restores the old `RuntimeHost`-era guarantee that merely
    /// touching the thread-local is always safe to do from within a
    /// clear-guard drop.
    pub(super) fn ensure_services(&mut self) -> &SharedEngineServices {
        self.resolved_services()
    }

    /// The services, resolved on first call, with every font registered
    /// before then added to their collection: a UI runtime built over the
    /// collection measures with those faces from its first frame.
    ///
    /// The first call also launches the host font feed, after those fonts:
    /// a family the app registered before the start is then already held,
    /// and the feed adds no host copy of it. The generation the UI runtimes know
    /// is taken before the launch, so the feed's landing is announced
    /// ([`Self::take_font_change`]) even if it lands at once.
    fn resolved_services(&self) -> &SharedEngineServices {
        let services = self.services.get_or_init(SharedEngineServices::resolve);
        let pending = std::mem::take(&mut self.application.fonts.borrow_mut().pending);
        for font_bytes in pending {
            // Checked when it was accepted; a refusal now would be the two
            // sides disagreeing with the check, and refuses on both.
            if let Err(error) = services.fonts.borrow().register_font(font_bytes) {
                tracing::warn!(%error, "a font registered before the first ui_runtime was refused");
            }
        }
        if let Some(tag) = self.fallback_locale.take() {
            services.fallback.follow(tag);
        }
        if let Some(feed) = services.host_feed.take() {
            self.fonts_announced
                .set(services.fonts.borrow().generation());
            let requests = services
                .fallback_requests
                .take()
                .expect("BUG: the fallback requests are launched with the feed");
            let ask = Arc::clone(&services.ask_host);
            if let Some((order, requests)) = self.launch_host_feed.get()(
                feed,
                requests,
                Arc::clone(&ask),
                self.frame_wake_callback(),
            ) {
                // Before the first frame: the generation the change raises
                // is announced like the feed's own.
                services.fallback.keep_inline(order, requests, ask);
            }
        }
        services
    }

    /// Has this thread's applications shape over the faces their collection is
    /// built with and those registered on it: the host font feed is dropped
    /// unrun. The feed lands from a thread of its own at a moment no test
    /// chooses, and its faces differ from machine to machine.
    ///
    /// The choice is the thread's, as the collection is, and nothing takes it
    /// back: every later application of the thread runs without the host's
    /// fonts too. On a thread whose services resolved before, it changes
    /// nothing: the faces a feed added stay, and a feed still running lands.
    #[cfg(all(
        any(test, feature = "testing"),
        not(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))
    ))]
    pub(super) fn leave_out_host_fonts(&self) {
        self.launch_host_feed.set(|_, _, _, _| None);
    }

    /// Starts a preference read: what [`Self::follow_locale`] takes, so the
    /// locale it accepted is dropped if a later read started meanwhile.
    pub(super) fn begin_preference_read(&self) -> PreferenceRead {
        let read = self
            .preference_reads
            .get()
            .checked_add(1)
            .expect("BUG: preference reads exhausted");
        self.preference_reads.set(read);
        PreferenceRead(read)
    }

    /// Has the app's fallback order follow `tag`, the host's first preferred
    /// locale as `read` accepted it (ADR-0271 §4). A read that a later one
    /// overtook, as when delivering its snapshot re-entered the owner and
    /// accepted a newer one, sends nothing: the later read sends its own.
    /// An unchanged tag asks nothing; one equal to the locale the order is
    /// already for is skipped where it is served.
    ///
    /// Returns the wake to call when an order served on this thread changed.
    /// The caller calls it once it no longer borrows the runtime, since the
    /// wake reaches the installed redraw requester, which is app code.
    #[must_use = "a changed order is announced only when the returned wake is called"]
    pub(super) fn follow_locale(
        &self,
        read: PreferenceRead,
        tag: String,
    ) -> Option<Arc<dyn Fn() + Send + Sync>> {
        if read.0 != self.preference_reads.get() {
            return None;
        }
        let Some(services) = self.services.get() else {
            self.fallback_locale.replace(Some(tag));
            return None;
        };
        services
            .fallback
            .follow(tag)
            .then(|| self.frame_wake_callback())
    }

    /// Whether the app's font collection changed since the UI runtimes were last
    /// told, and records that they are told now.
    ///
    /// A change is a registration or the host feed landing; either raises
    /// the collection's generation. `false` until the services resolve. One
    /// atomic load when nothing changed.
    pub(super) fn take_font_change(&self) -> bool {
        let Some(services) = self.services.get() else {
            return false;
        };
        let now = services.fonts.borrow().generation();
        self.fonts_announced.replace(now) != now
    }

    /// The app's font collection, for `UiRuntime::try_new`'s `fonts`: a clone of
    /// the one [`SharedEngineServices`] owns, resolving the services first if
    /// no UI runtime has been built yet. Every call returns the same collection
    /// until a development restart renews it ([`Self::renew_font_collection`]).
    ///
    /// Takes `&self` (`OnceCell::get_or_init` needs no more), so a runner
    /// reaches it through the same shared `APP_RUNTIME` borrow as the
    /// clipboard. A panic inside the resolution leaves the cell empty and
    /// the next call retries, as [`Self::ensure_services`] does.
    pub(super) fn font_collection(&self) -> FontCollection {
        self.resolved_services().fonts.borrow().clone()
    }

    /// Replaces the app's font collection with a fresh one for a
    /// development restart's later application (ADR-0393 §4): the bundled
    /// faces and the host's faces as the feed delivered them, or, before the
    /// feed has landed, the bundled faces alone, which the feed then feeds.
    /// None of the earlier application's registrations carry over: they were
    /// made on the collection it leaves, and the later application makes its
    /// own. Called once the earlier application's UI runtimes are gone, so
    /// no text context still shapes over the earlier collection. Nothing
    /// before the services resolve, since the first UI runtime builds the
    /// collection then.
    ///
    /// Returns how long the rebuild took: it parses every font file the feed
    /// found again.
    #[cfg_attr(
        // The tests that use it are not built for iOS either.
        any(
            target_os = "ios",
            all(any(target_os = "android", target_arch = "wasm32"), not(test))
        ),
        expect(
            dead_code,
            reason = "a development restart runs on the desktop loop alone"
        )
    )]
    pub(super) fn renew_font_collection(&self) -> Option<std::time::Duration> {
        let services = self.services.get()?;
        let started = web_time::Instant::now();
        let (fonts, order) = services.host_faces.collection();
        let took = started.elapsed();
        let earlier = services.fonts.replace(fonts);
        if let Some(order) = order {
            // Whoever served the earlier order serves this one from now on;
            // one served here installs at once, before any UI runtime reads
            // the collection, so there is nothing to wake.
            let _changed = services.fallback.replace_order(order);
        }
        self.fonts_announced
            .set(services.fonts.borrow().generation());
        drop(earlier);
        Some(took)
    }

    /// Registers `font_bytes` on the app's font collection, which measures,
    /// paints and places carets in text.
    ///
    /// Before this thread has built a UI runtime, the bytes are checked and held,
    /// and registered when the first UI runtime resolves the services: a thread
    /// that never runs the app never scans the host's fonts for them.
    ///
    /// Telling the UI runtimes is the caller's work, outside this borrow
    /// (`runner::register_font`, through [`Self::take_font_change`]).
    ///
    /// # Errors
    ///
    /// [`FontRegistrationError::AlreadyRegistered`] for bytes registered
    /// before, [`FontRegistrationError::Font`] for bytes with no face; either
    /// way nothing changes.
    pub(super) fn register_font(
        &self,
        font_bytes: Cow<'static, [u8]>,
    ) -> Result<(), FontRegistrationError> {
        let digest = font_digest(&font_bytes);
        if self.application.fonts.borrow().digests.contains(&digest) {
            return Err(FontRegistrationError::AlreadyRegistered);
        }
        if let Some(services) = self.services.get() {
            services.fonts.borrow().register_font(font_bytes)?;
        } else {
            FontCollection::check_font(&font_bytes)?;
            self.application.fonts.borrow_mut().pending.push(font_bytes);
        }
        self.application.fonts.borrow_mut().digests.insert(digest);
        Ok(())
    }

    /// Stash the host's executors ahead of the first UI runtime install (the
    /// bootstrap step that resolves [`Self::ensure_execution`]). Called by
    /// the runner when `AppConfig::executors` is `Some` — before
    /// `install_platform_ui_runtime`, so the resolved services route to the host
    /// instead of constructing the default pools.
    ///
    /// A stash arriving after execution services already exist is ignored
    /// with a warning rather than rebuilt: pools may already be running
    /// work, and silently swapping executors mid-run would strand it.
    pub(super) fn install_host_executors(&mut self, host: HostExecutors) {
        if self.execution.get().is_some() {
            tracing::warn!(
                "install_host_executors called after execution services were \
                 already resolved; the injected executors are ignored"
            );
            return;
        }
        self.pending_host_executors = Some(host);
    }

    /// Resolves and caches the loop-scoped [`ExecutionServices`] on first
    /// call (host-injected if [`Self::install_host_executors`] stashed a
    /// bundle, default pools otherwise); returns the cached value on every
    /// later call. Called from `install_platform_ui_runtime` alongside
    /// [`Self::ensure_services`] — a UI runtime is actually being installed, so
    /// this loop genuinely hosts application work. Cheap either way: the
    /// default pools start worker threads lazily, on first background
    /// spawn, never here.
    pub(super) fn ensure_execution(&mut self) -> &Arc<ExecutionServices> {
        let host = self.pending_host_executors.take();
        let owner_proxy = self.owner_platform.as_ref().map(|owner| owner.proxy());
        let services = self.execution.get_or_init(|| {
            let services = match host {
                Some(host) => ExecutionServices::with_host(host),
                None => ExecutionServices::with_defaults(),
            };
            if let Some(proxy) = owner_proxy {
                services.set_release_wake(Some(Arc::new(move || {
                    let _ = proxy.wake();
                })));
            }
            Arc::new(services)
        });
        *self.execution_slot.borrow_mut() = Some(Arc::downgrade(services));
        services
    }

    /// Start an application service: resolve the loop's
    /// execution services if needed, hand the service its context, and
    /// register it with this runtime's
    /// [`ServiceRegistry`](crate::app::lifecycle::ServiceRegistry) — the named
    /// owner that will cancel and join it at loop-exit teardown, and whose
    /// running keep-alive services [`Self::should_exit`] consults.
    ///
    /// # Errors
    ///
    /// [`ServiceStartError`]: the IO lane refused the service's future,
    /// the registry has already begun shutting down, or the service's own
    /// factory panicked (contained, not unwound).
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn prepare_service(
        &mut self,
        definition: &ServiceDefinition,
    ) -> Result<(u64, ServiceAdmission), ServiceStartError> {
        // Admission first: a refused late start (after loop-exit teardown,
        // before any next install) must not resurrect execution services
        // as a side effect of the check.
        if !self.application.service_registry.is_accepting() {
            return Err(ServiceStartError::Spawn(SpawnError::ShuttingDown));
        }
        let services = Arc::clone(self.ensure_execution());
        Ok((
            self.owner_install_generation,
            self.application
                .service_registry
                .prepare(definition, &services)?,
        ))
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn commit_service(
        &mut self,
        generation: u64,
        prepared: PreparedService,
    ) -> Result<ServiceLaunch, PreparedService> {
        if generation != self.owner_install_generation {
            return Err(prepared);
        }
        self.application.service_registry.commit(prepared)
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(super) fn start_service(
        &mut self,
        definition: &ServiceDefinition,
    ) -> Result<(), ServiceStartError> {
        let (generation, admission) = self.prepare_service(definition)?;
        let prepared = admission.construct(definition)?;
        match self.commit_service(generation, prepared) {
            Ok(launch) => launch.spawn(),
            Err(prepared) => {
                prepared.refuse();
                Err(ServiceStartError::Spawn(SpawnError::ShuttingDown))
            }
        }
    }

    /// Install the notifier fired when a `KeepsAppAlive` service reports
    /// its exit — the runner wires this to the platform's
    /// coalesced exit-policy re-evaluation request, closing the loop that
    /// [`Self::should_exit`]'s service veto opens: without it, a veto
    /// taken at the last window's close would never be re-decided once
    /// the vetoing service completes.
    #[cfg(not(target_arch = "wasm32"))]
    #[cfg_attr(
        all(test, target_os = "android"),
        expect(
            dead_code,
            reason = "desktop exit-policy wiring tests are excluded on Android"
        )
    )]
    pub(super) fn set_lifecycle_exit_notifier(&mut self, notifier: Arc<dyn Fn() + Send + Sync>) {
        self.application
            .service_registry
            .set_exit_notifier(notifier);
    }

    /// The installed exit-policy re-evaluation notifier, if any.
    ///
    /// Installed for the keep-alive-service case, but the mechanism is not
    /// specific to it: it is the platform's coalesced, owner-thread request
    /// to consult the exit-policy hook again, and by its own contract a
    /// spurious fire is a no-op. Any caller that changes the UI runtime map at a
    /// moment the hook cannot observe needs it — see
    /// `dispatch_platform_ui_runtime`'s tail.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn exit_policy_reevaluation_notifier(&self) -> Option<Arc<dyn Fn() + Send + Sync>> {
        self.application.service_registry.exit_notifier()
    }

    /// Reopen service admission for a loop that is (re)installing a UI runtime
    /// — the registry counterpart of the `execution` slot's second-loop
    /// reset. Running services are untouched: a mid-loop reinstall
    /// (hot-restart, panic recovery) finds admission already open and its
    /// services still owned; only a registry closed by a PRIOR loop's
    /// teardown observably changes state here.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn reopen_lifecycles(&mut self) {
        self.application.service_registry.reopen();
    }

    /// The application's lifecycle the services watch
    /// ([`ServiceContext::lifecycle`](super::lifecycle::ServiceContext::lifecycle)).
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn service_lifecycle(&self) -> Rc<super::lifecycle::ServiceLifecycle> {
        self.application.service_registry.lifecycle()
    }

    /// The staged service shutdown: stop admission, cancel
    /// every running service, then join each until `join_by` — run at
    /// full loop-exit teardown BEFORE [`Self::shutdown_execution`], so
    /// services get their cooperative flush window before the pools
    /// hard-drop whatever is left. Returns the per-service join evidence.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn shutdown_lifecycles(
        &mut self,
        join_by: std::time::Instant,
    ) -> ServiceShutdownReport {
        self.application.service_registry.shutdown(join_by)
    }

    /// The resolved execution services, if any. `None` before the first
    /// UI runtime install.
    pub(super) fn execution(&self) -> Option<&ExecutionServices> {
        self.execution.get().map(Arc::as_ref)
    }

    /// Cloned handle to the resolved execution services, for wiring hooks
    /// outside the `APP_RUNTIME` borrow.
    pub(super) fn execution_arc(&self) -> Option<Arc<ExecutionServices>> {
        self.execution.get().cloned()
    }

    /// Shut down the execution services and **reset the slot**: stop
    /// admission, cancel outstanding work, join running work until
    /// `deadline`, then take the shut-down instance out of the
    /// `OnceCell` (dropping it — its pools are already closed, so the drop
    /// is a no-op) and discard any never-resolved host-executor stash. Runs
    /// at full loop-exit teardown (`teardown_platform_ui_runtime`), never at
    /// per-UI runtime teardown — see the `execution` field's doc.
    ///
    /// Resetting the slot (rather than leaving the dead instance in place)
    /// is load-bearing for a SECOND platform loop hosted on this same
    /// thread later — an embedder running `run_app` twice in one process,
    /// or a headless-restart harness: the next loop's UI runtime install must
    /// re-resolve a fresh, working `ExecutionServices` (honoring any newly
    /// stashed `HostExecutors`), not inherit an instance whose admission is
    /// permanently closed. Nothing rebuilds pools on the loop that is
    /// exiting either way: `ensure_execution` (the only resolver) runs only
    /// from a UI runtime install, and this loop is past its last one. A teardown
    /// path that skips this call still tears pools down non-blockingly
    /// (`ExecutionServices`' own `Drop`).
    // Its production caller (teardown_platform_ui_runtime) is not compiled on
    // wasm32, where shutdown is a no-op by construction (sequential
    // execution; nothing to join).
    #[cfg_attr(
        all(target_arch = "wasm32", not(test)),
        expect(
            dead_code,
            reason = "full loop-exit teardown (the caller) does not exist on wasm32; \
                      the wasm backend has nothing to cancel or join"
        )
    )]
    pub(super) fn shutdown_execution(&mut self, deadline: std::time::Instant) {
        // A stash the exiting loop never resolved must not leak into the
        // next loop's resolution: injection is per-run configuration, and
        // the next `run_*` stashes its own config's bundle if it has one.
        self.pending_host_executors = None;
        if let Some(services) = self.execution.take() {
            services.set_release_wake(None);
            services.shutdown(deadline);
        }
    }

    /// Observe the active lease, or the strongest resident scheduler phase,
    /// without borrowing any runtime. The platform capability fence uses this.
    #[cfg_attr(
        not(debug_assertions),
        expect(dead_code, reason = "only the debug platform fence observes phase")
    )]
    pub(super) fn installed_ui_runtime_phase(&self) -> Option<flui_scheduler::SchedulerPhase> {
        self.installed_host
            .logical()
            .phase()
            .expect("BUG: platform phase read during pure publication")
    }

    /// The earliest wall-clock instant this loop's platform event loop
    /// should wake at instead of blocking forever (the wall-clock
    /// wake) — the min over every hosted UI runtime's own
    /// [`super::ui_runtime::UiRuntime::next_wake`] (which itself is the min over
    /// that UI runtime's own presentations' armed gesture-arena deadlines).
    /// `None` when nothing anywhere needs a wall-clock wake — the loop
    /// falls back to blocking indefinitely, exactly as before this
    /// mechanism existed.
    ///
    /// **Design-for-N (N UI runtimes on one loop thread):** iterates every
    /// resident slot, same discipline as [`Self::installed_ui_runtime_phase`]:
    /// a UI runtime currently checked out for dispatch contributes nothing
    /// while the owner turn runs (for example if a nested OS modal loop queries
    /// the wake deadline), and the loop asks again once the checkout returns.
    ///
    /// A runtime that runs no frames has its deadlines in
    /// [`Self::turn_deadline`]: a window nobody sees is given no frame to serve
    /// them in.
    ///
    /// Folds logical runtime, native text-sizing, window placement, desktop
    /// presentation deadlines and the raster work each window's frames serve
    /// (`RasterHost::wake_deadline`). If logical runtime checkout is busy, its
    /// logical contribution is omitted (`None`); desktop pacing metadata
    /// remains readable while a native frame driver is leased. The wake hook of
    /// every window loop asks it.
    #[must_use]
    pub(super) fn next_wake(&self) -> Option<web_time::Instant> {
        // No deadline while an owner turn holds a runtime checked out (for
        // example when a nested OS modal loop queries the wake deadline): the
        // loop asks again once the turn finishes.
        let runtime = self.installed_host.logical().next_wake().ok().flatten();
        #[cfg(all(
            not(target_os = "android"),
            not(target_os = "ios"),
            not(target_arch = "wasm32")
        ))]
        let frame = self
            .installed_host
            .native()
            .frame_deadline(self.installed_host.logical());
        #[cfg(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))]
        let frame = None;
        [
            runtime,
            frame,
            self.raster_wake(),
            self.installed_host.native().text_sizing_deadline(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Number of durable application services still running on the IO lane.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn running_service_count(&mut self) -> usize {
        self.application.service_registry.running_count()
    }

    /// Composes the application's unsettled causes at `now` across every resident
    /// runtime and the runner's host half (background compute/IO work, host frame
    /// and raster deadlines, text sizing, and pending quit or secondary-window turns).
    ///
    /// Returns `Err(DispatchError::Busy)` while a runtime is checked out.
    pub(super) fn gather_unsettled(
        &self,
        now: web_time::Instant,
        durable_services: usize,
    ) -> Result<flui_runtime::settledness::UnsettledCauses, flui_runtime::owner::DispatchError>
    {
        use flui_protocol::wait::UnsettledReason;
        use flui_runtime::settledness::UnsettledCauses;

        let mut unsettled = UnsettledCauses::new(now);
        self.installed_host
            .logical()
            .gather_unsettled(&mut unsettled)?;

        // Background compute and transient IO work on the execution pools.
        // Durable `Application::service` futures hold an IO slot for the entire
        // app lifetime and are subtracted so they do not keep the app permanently
        // unsettled.
        if let Some(execution) = self.execution() {
            let (compute, io) = execution.in_flight();
            if compute > 0 || io > durable_services {
                unsettled.outside(UnsettledReason::Background, None);
            }
        }

        #[cfg(all(
            not(target_os = "android"),
            not(target_os = "ios"),
            not(target_arch = "wasm32")
        ))]
        {
            if let Some(at) = self
                .installed_host
                .native()
                .frame_deadline(self.installed_host.logical())
            {
                if at <= now {
                    unsettled.next_frame(UnsettledReason::FrameRequest, None);
                } else {
                    unsettled.deadline(UnsettledReason::FrameRequest, None, at);
                }
            }
            if self.quit_notification == QuitNotification::Requested
                || self.secondary_windows.has_pending()
            {
                unsettled.next_frame(UnsettledReason::OwedTurn, None);
            }
        }

        if let Some(at) = self.raster_wake() {
            if at <= now {
                unsettled.next_frame(UnsettledReason::FrameRequest, None);
            } else {
                unsettled.deadline(UnsettledReason::FrameRequest, None, at);
            }
        }
        if let Some(at) = self.installed_host.native().text_sizing_deadline() {
            if at <= now {
                unsettled.next_frame(UnsettledReason::Timer, None);
            } else {
                unsettled.deadline(UnsettledReason::Timer, None, at);
            }
        }

        Ok(unsettled)
    }

    /// The raster work a window's own frame serves (its owed surface, the
    /// device's next rebuild), as its runtime has it asked for: a window whose
    /// frames are off would hand the loop a deadline no wake moves. `None`
    /// while the raster host is turning: that turn answers it. Part of
    /// [`Self::next_wake`].
    #[must_use]
    pub(super) fn raster_wake(&self) -> Option<web_time::Instant> {
        let logical = self.installed_host.logical();
        self.raster_host
            .try_read(|host| {
                host.wake_deadline(|address, at| {
                    (logical.frame_due_for(address.ui_runtime_id, at).ok()).flatten()
                })
            })
            .flatten()
    }

    /// When the owner needs a turn for work no frame serves: an expiring
    /// clipboard entry's clear (ADR-0363), an inline raster executor's idle
    /// release, a paced fragment-program sync retry (`RasterHost::turn_deadline`),
    /// and the work of the runtimes no window of which is seen, or whose
    /// frames do not come (ADR-0507), and what left the trees and waits to be
    /// destroyed (ADR-0541 §3), on every host; on the desktop, a
    /// window placement held back by the write throttle or retrying a refused
    /// write, and a window waiting for its placement read, which opens at the
    /// read's bound. The loop gives that turn with or without a window open
    /// and asks no window for a frame (`AppHandler::turn_deadline`); the
    /// owner's turn serves the clears and the release, and on the desktop `after_turn` ticks
    /// the placements and drives the main window.
    #[must_use]
    pub(super) fn turn_deadline(&self) -> Option<web_time::Instant> {
        let clipboard = self
            .platform_clipboard
            .try_borrow()
            .ok()
            .and_then(|slot| slot.as_ref().and_then(|expiries| expiries.next_due()));
        #[cfg(all(
            not(target_os = "android"),
            not(target_os = "ios"),
            not(target_arch = "wasm32")
        ))]
        let desktop = [
            self.application.placement.next_due(),
            self.application
                .main_controller
                .as_ref()
                .and_then(super::runner::main_window::MainController::recall_deadline),
        ];
        #[cfg(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))]
        let desktop: [Option<web_time::Instant>; 0] = [];
        // `None` while the raster host is turning: that turn is the executor's.
        let raster_turn = self
            .raster_host
            .try_read(super::runner::raster_host::RasterHost::turn_deadline)
            .flatten();
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let way_back = self.installed_host.out_of_reach().next_due();
        #[cfg(any(target_os = "android", target_os = "ios"))]
        let way_back = None;
        // The timers and tasks of the runtimes whose windows get no frame
        // (`serve_unseen_runtimes`), at the pace of their turns. No deadline
        // while an owner turn runs: the loop asks again after it.
        let background = self.background_pace.next_turn(
            self.installed_host
                .logical()
                .next_background_wake()
                .ok()
                .flatten(),
        );
        // The next portion of what left the trees (`serve_freeing`).
        let freeing = self.freeing_turn.next();
        desktop
            .into_iter()
            .chain([clipboard, raster_turn, way_back, background, freeing])
            .flatten()
            .min()
    }

    pub(super) fn close_requests(&self) -> Rc<flui_runtime::owner_turn::CloseRequestRouter> {
        self.installed_host.native().close_requests()
    }

    /// Decide automatic exit from published membership and outstanding installs.
    /// Pending window reservations and keep-alive services also veto exit.
    /// Retirement and user destruction happen in the installed host before the
    /// platform requests reevaluation, outside this AppRuntime borrow.
    #[cfg_attr(
        not(any(
            test,
            all(
                not(target_os = "android"),
                not(target_os = "ios"),
                not(target_arch = "wasm32")
            )
        )),
        expect(
            dead_code,
            reason = "runner.rs::install_exit_policy_hook (its one production caller) is \
                      desktop-only -- android/wasm32 have no caller outside this crate's own tests"
        )
    )]
    pub(super) fn should_exit(&mut self, policy: ExitPolicy) -> bool {
        if self.installed_host.has_pending_installs() {
            return false;
        }
        match policy {
            ExitPolicy::ExplicitQuit => false,
            // A running service that declared `ServiceLifetime::KeepsAppAlive`
            // vetoes exit the same way a queued install does:
            // messenger-like applications survive their last window closing
            // and end when the service completes or the embedder calls
            // `Platform::quit` explicitly. Not compiled on wasm32 — the
            // lifecycle layer is native-only there and the web loop never
            // exits anyway.
            #[cfg(not(target_arch = "wasm32"))]
            ExitPolicy::OnLastWindowClosed => {
                self.installed_host.logical().runtime_count() == 0
                    && self
                        .pending_window_reservations
                        .load(std::sync::atomic::Ordering::Acquire)
                        == 0
                    && !self.application.service_registry.keeps_app_alive()
            }
            #[cfg(target_arch = "wasm32")]
            ExitPolicy::OnLastWindowClosed => self.installed_host.logical().runtime_count() == 0,
        }
    }

    // ========================================================================
    // Frame wake (retired from `AppBinding`)
    // ========================================================================

    fn wake_handle(&self) -> FrameWakeHandle {
        FrameWakeHandle {
            needs_redraw: Arc::clone(&self.needs_redraw),
            redraw: Arc::clone(&self.redraw_registry.requesters),
        }
    }

    /// A `Send + Sync`, `'static` capability that sets `needs_redraw` and
    /// pokes the installed window — safe to hand to an `UpdateScheduler` lifecycle
    /// hook, an `on_frame_scheduled` hook, or a spawned future's `Waker`,
    /// none of which may resolve this thread-local `AppRuntime` at fire time
    /// (see [`FrameWakeHandle`]'s doc).
    pub(super) fn frame_wake_callback(&self) -> Arc<dyn Fn() + Send + Sync> {
        let wake = self.wake_handle().into_callback();
        // A window nobody sees gets no frame for the redraw it is asked for, so
        // the owner's own turn serves what a runtime without frames waits for
        // (ADR-0507): this callback cannot tell which windows those are.
        let Some(owner) = &self.owner_platform else {
            return wake;
        };
        let proxy = owner.proxy();
        Arc::new(move || {
            wake();
            let _ = proxy.wake();
        })
    }

    /// Wake the platform event loop so the next frame is rendered: sets
    /// `needs_redraw` and, if a window is installed, calls
    /// `PlatformWindow::request_redraw()` so a quiescent event loop wakes up.
    ///
    /// Every production bootstrap wires and calls this indirectly through
    /// [`Self::frame_wake_callback`]'s `Send + Sync` closure instead of this
    /// direct form for cross-thread infrastructure notifications such as the
    /// host font feed. Each UI runtime has its own weak-window wake instead.
    /// This method stays a direct, same-thread convenience —
    /// exercised today by this module's own tests and the ordering proof in
    /// `runner.rs`'s `desktop_bootstrap_stores_the_window_before_the_first_synchronous_redraw_observes_it`.
    /// Snapshots registered owner-thread windows and sets `needs_redraw` under
    /// `slot.borrow()`, then drops the TLS borrow before invoking
    /// `PlatformWindow::request_redraw` on each window under `FirstPanic`.
    #[cfg(test)]
    pub(super) fn wake_frame_on_current_thread(
        slot: &'static std::thread::LocalKey<RefCell<Self>>,
    ) {
        let (windows, fallback) = slot.with(|cell| {
            let state = cell.borrow();
            state
                .needs_redraw
                .store(true, std::sync::atomic::Ordering::Release);
            (
                state.redraw_registry.snapshot_windows(),
                state.wake_handle(),
            )
        });
        if windows.is_empty() {
            fallback.wake_frame();
        } else {
            let mut first = flui_foundation::panic::FirstPanic::new();
            for window in windows {
                first.contain(|| window.request_redraw());
            }
            first.resume();
        }
    }

    #[cfg(all(test, not(target_os = "android"), not(target_arch = "wasm32")))]
    pub(super) fn loop_wake_pending(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.needs_redraw)
    }

    /// Register or replace an open window in the loop's redraw registry.
    ///
    /// Returns any displaced handles so the caller drops them outside the
    /// `APP_RUNTIME` borrow (ADR-0287).
    pub(super) fn register_redraw_window(&self, window: Rc<dyn PlatformWindow>) -> ReleasedRedraw {
        self.redraw_registry.upsert(window)
    }

    /// Test-only: read-only access to the most recently registered redraw-poke
    /// window, without going through a redraw poke.
    #[cfg(test)]
    pub(super) fn with_latest_redraw_window<R>(
        &self,
        f: impl FnOnce(&dyn PlatformWindow) -> R,
    ) -> Option<R> {
        let window = self.redraw_registry.windows.borrow().last().cloned();
        window.map(|w| f(w.as_ref()))
    }

    /// Remove all registered redraw-poke windows at teardown, returning them
    /// for drop outside every TLS borrow.
    #[cfg_attr(
        all(target_arch = "wasm32", not(test)),
        expect(
            dead_code,
            reason = "only teardown_platform_ui_runtime calls this, and that function \
                      is desktop/android-only (the web backend's host stays \
                      resident for the page's lifetime)"
        )
    )]
    pub(super) fn clear_redraw_windows(&self) -> ReleasedRedraw {
        self.redraw_registry.take_all()
    }

    /// Remove the registered redraw-poke window identified by `id` on window
    /// close, keeping every other open window registered for loop wakes and
    /// returning the removed handles for drop outside any TLS borrow.
    #[cfg_attr(
        any(target_os = "android", target_arch = "wasm32"),
        expect(
            dead_code,
            reason = "single-window Android/Web hosts tear down through clear_redraw_windows, \
                      and the tests that close one window of several are desktop-only"
        )
    )]
    pub(super) fn release_redraw_window_for(&self, id: flui_platform::WindowId) -> ReleasedRedraw {
        self.redraw_registry.remove(id)
    }

    // ========================================================================
    // Clipboard, moved from the retired `AppBinding`
    // ========================================================================

    /// Install the platform's clipboard capability. See `AppBinding`'s
    /// former doc (now this field's) for why this is a plain slot rather
    /// than a new `Platform` surface.
    /// Returns the displaced capability for retirement outside the caller's
    /// composition-root borrow as well as this slot's lock.
    pub(super) fn set_platform_clipboard(
        &self,
        clipboard: Rc<dyn flui_native::NativeClipboard>,
    ) -> Option<Rc<crate::app::clipboard_expiry::ClipboardExpiries>> {
        let expiries = crate::app::clipboard_expiry::ClipboardExpiries::new(
            clipboard,
            Rc::new(self.clock.clone()),
        );
        self.platform_clipboard.borrow_mut().replace(expiries)
    }

    /// The expiring entries of the installed clipboard, while one is.
    pub(super) fn clipboard_expiries(
        &self,
    ) -> Option<Rc<crate::app::clipboard_expiry::ClipboardExpiries>> {
        self.platform_clipboard.borrow().clone()
    }

    /// Install the platform's primary selection, or none where it has none.
    /// Returns the displaced one for retirement outside the caller's borrow.
    pub(super) fn set_platform_primary_selection(
        &self,
        primary: Option<Rc<dyn flui_native::NativePrimarySelection>>,
    ) -> Option<crate::app::capability::NativePrimary> {
        let installed = primary.map(crate::app::capability::NativePrimary::new);
        std::mem::replace(
            &mut *self.platform_primary_selection.borrow_mut(),
            installed,
        )
    }

    /// The explicit, deterministic teardown clear — the first of the two
    /// non-last-resort clear paths (the second is the bootstrap `set` itself
    /// replacing a prior installation; see [`Drop`]'s impl for the third,
    /// last-resort path).
    #[cfg_attr(
        all(target_arch = "wasm32", not(test)),
        expect(
            dead_code,
            reason = "only teardown_platform_ui_runtime calls this, and that function \
                      is desktop/android-only (the web backend's host stays \
                      resident for the page's lifetime)"
        )
    )]
    pub(super) fn clear_platform_clipboard(&self) {
        let _prev = self.platform_clipboard.borrow_mut().take();
        let _prev = self.platform_primary_selection.borrow_mut().take();
        let _prev = self.platform_data_transfer.borrow_mut().take();
        let _prev = self.host_bridge.install_activity(None);
        self.host_bridge.install_bell(None);
    }

    /// What the installed platform offers capability providers beyond the
    /// window, shared with every registry this host builds.
    pub(super) fn host_bridge(&self) -> flui_platform::capability::HostBridge {
        self.host_bridge.clone()
    }

    /// Install the platform's data-transfer source, minting the nonce of this
    /// platform instance once (ADR-0211 §3). Returns the displaced pair for
    /// retirement outside the caller's borrow.
    pub(super) fn set_platform_data_transfer(
        &self,
        source: Rc<dyn flui_platform::transfer::DragTransport>,
    ) -> Option<PlatformDataTransfer> {
        self.platform_data_transfer
            .borrow_mut()
            .replace(PlatformDataTransfer {
                source,
                nonce: flui_platform::transfer::drag::ProcessNonce::mint(),
            })
    }

    /// The installed data-transfer source and nonce, for the UI runtimes the
    /// runners build.
    pub(super) fn data_transfer(&self) -> Option<PlatformDataTransfer> {
        self.platform_data_transfer.borrow().clone()
    }

    /// Install the host's byte storage over `store`, or none, once, when the
    /// host starts: every UI runtime the runners and secondary windows build
    /// afterwards takes this one (`runner::host::build_lending_ui_runtime`).
    /// [`HostStore::None`] replaces a storage an earlier run on this thread
    /// left, whose IO pool is gone. Its IO runs on this loop's execution
    /// services, resolved here if no runner resolved them yet, so install the
    /// host's executors first.
    pub(super) fn install_host_storage(&mut self, store: HostStore) {
        let (store, refusal) = match store {
            HostStore::Shared(store) => (store, None),
            HostStore::Engine(store, refusal) => (store, Some(refusal)),
            HostStore::None(refusal) => {
                self.application.host_storage.refuse(refusal, None);
                self.application.flush_host = None;
                return;
            }
        };
        let io = Arc::downgrade(self.ensure_execution());
        let storage = super::storage_host::host_storage(store, std::sync::Weak::clone(&io));
        if let Some(refusal) = refusal {
            // The engine writes for itself: no document of a widget waits for a flush.
            self.application.host_storage.refuse(refusal, Some(storage));
            self.application.flush_host = None;
            return;
        }
        let wake = self.frame_wake_callback();
        self.application.flush_host = Some(flui_view::__runtime::FlushHost::new(
            Box::new(move |write| {
                // A write the pool refuses is dropped, which keeps its bytes
                // owed for the flush at the end.
                if let Some(services) = io.upgrade()
                    && let Err(error) = services.spawn_io(write)
                {
                    tracing::debug!(%error, "the IO pool refused a document write");
                }
                Ok(())
            }),
            // The turn the wake brings settles the registry.
            flui_view::__runtime::OwnerNotify::new(move |_| {
                wake();
                Ok(())
            }),
        ));
        self.application.host_storage.install(storage);
    }

    /// Give the HTTP clients the run makes the answers `kept`, or none, in
    /// place of those of the last run on this thread.
    #[cfg(all(feature = "http", not(target_arch = "wasm32")))]
    pub(super) fn install_kept_answers(&self, kept: Option<Arc<flui_native::http::KeptAnswers>>) {
        *self.kept_answers.borrow_mut() = kept;
    }

    /// The publishing side of the host's flush registry, for the UI runtimes
    /// the runners build; `None` without storage.
    pub(super) fn flush_registry(&self) -> Option<flui_view::__runtime::FlushRegistry> {
        self.application
            .flush_host
            .as_ref()
            .map(flui_view::__runtime::FlushHost::registry)
    }

    /// The providers the next UI runtime this host builds acquires platform
    /// capabilities from: the run's registry, or the built-ins alone.
    pub(super) fn capability_registry(&self) -> flui_runtime::capability::CapabilityRegistry {
        self.application
            .capabilities
            .clone()
            .unwrap_or_else(|| crate::app::capability::built_in_registry(&self.capability_slots()))
    }

    /// The slots the built-in providers read the owner platform from.
    pub(super) fn capability_slots(&self) -> crate::app::capability::CapabilitySlots {
        crate::app::capability::CapabilitySlots {
            storage: self.application.host_storage.clone(),
            assets: self.assets.clone(),
            execution: Rc::clone(&self.execution_slot),
            #[cfg(all(feature = "http", not(target_arch = "wasm32")))]
            kept_answers: Rc::clone(&self.kept_answers),
            clipboard: Rc::clone(&self.platform_clipboard),
            primary_selection: Rc::clone(&self.platform_primary_selection),
            host: self.host_bridge.clone(),
        }
    }
}

/// How [`AppRuntime::resolved_services`] starts the host font feed, given
/// the feed, the locale requests its thread serves afterwards, the host's
/// fallback query and the wake to call once it has landed: on a thread of
/// its own ([`spawn_host_feed`]). It returns the fallback order when the
/// feed ran on the owner thread, so the owner serves the requests. This
/// crate's unit tests park it instead (`park_host_feed`), so no feed lands
/// in the middle of a test that counts generations or redraws;
/// `spawn_host_feed` has its own test. A headless run launches none
/// (`AppRuntime::leave_out_host_fonts`).
type LaunchHostFeed = fn(
    HostFontFeed,
    Receiver<Request>,
    AskHost,
    Arc<dyn Fn() + Send + Sync>,
) -> Option<(FallbackOrder, Receiver<Request>)>;

#[cfg(not(test))]
const LAUNCH_HOST_FEED: LaunchHostFeed = spawn_host_feed;
#[cfg(test)]
const LAUNCH_HOST_FEED: LaunchHostFeed = park_host_feed;

/// A feed [`park_host_feed`] held, with what the runtime launched it with:
/// a test runs the feed, then calls the wake and serves the requests as the
/// launcher would.
#[cfg(test)]
pub(super) struct ParkedHostFeed {
    pub(super) feed: HostFontFeed,
    pub(super) requests: Receiver<Request>,
    pub(super) ask: AskHost,
    pub(super) wake: Arc<dyn Fn() + Send + Sync>,
}

#[cfg(test)]
thread_local! {
    /// The feeds [`park_host_feed`] held on this thread, in launch order.
    #[cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local, reason = "Const initializer; Android std macro false positive: https://github.com/rust-lang/rust-clippy/issues/13422"))]
    static PARKED_HOST_FEEDS: RefCell<Vec<ParkedHostFeed>> = const { RefCell::new(Vec::new()) };
}

/// A launcher that runs nothing: it keeps the feed and what it was launched
/// with on this thread for [`take_parked_host_feeds`], so a test decides
/// when, and whether, the host's faces land.
#[cfg(test)]
pub(super) fn park_host_feed(
    feed: HostFontFeed,
    requests: Receiver<Request>,
    ask: AskHost,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> Option<(FallbackOrder, Receiver<Request>)> {
    PARKED_HOST_FEEDS.with(|parked| {
        parked.borrow_mut().push(ParkedHostFeed {
            feed,
            requests,
            ask,
            wake,
        });
    });
    None
}

/// Every feed [`park_host_feed`] has held on this thread since the last
/// call, in launch order.
#[cfg(test)]
pub(super) fn take_parked_host_feeds() -> Vec<ParkedHostFeed> {
    PARKED_HOST_FEEDS.with(|parked| std::mem::take(&mut *parked.borrow_mut()))
}

/// Runs the host font feed on a thread of its own, named `flui-host-fonts`,
/// then wakes the owner, whose next turn tells every UI runtime. The thread
/// then keeps the fallback order and serves `requests` with `ask` until the
/// runtime drops its end ([`fallback_rescan::serve`]).
///
/// The wake is called even if the feed panics, since the generation still
/// rises then; a feed that panicked hands on no order, so no request is
/// served. If no thread can be started the feed runs here, before the
/// first frame, and the order comes back to the caller; on wasm32, which
/// has no threads (and where fontdb finds no host fonts), it always does.
#[cfg_attr(
    all(test, target_os = "ios"),
    expect(
        dead_code,
        reason = "iOS tests park the host feed instead of spawning it"
    )
)]
fn spawn_host_feed(
    feed: HostFontFeed,
    requests: Receiver<Request>,
    ask: AskHost,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> Option<(FallbackOrder, Receiver<Request>)> {
    fn feed_then_wake(
        feed: HostFontFeed,
        wake: &(dyn Fn() + Send + Sync),
    ) -> Option<FallbackOrder> {
        let order =
            fallback_rescan::contained("the host font feed (the faces it added are kept)", || {
                feed.run()
            });
        fallback_rescan::contained("the wake after the host font feed", wake);
        order
    }

    #[cfg(target_arch = "wasm32")]
    {
        let _ = ask;
        feed_then_wake(feed, &*wake).map(|order| (order, requests))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        // The feed goes to the thread only once it has started, so a failed
        // start leaves it here to run inline.
        let (send, receive) = std::sync::mpsc::channel::<(HostFontFeed, Receiver<Request>)>();
        let thread_wake = Arc::clone(&wake);
        let spawned = std::thread::Builder::new()
            .name("flui-host-fonts".to_owned())
            .spawn(move || {
                if let Ok((feed, requests)) = receive.recv()
                    && let Some(order) = feed_then_wake(feed, &*thread_wake)
                {
                    fallback_rescan::serve(order, &requests, &ask, &*thread_wake);
                }
            });
        match spawned {
            Ok(_) => match send.send((feed, requests)) {
                Ok(()) => None,
                Err(std::sync::mpsc::SendError((feed, requests))) => {
                    tracing::warn!("the host font thread ended before its feed; feeding here");
                    feed_then_wake(feed, &*wake).map(|order| (order, requests))
                }
            },
            Err(error) => {
                tracing::warn!(%error, "no thread for the host font feed; feeding here");
                feed_then_wake(feed, &*wake).map(|order| (order, requests))
            }
        }
    }
}

/// One preference read, as [`AppRuntime::begin_preference_read`] started it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PreferenceRead(u64);

impl Drop for AppRuntime {
    /// The third, last-resort clipboard clear: the deterministic path is the explicit
    /// `teardown_platform_ui_runtime` clear; this is only a backstop for
    /// whatever construction/panic ordering skips it. Idempotent — clearing
    /// an already-empty slot is a no-op — and must never assert platform
    /// presence: a thread-local's destructor is not guaranteed to run in any
    /// particular order relative to window/surface teardown, so this may
    /// run before, after, or never relative to those.
    fn drop(&mut self) {
        let _prev = self.platform_clipboard.borrow_mut().take();
        let _prev = self.platform_primary_selection.borrow_mut().take();
        let _prev = self.platform_data_transfer.borrow_mut().take();
        let _prev = self.host_bridge.install_activity(None);
        self.host_bridge.install_bell(None);
    }
}

#[cfg(all(test, not(target_os = "ios")))]
mod font_collection_tests {
    use flui_painting::testing::{
        PROBE_MONO_100, collection_holds, feed_with_host, host_family_names, host_fed,
        host_fonts_from,
    };
    use flui_painting::{FaceRef, SystemFallback};

    use super::*;

    /// Every UI runtime builds its `TextContext` over the app's one collection
    /// (ADR-0416 §2), and the host's faces are fed into it once, off the
    /// owner thread (ADR-0416 §7): repeated service and collection requests
    /// hand out clones of the same collection, the runtime launches one
    /// feed for it, and that collection is host-fed once the feed runs. The
    /// wake the feed is launched with is the runtime's own: calling it asks
    /// the loop for the turn that announces the landing. Fails if the
    /// services feed the host on the owner thread (the collection is
    /// host-fed before the launch), launch a feed per request, build a new
    /// collection per request, or launch the feed with a wake that does not
    /// reach the loop.
    #[test]
    fn the_runtime_launches_one_host_feed_for_every_ui_runtime() {
        let _ = take_parked_host_feeds();
        let mut runtime = AppRuntime::new();
        let first = runtime.font_collection();
        let _ = runtime.ensure_services();
        let _ = runtime.ensure_services();
        assert!(
            FontCollection::ptr_eq(&first, &runtime.font_collection()),
            "every ui_runtime must get the app's one font collection, not a fresh one per call"
        );
        assert!(
            FontCollection::ptr_eq(&first, &runtime.ensure_services().fonts.borrow()),
            "the collection handed to ui_runtimes is the one the services own"
        );
        assert!(
            !host_fed(&first),
            "the first frame does not wait for the host's faces"
        );
        let mut feeds = take_parked_host_feeds();
        assert_eq!(feeds.len(), 1, "one feed per app");
        let ParkedHostFeed {
            feed, ask, wake, ..
        } = feeds.remove(0);
        assert!(
            Arc::ptr_eq(&ask, &runtime.ensure_services().ask_host),
            "the feed thread re-asks with the query the feed was given"
        );
        runtime.needs_redraw.store(false, Ordering::Relaxed);

        feed_with_host(feed, host_fonts_from(&[PROBE_MONO_100])).run();
        wake();

        assert!(
            runtime.needs_redraw.load(Ordering::Relaxed),
            "the feed's wake asks the runtime's loop for a turn"
        );
        assert!(host_fed(&first), "the feed fed the app's collection");
        assert!(runtime.take_font_change(), "the landing is announced");
        assert!(!runtime.take_font_change(), "and announced once");
    }

    /// The production launcher runs the feed on another thread and then
    /// calls the wake once, from that thread. Fails if the launcher feeds
    /// on the calling thread, which is the owner's.
    #[test]
    fn the_host_feed_runs_off_the_owner_thread_and_wakes_once() {
        let (fonts, feed) = FontCollection::with_host_feed();
        let feed = feed_with_host(feed, host_fonts_from(&[PROBE_MONO_100]));
        let (send, woken) = std::sync::mpsc::channel();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let _ = send.send(std::thread::current().id());
        });

        // No requests: the thread ends once the feed has landed.
        let (_, requests) = std::sync::mpsc::channel::<Request>();
        let ask: AskHost = Arc::new(|locale: &str| SystemFallback::none(locale));

        assert!(
            spawn_host_feed(feed, requests, ask, wake).is_none(),
            "the order stays with the thread"
        );

        let waker = woken
            .recv_timeout(std::time::Duration::from_secs(60))
            .expect("the feed wakes the owner once it lands");
        assert_ne!(
            waker,
            std::thread::current().id(),
            "the feed ran off the owner thread"
        );
        assert!(host_fed(&fonts), "the wake comes after the feed");
        assert!(
            woken.recv().is_err(),
            "the thread ends without a second wake"
        );
    }

    /// Has `runtime` follow `tag` from a read of its own, and calls the wake
    /// it returns, as the host's preference refresh does.
    fn follow(runtime: &AppRuntime, tag: &str) {
        if let Some(wake) = runtime.follow_locale(runtime.begin_preference_read(), tag.to_owned()) {
            wake();
        }
    }

    /// A host query standing in for the platform's: it records each locale
    /// it is asked for, panics for `de-DE`, and names the probe face for
    /// emoji under `ja-JP` only, so moving to `ja-JP` and away from it
    /// changes the order.
    fn host_answering_ja() -> (AskHost, Arc<CrossThreadMutex<Vec<String>>>) {
        let asked = Arc::new(CrossThreadMutex::new(Vec::new()));
        let family = host_family_names(&host_fonts_from(&[PROBE_MONO_100]))
            .into_iter()
            .next()
            .expect("the probe face names its family");
        let ask: AskHost = Arc::new({
            let asked = Arc::clone(&asked);
            move |locale: &str| {
                asked.lock().push(locale.to_owned());
                assert_ne!(locale, "de-DE", "the host's query fails for de-DE");
                let answer = SystemFallback::none(locale);
                if locale == "ja-JP" {
                    answer.with_emoji(vec![FaceRef::Family(family.clone())])
                } else {
                    answer
                }
            }
        });
        (ask, asked)
    }

    /// A new first locale asks the host again (ADR-0271 §4): the runtime
    /// hands each accepted locale to the fallback order, one accepted before
    /// the services resolved as soon as the feed has landed, and the change
    /// is announced once, with a turn of the loop. Served on the owner
    /// thread, as where the feed could not get a thread of its own. Fails if
    /// a locale accepted before the launch is lost, a new locale is not
    /// asked, an unchanged one is asked twice, or the change is not
    /// announced.
    #[test]
    fn a_new_locale_asks_the_host_again_once() {
        let _ = take_parked_host_feeds();
        let mut runtime = AppRuntime::new();
        follow(&runtime, "ja-JP");
        let _ = runtime.font_collection();
        let ParkedHostFeed { feed, requests, .. } = take_parked_host_feeds()
            .pop()
            .expect("the services launched their feed");
        let order = feed_with_host(feed, host_fonts_from(&[PROBE_MONO_100])).run();
        assert_eq!(order.locale(), "en-US");
        let (ask, asked) = host_answering_ja();
        let services = runtime.ensure_services();
        assert!(
            services.fallback.keep_inline(order, requests, ask),
            "the locale accepted before the launch is installed"
        );
        assert_eq!(*asked.lock(), ["ja-JP"]);
        assert!(runtime.take_font_change());
        runtime.needs_redraw.store(false, Ordering::Relaxed);

        follow(&runtime, "ja-JP");
        assert_eq!(*asked.lock(), ["ja-JP"], "an unchanged locale is not asked");
        assert!(!runtime.take_font_change());

        let wake = runtime
            .follow_locale(runtime.begin_preference_read(), "en-US".to_owned())
            .expect("a changed order returns the wake to call");
        assert!(
            !runtime.needs_redraw.load(Ordering::Relaxed),
            "the wake is left to the caller, outside its borrow of the runtime"
        );
        wake();
        assert_eq!(*asked.lock(), ["ja-JP", "en-US"], "a new locale is asked");
        assert!(
            runtime.needs_redraw.load(Ordering::Relaxed),
            "the change asks the loop for a turn"
        );
        assert!(runtime.take_font_change(), "the new order is announced");
        assert!(!runtime.take_font_change(), "once");
    }

    /// A query that panics for one locale is contained to that request: the
    /// owner is still told, since lists may have been written, and the next
    /// locale is asked and installed. A locale equal to the one the feed
    /// asked with is not asked again, so the first preference snapshot does
    /// not ask twice. Fails if the panic escapes or ends the rescans, or the
    /// feed's own locale is asked again.
    #[test]
    fn a_query_that_panics_leaves_later_locales_served() {
        let (fonts, feed) = FontCollection::with_host_feed();
        let order = feed_with_host(feed, host_fonts_from(&[PROBE_MONO_100])).run();
        let (rescan, requests) = FallbackRescan::new();
        let (ask, asked) = host_answering_ja();
        assert!(!rescan.keep_inline(order, requests, ask));
        let fed = fonts.generation();

        assert!(!rescan.follow("en-US".to_owned()));
        assert!(
            asked.lock().is_empty(),
            "the feed's own locale is not asked again"
        );
        assert!(rescan.follow("de-DE".to_owned()), "the owner is told");
        assert!(rescan.follow("ja-JP".to_owned()));
        assert_eq!(*asked.lock(), ["de-DE", "ja-JP"]);
        assert_eq!(fonts.generation(), fed + 1, "the ja-JP order is installed");
    }

    /// On the feed's own thread, of the locales sent while it was busy only
    /// the newest is asked, and the owner is woken once for it after the
    /// landing's wake; the thread ends when the runtime drops its end.
    /// Fails if a superseded locale is asked, the thread misses the newest,
    /// or it outlives the runtime's end.
    #[test]
    fn the_feed_thread_asks_only_for_the_newest_locale() {
        let (fonts, feed) = FontCollection::with_host_feed();
        let feed = feed_with_host(feed, host_fonts_from(&[PROBE_MONO_100]));
        let (rescan, requests) = FallbackRescan::new();
        for tag in ["fr-FR", "ko-KR", "ja-JP"] {
            assert!(
                !rescan.follow(tag.to_owned()),
                "the thread wakes, not the caller"
            );
        }
        let (ask, asked) = host_answering_ja();
        let (send, woken) = std::sync::mpsc::channel();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let _ = send.send(());
        });

        assert!(spawn_host_feed(feed, requests, ask, wake).is_none());
        for _ in 0..2 {
            woken
                .recv_timeout(std::time::Duration::from_secs(60))
                .expect("a wake for the landing, then one for ja-JP");
        }
        drop(rescan);

        assert_eq!(
            woken.recv_timeout(std::time::Duration::from_secs(60)),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected),
            "the thread ends without another wake"
        );
        assert_eq!(*asked.lock(), ["ja-JP"]);
        assert!(host_fed(&fonts));
    }

    /// A wake that panics, with a payload whose own destructor panics, is
    /// contained on the feed's thread: the payload is never dropped, and the
    /// thread goes on serving locales. Fails if the thread drops a caught
    /// payload, which ends it, so the next locale is never asked.
    #[test]
    fn a_wake_that_panics_leaves_the_feed_thread_serving() {
        struct PanicsWhenDropped;
        impl Drop for PanicsWhenDropped {
            fn drop(&mut self) {
                panic!("the payload's destructor panics");
            }
        }

        let (_fonts, feed) = FontCollection::with_host_feed();
        let feed = feed_with_host(feed, host_fonts_from(&[PROBE_MONO_100]));
        let (rescan, requests) = FallbackRescan::new();
        let (ask, asked) = host_answering_ja();
        let (send, woken) = std::sync::mpsc::channel();
        let wakes = std::sync::atomic::AtomicUsize::new(0);
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let _ = send.send(());
            if wakes.fetch_add(1, Ordering::Relaxed) == 0 {
                std::panic::panic_any(PanicsWhenDropped);
            }
        });

        assert!(spawn_host_feed(feed, requests, ask, wake).is_none());
        woken
            .recv_timeout(std::time::Duration::from_secs(60))
            .expect("the landing's wake, which panics");
        assert!(!rescan.follow("ja-JP".to_owned()));
        woken
            .recv_timeout(std::time::Duration::from_secs(60))
            .expect("the thread still serves, and wakes for ja-JP");
        assert_eq!(*asked.lock(), ["ja-JP"]);
    }

    /// A preference read that a later one overtook sends nothing: when
    /// delivering a snapshot re-enters the owner and a newer read accepts its
    /// own, the newer locale stays the last one sent. Fails if the older
    /// read's locale is sent after the newer one, which the feed's thread,
    /// serving the newest request, would then install.
    #[test]
    fn an_overtaken_preference_read_sends_nothing() {
        let _ = take_parked_host_feeds();
        let runtime = AppRuntime::new();
        let _ = runtime.font_collection();
        let ParkedHostFeed { requests, .. } = take_parked_host_feeds()
            .pop()
            .expect("the services launched their feed");

        let outer = runtime.begin_preference_read();
        let nested = runtime.begin_preference_read();
        assert!(runtime.follow_locale(nested, "fr-FR".to_owned()).is_none());
        assert!(runtime.follow_locale(outer, "ja-JP".to_owned()).is_none());

        assert_eq!(
            requests
                .try_iter()
                .filter_map(Request::into_followed)
                .collect::<Vec<String>>(),
            ["fr-FR"]
        );
    }

    const PROBE_SANS: &[u8] =
        include_bytes!("../../../flui-painting/assets/fonts/probe-sans-400.ttf");

    /// A restart's fresh collection (ADR-0393 §4) holds the host's faces
    /// as the feed delivered them and none the earlier application
    /// registered, and the thread that served the earlier order serves its
    /// order at the locale the earlier one followed. Nothing is announced:
    /// no UI runtime measured over it yet. Fails if the collection is kept,
    /// keeps a registered face, loses the host's, or its order stays at the
    /// feed's locale.
    #[test]
    fn a_renewed_collection_keeps_the_hosts_faces_and_drops_the_registered() {
        let _ = take_parked_host_feeds();
        let mut runtime = AppRuntime::new();
        runtime
            .register_font(Cow::Borrowed(PROBE_SANS))
            .expect("the probe face is accepted");
        let earlier = runtime.font_collection();
        let ParkedHostFeed { feed, requests, .. } = take_parked_host_feeds()
            .pop()
            .expect("the services launched their feed");
        let order = feed_with_host(feed, host_fonts_from(&[PROBE_MONO_100])).run();
        let (ask, asked) = host_answering_ja();
        let _ = runtime
            .ensure_services()
            .fallback
            .keep_inline(order, requests, ask);
        follow(&runtime, "ja-JP");
        assert_eq!(*asked.lock(), ["ja-JP"]);
        let _ = runtime.take_font_change();

        let took = runtime.renew_font_collection();

        assert!(took.is_some(), "resolved services renew their collection");
        let fresh = runtime.font_collection();
        assert!(!FontCollection::ptr_eq(&fresh, &earlier));
        assert!(
            collection_holds(&fresh, "FLUI Probe Mono"),
            "the host's face"
        );
        assert!(
            !collection_holds(&fresh, "FLUI Probe Sans"),
            "the earlier application's registration stays behind"
        );
        assert_eq!(
            *asked.lock(),
            ["ja-JP", "ja-JP"],
            "the fresh order is asked for the locale followed"
        );
        assert!(!runtime.take_font_change(), "nothing measured over it yet");
    }

    /// Renewed before the feed lands, the fresh collection is the one the
    /// feed feeds, and the landing is announced as at a start. Fails if the
    /// feed feeds the earlier collection, or the landing goes unannounced.
    #[test]
    fn a_collection_renewed_before_the_feed_lands_is_fed() {
        let _ = take_parked_host_feeds();
        let runtime = AppRuntime::new();
        let earlier = runtime.font_collection();
        let ParkedHostFeed { feed, .. } = take_parked_host_feeds()
            .pop()
            .expect("the services launched their feed");
        assert!(runtime.renew_font_collection().is_some());
        let fresh = runtime.font_collection();
        assert!(!host_fed(&fresh));

        let order = feed_with_host(feed, host_fonts_from(&[PROBE_MONO_100])).run();

        assert!(FontCollection::ptr_eq(order.fonts(), &fresh));
        assert!(host_fed(&fresh));
        assert!(!host_fed(&earlier));
        assert!(runtime.take_font_change(), "the landing is announced");
    }

    /// The owner's last locale reaches a restart's order even when its
    /// install on the earlier order panicked and left that order at the
    /// feed's locale: the fresh order is asked for it again. Fails if the
    /// fresh order follows the earlier order's locale instead.
    #[test]
    fn a_renewed_order_follows_a_locale_whose_install_panicked() {
        let _ = take_parked_host_feeds();
        let mut runtime = AppRuntime::new();
        let _ = runtime.font_collection();
        let ParkedHostFeed { feed, requests, .. } = take_parked_host_feeds()
            .pop()
            .expect("the services launched their feed");
        let order = feed_with_host(feed, host_fonts_from(&[PROBE_MONO_100])).run();
        let (ask, asked) = host_answering_ja();
        let _ = runtime
            .ensure_services()
            .fallback
            .keep_inline(order, requests, ask);
        follow(&runtime, "de-DE");
        assert_eq!(*asked.lock(), ["de-DE"]);

        let _ = runtime.renew_font_collection();

        assert_eq!(
            *asked.lock(),
            ["de-DE", "de-DE"],
            "the fresh order is asked for the owner's last locale"
        );
    }

    /// Before the services resolve there is no collection to renew: the
    /// first UI runtime builds it.
    #[test]
    fn nothing_is_renewed_before_the_services_resolve() {
        let runtime = AppRuntime::new();
        assert!(runtime.renew_font_collection().is_none());
    }

    /// A batch that carries a restart's order serves it at the owner's last
    /// tag: one the `Serve` carries, else one sent before it in the batch,
    /// else the locale the replaced order followed. Fails if the fresh order
    /// stays at the feed's locale, or a tag sent before it is dropped.
    #[test]
    fn a_served_order_follows_the_owners_last_tag() {
        let fresh_order = || {
            let (_fonts, feed) = FontCollection::with_host_feed();
            feed_with_host(feed, host_fonts_from(&[PROBE_MONO_100])).run()
        };
        let (ask, asked) = host_answering_ja();
        let cases: [(&str, Vec<Request>); 2] = [
            (
                "a tag before the order",
                vec![
                    Request::Follow("ja-JP".to_owned()),
                    Request::Serve {
                        order: fresh_order(),
                        follows: None,
                    },
                ],
            ),
            (
                "a tag the order carries",
                vec![Request::Serve {
                    order: fresh_order(),
                    follows: Some("ja-JP".to_owned()),
                }],
            ),
        ];
        for (case, batch) in cases {
            let mut order = fresh_order();
            assert!(
                fallback_rescan::apply(&mut order, batch.into_iter(), &ask),
                "{case}: the owner is told"
            );
            assert_eq!(order.locale(), "ja-JP", "{case}");
        }
        let mut order = fresh_order();
        assert!(fallback_rescan::apply(
            &mut order,
            std::iter::once(Request::Follow("ja-JP".to_owned())),
            &ask
        ));
        assert!(
            fallback_rescan::apply(
                &mut order,
                std::iter::once(Request::Serve {
                    order: fresh_order(),
                    follows: None
                }),
                &ask
            ),
            "the fresh order is installed at the replaced one's locale"
        );
        assert_eq!(order.locale(), "ja-JP", "with no tag sent");
        assert_eq!(*asked.lock(), ["ja-JP", "ja-JP", "ja-JP", "ja-JP"]);
    }

    /// Two runtimes, as on two owner threads, each hold a collection of
    /// their own. Fails if the services share one collection between
    /// runtimes.
    #[test]
    fn two_runtimes_hold_different_collections() {
        let one = AppRuntime::new();
        let two = AppRuntime::new();

        assert!(!FontCollection::ptr_eq(
            &one.font_collection(),
            &two.font_collection()
        ));
        let _ = take_parked_host_feeds();
    }
}

// `crate::app::lifecycle` (Task/Worker/Service) is `cfg(not(wasm32))`, so
// every test in here is about a seam that does not exist on wasm32.
#[cfg(not(target_arch = "wasm32"))]
#[cfg(test)]
mod service_lifecycle_wiring_tests {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    use super::*;
    use crate::app::lifecycle::{ServiceDefinition, ServiceLifetime};
    use flui_runtime::execution::DeterministicExecutors;

    /// The editor/messenger acceptance split at the runtime seam: with no
    /// UI runtimes hosted, `should_exit(OnLastWindowClosed)` says exit — unless
    /// a running `KeepsAppAlive` service vetoes it; once that service
    /// completes, the veto lifts. `StopsWithLastWindow` services never
    /// veto. Fails without `should_exit`'s registry consult.
    #[test]
    fn keep_alive_service_vetoes_exit_until_it_completes() {
        let deterministic = DeterministicExecutors::new();
        let mut runtime = AppRuntime::new();
        runtime.install_host_executors(deterministic.host_executors());

        // Editor-like: a StopsWithLastWindow service does not hold exit.
        runtime
            .start_service(&ServiceDefinition::new(
                "editor-autosave",
                ServiceLifetime::StopsWithLastWindow,
                |context| {
                    let signal = context.cancellation().clone();
                    Box::pin(async move { signal.cancelled().await })
                },
            ))
            .expect("service must start");
        let exit = runtime.should_exit(ExitPolicy::OnLastWindowClosed);
        assert!(
            exit,
            "no ui_runtimes + only editor-like services: the loop must exit"
        );

        // Messenger-like: a running KeepsAppAlive service vetoes exit. The
        // service parks (storing its waker) until the test releases it —
        // the same park/wake discipline the deterministic executor's own
        // tests use.
        let release = Arc::new(AtomicBool::new(false));
        let waker_slot: Arc<CrossThreadMutex<Option<std::task::Waker>>> =
            Arc::new(CrossThreadMutex::new(None));
        let release_in_service = Arc::clone(&release);
        let waker_in_service = Arc::clone(&waker_slot);
        runtime
            .start_service(&ServiceDefinition::new(
                "messenger-sync",
                ServiceLifetime::KeepsAppAlive,
                move |_context| {
                    let release = Arc::clone(&release_in_service);
                    let waker_slot = Arc::clone(&waker_in_service);
                    Box::pin(async move {
                        std::future::poll_fn(move |context| {
                            if release.load(Ordering::Acquire) {
                                std::task::Poll::Ready(())
                            } else {
                                let _prev = waker_slot.lock().replace(context.waker().clone());
                                std::task::Poll::Pending
                            }
                        })
                        .await;
                    })
                },
            ))
            .expect("service must start");
        deterministic.run_until_idle();
        let exit = runtime.should_exit(ExitPolicy::OnLastWindowClosed);
        assert!(
            !exit,
            "a running keep-alive service must veto exit after the last window closes"
        );

        // The service completing lifts the veto with no other change.
        release.store(true, Ordering::Release);
        waker_slot
            .lock()
            .take()
            .expect("the parked service stored its waker")
            .wake();
        deterministic.run_until_idle();
        let exit = runtime.should_exit(ExitPolicy::OnLastWindowClosed);
        assert!(
            exit,
            "a completed keep-alive service must not hold the loop"
        );
    }
}
