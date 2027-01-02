//! A headless host for a [`UiRuntime`]: the product frame transaction
//! (`UiRuntime::pump`, ADR-0083 §1) on a manual clock, a window double and a
//! sink that keeps what the frame composited.
//!
//! [`HeadlessHost`] is to a UI runtime what a runner is on screen: it owns the
//! window the UI runtime presents into, the sink a frame is submitted through and
//! the clock the frame reads, and it drives frames and input through the
//! UI runtime's own entry points. Nothing here re-implements a phase of the frame:
//! applying commands, begin frame, the pipeline, end frame and the text-store
//! commit anchor all run inside `UiRuntime::pump`.
//!
//! One [`ManualClock`] drives the whole ui_runtime: the UI runtime reads it as its
//! [`ClockSource`] (frame-time origin, gesture-arena deadlines, the
//! presentation's `FrameClock`), and [`HeadlessHost::pump`] hands a clone to
//! the pump as the frame's timestamp. A test advances time only through
//! [`HeadlessHost::pump`] or [`HeadlessHost::clock`].
//!
//! The same clock is the timeline of the host's [`Scenario`]: the scripted
//! clipboard, primary selection and any plugin built on
//! [`HeadlessHost::with_scenario`] answer on it, and each pump applies the
//! scenario's changes due at its instant before the frame's turn, so a
//! change scheduled at 3 s settles in the first pump at or after 3 s.
//!
//! # Failures
//!
//! A UI runtime contains a panic that escapes a frame segment, and a pipeline
//! error, as a dropped frame (ADR-0048) and reports it to its frame-failure
//! handler; on screen the process survives. Under test that containment would
//! hide the failure, so [`HeadlessHost::pump`] raises the first dropped-frame
//! report of the pump as a panic once the pump has returned, carrying the
//! report's text (the UI runtime retains it verbatim here). A later panic that
//! unwinds out of the same pump does not replace it: the first failure stays
//! authoritative. A dropped-frame report the UI runtime makes between pumps is
//! raised by the next pump, before it frames. A lifecycle panic the tree recovered from (an `ErrorView`
//! substitution) is not raised: the frame it happened in completed.
//!
//! A render object whose paint panics drops no frame either: the frame is presented with the
//! object's box filled and its subtree left out (ADR-0478). The host keeps each such report, and
//! the next pump raises the first one no test took, before it frames;
//! [`HeadlessHost::take_paint_panics`] takes them, as a test that expects the panic does.
//! A removed view or render object whose destructor panics, which runs once the frame is out
//! (ADR-0541 §4), is kept, raised and taken the same way, by
//! [`HeadlessHost::take_destructor_panics`].

use std::cell::RefCell;
use std::num::NonZeroU32;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use flui_foundation::panic::FirstPanic;
use flui_foundation::{ManualClock, PresentationId};
use flui_platform::capability::scripted::{AlreadyDriven, Scenario};
use flui_platform::text::store::TextStoreHost;
use flui_platform::{PlatformWindow, WindowIdMint};

use flui_runtime::frame_failure::{
    FailureDisposition, FrameFailureDetail, FrameFailureHandler, FrameFailureKind,
    FrameFailureReport,
};
use flui_runtime::owner_turn::{CloseRequestRouter, QuitRequest, SessionEnd};
use flui_runtime::presentation::PresentationWindow;
use flui_runtime::pump::PumpOutcome;

use flui_foundation::sync::CrossThreadMutex;
use flui_runtime::ui_runtime::{RuntimeHostServices, UiRuntime};
use flui_scheduler::{ClockSource, PostFrameHandle};
use flui_semantics::platform::PlatformAccessibility;
use flui_view::__runtime::{FlushHost, FlushWrite, OwnerNotify};
use flui_view::CloseReason;

use flui_platform::testing::RecordingTextStoreHost;

mod accessibility;
mod app_links;
mod clock;
mod destructor_panics;
mod dev_agent;
mod errors;
mod frame_report;
mod input;
mod native_views;
mod os_drag;
mod paint_panics;
mod registrations;
mod scripted_built_ins;
mod session_end;
mod settling;
mod sink;
mod text_input;
mod text_sizing;
mod turn;
mod window;
mod window_control;
mod window_lifecycle;
pub(crate) mod window_renderer;
mod windows;
mod work_totals;

pub(crate) use work_totals::WorkTotals;

use accessibility::HeadlessAccessibility;
pub use clock::HostClock;
pub use destructor_panics::DestructorPanicSeen;
pub(crate) use destructor_panics::KeptDestructorPanics;
pub use dev_agent::HeadlessDevAgent;
pub use errors::{NotSettled, WindowSystemMismatch};
pub use native_views::{NativeViewCall, ScriptedNativeView};
pub use os_drag::{HeadlessOsDrags, StartedOsDrag};
pub(crate) use paint_panics::KeptPaintPanics;
pub use paint_panics::PaintPanicSeen;
// The kits' doubles this host's API hands out, beside it (ADR-0264 §4):
// `HeadlessHost::http` returns a `ScriptedHttp`, scripted with
// `ScriptedResponse`, `HeadlessWindow::haptic_actuator` is a `FakeHaptics`,
// and `HeadlessHost::clipboard` and `HeadlessHost::primary_selection` return
// the scripted clipboard and primary selection with the requests their
// scripts answer.
pub use flui_interaction::testing::{
    ClipboardRequest, ClipboardWriteHold, ClipboardWriteRequest, PrimarySelectionRequest,
    ScriptedClipboard, ScriptedPrimarySelection,
};
pub use flui_platform::testing::{
    FakeHaptics, ScriptedActivity, ScriptedAnswer, ScriptedHttp, ScriptedResponse,
};
pub(crate) use registrations::AppRegistrations;
use registrations::{Registry, compose_registry};
use scripted_built_ins::ScriptedBuiltIns;
pub use session_end::SESSION_END_BUDGET;
use session_end::session_end_support_of;
pub use sink::{HeadlessSink, UnshownFrame};
pub use text_sizing::ScriptedTextSizing;
pub use window::HeadlessWindow;
use window_control::{install_window_control, register_close_requests};

/// The Activity a host offers, ended as it goes.
struct LiveActivity(Rc<flui_platform::testing::OfferedActivity>);

impl Drop for LiveActivity {
    fn drop(&mut self) {
        self.0.end();
    }
}

/// A [`UiRuntime`] hosted headlessly, driven frame by frame on a manual clock.
/// See the [module docs](self).
#[doc(alias = "HeadlessRuntime")]
pub struct HeadlessHost {
    /// The Activity offered to the providers. Declared first, so a dropped
    /// host ends it while the widgets still hold what they asked of it.
    activity: Option<LiveActivity>,
    /// The UI runtime, until the host's last window closes: a real host
    /// retires its UI runtime then, and so does this one
    /// ([`close_presentation`](Self::close_presentation)). Boxed so
    /// `HeadlessHost` stays small on worker-thread debug stacks.
    ui_runtime: Option<Box<UiRuntime>>,
    /// The faces the UI runtime shapes with.
    fonts: flui_painting::FontCollection,
    clock: ManualClock,
    sink: HeadlessSink,
    /// The window the UI runtime was built on, kept after it closed so a
    /// test still reads what its double recorded.
    primary: HostWindow,
    scripted: ScriptedBuiltIns,
    /// The windows open, in opening order: the primary first while it is.
    open: Vec<HostWindow>,
    /// Issues the id of every window the host opens, the primary first,
    /// never one twice: a window opened after another closed has an id of
    /// its own.
    window_ids: WindowIdMint,
    /// The surfaces embedded in the primary window, in minting order.
    embedded: Vec<flui_interaction::ids::InputSurface>,
    /// Dropped-frame reports not yet raised, as the text a raised failure
    /// carries: those of the pump in progress, and any the UI runtime made
    /// between pumps, which the next pump raises before it frames.
    failures: Rc<RefCell<Vec<String>>>,
    /// The paint panics the UI runtime reported and no test took yet
    /// ([`Self::take_paint_panics`]).
    paint_panics: KeptPaintPanics,
    /// The panics of late destructors the UI runtime reported and no test took yet
    /// ([`Self::take_destructor_panics`]).
    destructor_panics: KeptDestructorPanics,
    /// Whether [`Self::pump`] raises a paint or destructor panic no test took; the scenario
    /// tester raises them at its own verbs instead, since its mount pumps twice.
    raises_contained_panics: bool,
    /// The presentation report the next pump's frame requests carry
    /// ([`Self::report_presented`]).
    presented: Option<flui_platform::FramePresented>,
    /// The flush registry's host side, when the host was given storage: what
    /// the widgets' documents publish, written as a runner writes it.
    flush: Option<FlushHost>,
    /// The registry's writes waiting for the next pump to run them, as a
    /// runner's IO pool runs them.
    // `Arc<CrossThreadMutex>`: the writer closure `FlushHost::new` takes is `Send + Sync`.
    flush_writes: Arc<CrossThreadMutex<Vec<FlushWrite>>>,
    /// The closes the windows' widgets asked for, which the next turn
    /// carries out.
    close_asks: CloseAsks,
    /// The UI runtime's id, kept after it retired: half of every window's
    /// address.
    ui_runtime_id: flui_foundation::UiRuntimeId,
    /// Every open window's close handler and guard, which every close, quit
    /// and session-end question is put to, as a runner's.
    close_requests: Rc<CloseRequestRouter>,
    /// The closes the window's platform lets the application refuse
    /// ([`close_vetoes`](flui_runtime::owner_turn::close_vetoes)).
    close_vetoes: Vec<CloseReason>,
    /// The links of the application its services open.
    app_links: app_links::KitLinks,
    /// Where a quit the application or the user asked for stands.
    quit: QuitRequest,
    /// A quit no window holds any more, which the turn carries out.
    quit_owed: bool,
    /// The session end being answered: the query's request and the windows
    /// that refused it.
    session_end: Rc<SessionEnd>,
    /// Whether a phone's session end answered `Block` and holds the
    /// background until its writes end.
    background_hold: bool,
    /// How many times the application let the platform's session end go on:
    /// a phone's background hold whose writes ended, or the last block a
    /// query's request held.
    session_end_releases: Rc<std::cell::Cell<usize>>,
    /// The scripted text-sizing provider a test installed
    /// ([`Self::script_text_sizing`]), which takes the runtime's frontiers
    /// after each pump.
    text_sizing: Option<Rc<std::cell::RefCell<text_sizing::ScriptedTextSizingState>>>,
    /// The window table every window's widgets open windows through, and
    /// what it asked of the host for the next turn (ADR-0446).
    windows: windows::HostWindows,
    /// Reusable scratch list for internal settling and wake queries, avoiding
    /// repeated `Vec<ListedCause>` allocations across frame loops.
    unsettled_scratch: RefCell<Option<flui_runtime::settledness::UnsettledCauses>>,
}

impl std::fmt::Debug for HeadlessHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeadlessHost")
            .field("ui_runtime", &self.ui_runtime)
            .field("window", &self.primary.window)
            .field("open", &self.open.len())
            .field("sink", &self.sink)
            .finish_non_exhaustive()
    }
}

/// The storage a headless host gives its UI runtime: the host's own, and
/// the storage the application provides as the
/// [`StorageCapability`](flui_view::persist::StorageCapability) in its
/// place, if any. The host's flush writes each document's bytes to the
/// storage that document acquired.
#[derive(Clone)]
pub(crate) struct KitStorage {
    pub(crate) host: Arc<dyn flui_platform::Storage>,
    pub(crate) provided: Option<Arc<dyn flui_platform::Storage>>,
}

impl HeadlessHost {
    /// A UI runtime over `window`, whose surface has the window's device size.
    ///
    /// # Panics
    ///
    /// If the UI runtime's interaction lane cannot be created (its identity space
    /// is exhausted).
    #[must_use]
    pub fn new(window: HeadlessWindow) -> Self {
        Self::with_storage(window, None)
    }

    /// [`Self::new`], its widgets acquiring platform capabilities from
    /// `registry` alone (ADR-0152): the host's [`clipboard`](Self::clipboard)
    /// reaches them only if `registry` provides it.
    ///
    /// # Panics
    ///
    /// As [`Self::new`].
    #[must_use]
    pub fn with_capabilities(
        window: HeadlessWindow,
        registry: flui_runtime::capability::CapabilityRegistry,
    ) -> Self {
        Self::assemble(window, None, Registry::Given(registry), None)
    }

    /// [`Self::new`], its widgets acquiring what `plugin` registers beside
    /// the host's built-ins (the [`clipboard`](Self::clipboard), and the
    /// [`primary_selection`](Self::primary_selection) where the window's
    /// platform has one): how a package tests its plugin on a headless host
    /// (ADR-0152).
    ///
    /// # Panics
    ///
    /// When `plugin` registers a capability twice, or under the name of
    /// another; and as [`Self::new`].
    #[must_use]
    pub fn with_plugin(
        window: HeadlessWindow,
        plugin: &dyn flui_platform::capability::Plugin,
    ) -> Self {
        Self::with_scenario(window, &Scenario::new(), plugin)
    }

    /// [`Self::with_plugin`] on `scenario`: the host drives the scenario's
    /// clock (frames, deadlines and scheduled changes on one timeline), and
    /// its built-ins (the clipboard, the primary selection and the HTTP
    /// client, each where it is registered) are on it, so a
    /// plugin whose doubles are on `scenario` answers on the same timeline as
    /// everything else (ADR-0154 §10). A scenario drives one host at a time:
    /// time moves only through that host.
    ///
    /// # Panics
    ///
    /// When another live host already drives `scenario`
    /// ([`Self::try_with_scenario`] returns that refusal instead); and as
    /// [`Self::with_plugin`].
    #[must_use]
    pub fn with_scenario(
        window: HeadlessWindow,
        scenario: &Scenario,
        plugin: &dyn flui_platform::capability::Plugin,
    ) -> Self {
        Self::try_with_scenario(window, scenario, plugin)
            .unwrap_or_else(|refused| panic!("with_scenario: {refused}: one host per scenario"))
    }

    /// [`Self::with_scenario`], refusing instead of panicking when another
    /// live host already drives `scenario`.
    ///
    /// # Errors
    ///
    /// [`AlreadyDriven`] while another host drives `scenario`.
    ///
    /// # Panics
    ///
    /// As [`Self::with_plugin`].
    pub fn try_with_scenario(
        window: HeadlessWindow,
        scenario: &Scenario,
        plugin: &dyn flui_platform::capability::Plugin,
    ) -> Result<Self, AlreadyDriven> {
        let scripted = ScriptedBuiltIns::on(scenario.drive()?);
        let registry = compose_registry(
            &scripted,
            window.window_system(),
            &window.assets,
            None,
            &AppRegistrations::new(),
            Some(plugin),
            window.host_bridge.clone(),
        );
        Ok(Self::assemble(
            window,
            None,
            Registry::Given(registry),
            Some(scripted),
        ))
    }

    /// [`Self::new`], its widgets acquiring `storage` as
    /// the [`StorageCapability`](flui_view::persist::StorageCapability).
    pub(crate) fn with_storage(window: HeadlessWindow, storage: Option<KitStorage>) -> Self {
        Self::with_application(window, storage, AppRegistrations::default())
    }

    /// [`Self::with_storage`], with what the application registers over the
    /// built-ins: its overrides and its plugins, as a runner builds the
    /// registry of an `Application` (ADR-0152).
    ///
    /// # Panics
    ///
    /// When the application's registrations conflict, as a run fails before
    /// its platform starts; and as [`Self::new`].
    pub(crate) fn with_application(
        window: HeadlessWindow,
        storage: Option<KitStorage>,
        application: AppRegistrations,
    ) -> Self {
        Self::assemble(window, storage, Registry::Composed(application), None)
    }

    fn assemble(
        mut window: HeadlessWindow,
        storage: Option<KitStorage>,
        registry: Registry,
        scripted: Option<ScriptedBuiltIns>,
    ) -> Self {
        // The surface has the window's device size at the scale it opens at, as
        // `size_sink_to_primary` sizes it after a scale change.
        let device = window.physical_size_i32();
        let surface = (
            u32::try_from(device.width).expect("BUG: a window's device size is not negative"),
            u32::try_from(device.height).expect("BUG: a window's device size is not negative"),
        );
        let text_store_host = window
            .text_store_host
            .map(RecordingTextStoreHost::with_selection_ui);
        let gesture_preset = window.gesture_preset.clone();
        let platform = window.platform;
        let window_system = window.window_system();
        let close_handler = window.close_request_handler.take();
        let assets = window.assets.clone();
        let snapshot = window.snapshot.take();
        let window_ids = WindowIdMint::new();
        window.id = window_ids
            .next()
            .expect("BUG: a fresh mint issues the primary window's id");
        let window = Rc::new(window);
        let accessibility = Rc::new(HeadlessAccessibility::default());
        let scripted = scripted.unwrap_or_else(|| {
            ScriptedBuiltIns::on(
                Scenario::new()
                    .drive()
                    .expect("BUG: a scenario made here has no other driver"),
            )
        });
        let clock = scripted.clock.driver.clock().clone();
        // A collection of its own: the ui_runtime owns a `TextContext` over it
        // (ADR-0416 §3), exactly as a hosted ui_runtime does. Deliberately
        // bundled-only, unlike the app's host-fed one
        // (`FontCollection::with_host_fonts`), so text measures the same on
        // every host a test runs on.
        let fonts = flui_painting::FontCollection::new();
        // The wake sets the redraw flag, as a runner's frame wake does, so the
        // runtime's demand for a next frame is observable here.
        let needs_redraw = Arc::new(AtomicBool::new(false));
        let wake_flag = Arc::clone(&needs_redraw);
        let flush_writes = Arc::new(CrossThreadMutex::new(Vec::new()));
        let flush = storage.as_ref().map(|_| {
            let queued = Arc::clone(&flush_writes);
            FlushHost::new(
                Box::new(move |write| {
                    queued.lock().push(write);
                    Ok(())
                }),
                // Every pump settles the registry, so a signal has nothing to wake.
                OwnerNotify::new(|_| Ok(())),
            )
        });
        let mut host = RuntimeHostServices::new(
            Arc::new(move || wake_flag.store(true, Ordering::Relaxed)),
            needs_redraw,
            &fonts,
            ClockSource::Manual(clock.clone()),
        );
        let registry = match registry {
            Registry::Given(registry) => registry,
            Registry::Composed(application) => compose_registry(
                &scripted,
                window_system,
                &assets,
                storage.as_ref(),
                &application,
                None,
                window.host_bridge.clone(),
            ),
        };
        host = host.with_capabilities(registry);
        if let Some(scripted) = snapshot {
            host = host.with_window_snapshot(move |_, _, answer| answer(scripted.clone()));
        }
        if let Some(flush) = &flush {
            host = host.with_flush_registry(flush.registry());
        }
        let close_vetoes = flui_runtime::owner_turn::close_vetoes(
            window_system,
            Some(session_end_support_of(window_system)),
        );
        // The host gathers its half of what keeps the application from being
        // idle and answers the agent's settled waits after every turn.
        host = host.with_close_vetoes(&close_vetoes).composes_host_half();
        let ui_runtime = UiRuntime::try_new(
            PresentationWindow::new(
                Rc::clone(&window) as Rc<dyn PlatformWindow>,
                Some(Rc::clone(&accessibility) as Rc<dyn PlatformAccessibility>),
            )
            .with_text_store_host(
                text_store_host
                    .clone()
                    .map(|host| host as Rc<dyn TextStoreHost>),
            )
            .with_gesture_profiles(gesture_preset)
            .with_occluded_surface(window.occluded_surface)
            .with_platform(platform),
            window.scale_factor.get().get(),
            host,
        )
        .expect("BUG: interaction lane identity exhausted");
        let close_asks = CloseAsks::default();
        install_window_control(
            &ui_runtime,
            ui_runtime.presentation_id(),
            &window,
            &close_asks,
        );
        let close_requests = Rc::new(CloseRequestRouter::new());
        register_close_requests(
            &close_requests,
            &close_vetoes,
            &ui_runtime,
            ui_runtime.presentation_id(),
            &window,
            close_handler.clone(),
        );
        // A window the widgets open answers its closes as the primary one does,
        // with the application's handler, and every window's widgets reach the
        // one table.
        let windows =
            windows::HostWindows::new(ui_runtime.id(), Rc::clone(&close_asks), close_handler);
        ui_runtime.widgets().set_windows(windows.windows());
        let failures = Rc::new(RefCell::new(Vec::new()));
        ui_runtime.set_frame_failure_detail(FrameFailureDetail::Verbatim);
        // No turn comes between two pumps, and a test sees no value waiting (ADR-0541 §3).
        ui_runtime.set_free_budget(flui_runtime::ui_runtime::FreeBudget::EVERYTHING);
        let recorded = Rc::clone(&failures);
        let mounts = windows.mount_watch();
        let paint_panics = KeptPaintPanics::default();
        let kept = paint_panics.clone();
        let destructor_panics = KeptDestructorPanics::default();
        let kept_destructors = destructor_panics.clone();
        ui_runtime.set_frame_failure_handler(Some(FrameFailureHandler::new(move |report| {
            if let Some(text) = dropped_frame_text(report) {
                recorded.borrow_mut().push(text);
            }
            kept.keep(report);
            kept_destructors.keep(report);
            mounts.witness(report);
        })));
        let activity = window.activity.as_ref().map(|activity| {
            let offered = activity.offer();
            drop(
                window
                    .host_bridge
                    .install_activity(Some(Rc::clone(&offered) as _)),
            );
            LiveActivity(offered)
        });
        let primary = HostWindow {
            id: ui_runtime.presentation_id(),
            window,
            accessibility,
            text_store_host,
        };
        Self {
            activity,
            ui_runtime_id: ui_runtime.id(),
            ui_runtime: Some(Box::new(ui_runtime)),
            fonts,
            clock,
            sink: HeadlessSink::new(surface.0, surface.1),
            open: vec![primary.clone()],
            primary,
            scripted,
            window_ids,
            embedded: Vec::new(),
            failures,
            paint_panics,
            destructor_panics,
            raises_contained_panics: true,
            presented: None,
            flush,
            flush_writes,
            close_asks,
            close_requests,
            close_vetoes,
            quit: QuitRequest::new(),
            quit_owed: false,
            session_end: Rc::default(),
            background_hold: false,
            session_end_releases: Rc::default(),
            text_sizing: None,
            windows,
            app_links: app_links::KitLinks::default(),
            unsettled_scratch: RefCell::new(None),
        }
    }

    /// [`ui_runtime`](Self::ui_runtime), to change.
    ///
    /// # Panics
    ///
    /// Once the host's last window closed, which retired it.
    fn ui_runtime_mut(&mut self) -> &mut UiRuntime {
        self.ui_runtime
            .as_deref_mut()
            .expect("a host whose last window closed has retired its UI runtime; `try_ui_runtime` answers None then")
    }

    /// Whether the host's last window closed, retiring its UI runtime as a
    /// real host does: what the UI runtime still held to answer ended as
    /// [`OwnerRetired`](flui_platform::capability::OwnerRetired), and a
    /// [`pump`](Self::pump) moves only time, the scenario, the writes and
    /// the background lanes, as [`time_to_next_frame`](Self::time_to_next_frame)
    /// and [`pump_until_settled`](Self::pump_until_settled) wait for. An entry
    /// that reaches the UI runtime (input, semantics, a window's attachment)
    /// panics on a retired host.
    #[must_use]
    pub fn is_retired(&self) -> bool {
        self.ui_runtime.is_none()
    }

    /// Report that the primary window's frame of `frame` reached the screen
    /// at `at`, on a display refreshing every `refresh` where it names a
    /// period, as a host's platform does (DXGI statistics,
    /// `wp_presentation_time`): the report names that frame
    /// ([`FramePresented::frame`](flui_platform::FramePresented::frame)), and
    /// the next [`pump`](Self::pump)'s frame request of the primary window
    /// carries it
    /// ([`FrameRequest::presented`](flui_platform::FrameRequest::presented)),
    /// which its frame clock keeps. Its time is on the event timeline input
    /// and frames are stamped on: the time since the [`clock`](Self::clock)
    /// started. A later report before that pump replaces it.
    ///
    /// Returns whether the report was made. As a real host reports only a
    /// frame it presented, a frame the sink did not present recently
    /// ([`HeadlessSink::last_presented`]) is not reported, and neither is any
    /// frame of a primary window whose capabilities say it reports no
    /// presentation (made without
    /// [`HeadlessWindow::with_presentation_reports`]).
    pub fn report_presented(
        &mut self,
        frame: flui_foundation::FrameEpoch,
        at: flui_platform::EventTime,
        refresh: Option<flui_platform::RefreshPeriod>,
    ) -> bool {
        if !self.primary.window.reports_presentation
            || !self.sink.presented(frame)
            || self.is_closed(self.primary_window())
        {
            return false;
        }
        let address = flui_foundation::PresentationAddress {
            ui_runtime_id: self.ui_runtime().id(),
            presentation_id: self.primary.id,
        };
        // The double draws on one surface, its first.
        let stamp = flui_foundation::FrameStamp::new(
            address,
            frame,
            flui_foundation::SurfaceGeneration::ZERO.next(),
        );
        let mut presented = flui_platform::FramePresented::new(stamp, at);
        if let Some(refresh) = refresh {
            presented = presented.refresh(refresh);
        }
        self.presented = Some(presented);
        true
    }

    /// Hand this UI runtime's window to `agent`'s hook, as a runner hands it a
    /// window it has installed. The window's first semantics tree is built
    /// by the next [`pump`](Self::pump); dropping the UI runtime closes the window,
    /// and the hook's handle to it answers `gone` from then on.
    ///
    /// Does nothing when the hook is not attached.
    #[must_use]
    pub fn with_dev_agent(self, agent: &mut HeadlessDevAgent) -> Self {
        agent.host.publish(self.ui_runtime(), self.primary.id);
        self
    }

    /// Hand `window`, which this host [opened](Self::open_window), to `agent`'s hook, as a
    /// runner hands each window it installs; closing it ([`Self::request_close`]) closes the
    /// hook's handle to it.
    ///
    /// Does nothing when the hook is not attached.
    ///
    /// # Panics
    ///
    /// If `window` was not opened by this host.
    pub fn serve_window(&self, window: HeadlessWindowId, agent: &mut HeadlessDevAgent) {
        let presentation = self.open_window_of(window).id;
        agent.host.publish(self.ui_runtime(), presentation);
    }

    /// Attach `view` as the UI runtime's root widget, the root view sized to the
    /// window. Like a `flui-app` runner, the host first wraps it in
    /// [`flui_widgets::app_root`] (Tab, Shift+Tab, the clipboard chords), and
    /// the UI runtime then wraps that in its root scopes (`GestureArenaScope`,
    /// `AnimationRegistryScope`, `FocusTreeRoot`, `MediaQuery`); the first
    /// [`pump`](Self::pump) builds, lays out and paints it.
    ///
    /// # Errors
    ///
    /// [`flui_view::__runtime::AttachError`] if a root is already attached.
    pub fn attach<V>(&self, view: &V) -> Result<(), flui_view::__runtime::AttachError>
    where
        V: flui_view::View + Clone + 'static,
    {
        self.attach_to(self.primary_window(), view)
    }

    /// The render objects whose paint panicked in the host's frames since the
    /// last take, oldest first, each reported once per streak (ADR-0478 §5):
    /// at most `PAINT_PANIC_REPORT_BOUND`, and those past it are counted only
    /// in the message a raise panics with.
    /// Taken, they are forgotten, and the next [`pump`](Self::pump) does not
    /// raise them: a test that expects a paint panic takes it.
    pub fn take_paint_panics(&mut self) -> Vec<PaintPanicSeen> {
        self.paint_panics.take()
    }

    /// Leaves a paint or destructor panic no test took to the scenario tester, which owns
    /// this host and raises it at its own verbs and its end: its mount pumps
    /// twice, and a pump that raised would fail the mount instead.
    pub(crate) fn raise_contained_panics_elsewhere(&mut self) {
        self.raises_contained_panics = false;
    }

    /// The removed views and render objects whose destructors panicked since the last take,
    /// oldest first, the first of each window's turn (ADR-0541 §4): at most sixteen. Such a
    /// panic fails no frame, so the next [`pump`](Self::pump) raises the first a test did not
    /// take.
    pub fn take_destructor_panics(&mut self) -> Vec<DestructorPanicSeen> {
        self.destructor_panics.take()
    }

    /// Raises the first paint panic, or else the first panic of a late destructor, that no test
    /// took.
    #[track_caller]
    pub(crate) fn raise_contained_panic(&self) {
        self.paint_panics.raise_first();
        self.destructor_panics.raise_first();
    }

    /// Advance the clock by `dt`, then run one frame through
    /// `UiRuntime::pump` at the new instant.
    ///
    /// The clock moves before the frame starts, once: a caller that catches
    /// a raised failure and pumps again with `Duration::ZERO` retries at the
    /// same instant.
    ///
    /// # Panics
    ///
    /// With a dropped-frame report the UI runtime made since the last pump, before
    /// this one frames or moves the clock; then with a render object's paint
    /// panic an earlier frame reported and no test took
    /// ([`Self::take_paint_panics`]) or a late destructor's
    /// ([`Self::take_destructor_panics`]); with the first dropped-frame
    /// report of this pump (a segment panic or a pipeline error the UI runtime
    /// contained), after the pump returned; or with a panic that unwound out
    /// of the pump when nothing was reported before it; after a frame that
    /// failed nothing, when a window's semantics publication found a mistake
    /// (an attribute its node's role does not support, several nodes that
    /// claim focus, a tree with a defect of its assembly or an edit it refused,
    /// a custom action without a label, or in debug
    /// builds siblings sharing an identifier), in every open window at once;
    /// a finding about the whole tree fails the first frame that shows it; a
    /// frame that failed otherwise drops its findings with it. See the
    /// [module docs](self#failures).
    pub fn pump(&mut self, dt: Duration) -> PumpOutcome {
        let pending = std::mem::take(&mut *self.failures.borrow_mut());
        if let Some(failure) = pending.into_iter().next() {
            panic!("{failure}");
        }
        if self.raises_contained_panics {
            self.raise_contained_panic();
        }
        let Turn {
            outcome,
            dropped,
            escaped,
            findings,
        } = self.turn(dt);
        if let Some(failure) = dropped {
            if let Some(payload) = escaped.into_payload() {
                tracing::error!(
                    first_failure = %failure,
                    "a panic unwound out of the pump or its answers after a contained frame \
                     failure; the contained failure is raised and the later panic is discarded"
                );
                // Destroyed under containment (ADR-0281).
                flui_foundation::panic::discard_payload(payload);
            }
            panic!("{failure}");
        }
        escaped.resume();
        assert!(
            findings.is_empty(),
            "the frame's semantics publication found errors, by presentation: \
             {findings:?}"
        );
        outcome
    }

    /// Advance the clock by `dt` and run one frame as [`Self::pump`] does, and go on past what
    /// failed in it, as the runner of a native app does: for a host that stands in for the app
    /// itself, whose agent reads the failures in the window's log.
    ///
    /// The UI runtime has logged a dropped frame, a paint panic and a destructor's by itself. A panic that unwound
    /// out of the turn, as a handler's does, is reported here as a contained callback panic
    /// ([`FrameFailureKind::CallbackPanic`]). The turn does not tell whose handler it was, so the
    /// primary window's log has it, whichever window it came from, and one of two in a turn. The
    /// author errors of the frame's semantics are traced.
    ///
    /// # Panics
    ///
    /// Resumes a panic of the turn that closed the primary window, whose log would have told it. The
    /// app this host stands in for is that window, and an app whose window breaks as it goes ends with
    /// the panic.
    pub fn pump_past_failures(&mut self, dt: Duration) -> PumpOutcome {
        let mut escaped = FirstPanic::new();
        let turn = escaped.contain(|| self.turn(dt)).unwrap_or_default();
        escaped.absorb(turn.escaped);
        // Told in the log, whether here or as they happened: the next frame has only its own.
        self.failures.borrow_mut().clear();
        drop(self.paint_panics.take());
        drop(self.destructor_panics.take());
        let ui_runtime = self
            .try_ui_runtime()
            .filter(|_| !self.is_closed(self.primary_window()));
        let Some(ui_runtime) = ui_runtime else {
            escaped.resume();
            return turn.outcome;
        };
        if let Some(payload) = escaped.held() {
            ui_runtime.report_contained_panic(
                flui_foundation::PresentationAddress {
                    ui_runtime_id: ui_runtime.id(),
                    presentation_id: ui_runtime.presentation_id(),
                },
                payload,
                escaped.held_location(),
            );
        }
        if !turn.findings.is_empty() {
            tracing::error!(
                findings = ?turn.findings,
                "the frame's semantics publication found errors, by presentation"
            );
        }
        turn.outcome
    }

    /// One turn of the hosted app: the clock moves by `dt`, the frame runs, and the agent's settled
    /// waits are answered. What failed is told, and nothing is raised.
    fn turn(&mut self, dt: Duration) -> Turn {
        // The scenario's changes due at the new instant apply before the
        // turn, so their answers settle in this pump.
        self.advance(dt);
        self.settle_lifecycle();
        // Background work runs before the frame, so an answer it posts
        // settles in this pump.
        self.scripted.background.drain_unless_held();
        if self.is_retired() {
            // The last window closed in an earlier turn or in this one's
            // settle: there is nothing left to frame.
            return Turn::default();
        }
        self.open_app_links();
        // A frame or mode a widget set reaches the UI runtime before the frame, as a
        // window system's state notice does. Walked by position rather than
        // over a collected list, so an idle pump asks nothing of the heap.
        let mut position = 0;
        let mut unheard = FirstPanic::new();
        while let Some(presentation) = self.presentation_at(position) {
            position += 1;
            if self
                .window_of(HeadlessWindowId(presentation))
                .take_unobserved()
            {
                let state = flui_runtime::owner::WindowObservation::State;
                unheard.contain(|| self.observe(presentation, state));
            }
            // The popups the window took away as it left the screen, after the
            // state that says why: each is reported, though one fails to hear.
            let native = self.window_of(HeadlessWindowId(presentation));
            let left = native.popups.borrow_mut().take_left();
            for popup in left {
                let gone = flui_platform::popup::PopupEvent::Dismissed(
                    flui_platform::popup::PopupDismissal::WindowChanged,
                );
                unheard.contain(|| self.ui_runtime().handle_popup(presentation, popup, gone));
            }
        }
        self.serve_native_views(&mut unheard);
        unheard.resume();
        // Each open presentation's texture frames ride the frames its scene
        // publishes, as each window's ride its raster host. Refreshed in place
        // by position, so an idle pump asks nothing of the heap.
        self.track_textures();
        // The frame is delivered as `HostInput::Frame` would be: every
        // window's vsync is the clock's reading, on the event timeline, so a
        // recording sees the frame where its deadlines fire.
        let vsync = self.event_now();
        let mut request = flui_platform::FrameRequest::new(vsync);
        if let Some(presented) = self.presented.take() {
            request = request.presented(presented);
        }
        // As a window system does, a window that cannot be seen is asked for no
        // frame, unless its timed frame request came due: this frame serves that
        // request, once, and only that frame of its own window serves the frame
        // a covered window owes its surface (ADR-0389).
        for window in &self.open {
            let served = window.window.serve_timed_frame(vsync);
            if served || window.window.state().is_seen() {
                self.ui_runtime().note_frame_request(window.id, request);
            }
        }
        let mut frame_clock = self.clock.clone();
        let Self {
            ui_runtime: Some(ui_runtime),
            sink,
            ..
        } = self
        else {
            unreachable!("BUG: a host that is not retired holds its UI runtime");
        };
        // The pump's own steps and the answers after them unwind into one
        // fold, in the order they ran, so the failures settle before the
        // first is resumed; a dropped-frame report the runtime contained is
        // raised ahead of both.
        let mut first_panic = FirstPanic::new();
        // As a runner's wake gate: a runtime whose frames are off (no window
        // seen) takes a background turn, unless a covered window owes its
        // surface a frame.
        let outcome = first_panic.contain(|| {
            if ui_runtime.runs_frames() {
                ui_runtime.pump(&mut frame_clock, sink)
            } else {
                ui_runtime.pump_background();
                PumpOutcome::default()
            }
        });
        // A frame whose lineage the pump renewed (a hot reload) takes its
        // presentation's texture updates now, from the registry its new
        // lineage names.
        self.track_textures();
        first_panic.contain(|| self.sink.claim_textures());
        self.place_native_views();
        self.serve_native_views(&mut first_panic);
        // A window whose root the turn attached is answered once its first
        // frame has built it.
        first_panic.contain(|| {
            let mut answers = FirstPanic::new();
            self.answer_mounted(&mut answers);
            answers.resume();
        });
        // As a raster host hands on its executor's report of tracks come to rest: the frame
        // presented last shows a track settled once the clock's tick reaches its settle time
        // (ADR-0439 §6). Its hooks' first panic follows the pump's own.
        first_panic.contain(|| self.settle_tracks());
        let first_failure = {
            let mut failures = self.failures.borrow_mut();
            let first = failures.first().cloned();
            failures.clear();
            first
        };
        // As a runner's owner delivery does at the end of each work item: the
        // text-sizing frontiers the frame asked for go to the provider, then
        // each covered window is asked for the frame it owes.
        self.serve_text_sizing();
        self.ask_owed_frames();
        // The OS drag sessions a deadline of the turn decided on (a long press that lifts) start now, as
        // a host's outermost callback starts them (ADR-0211 §7).
        first_panic.contain(|| {
            if let Some(ui_runtime) = self.try_ui_runtime() {
                ui_runtime.enter_pending_os_drags();
            }
        });
        // Once the turn's own steps are done, the list they leave answers the
        // agent's settled waits, on every outcome. A reply's waker is
        // contained by the reply itself; the rest of an answer pass can still
        // unwind (the wake it asks for frames a parked wait counts, a
        // subscriber of its events), and that panic stays behind the frame's
        // own failure.
        first_panic.contain(|| self.answer_settled());
        Turn {
            outcome: outcome.unwrap_or_default(),
            dropped: first_failure,
            escaped: first_panic,
            // Taken on every outcome: a failed frame's findings are its own.
            findings: self.take_semantics_findings(),
        }
    }

    /// The time the raster side samples the scene presented last at the clock's reading now;
    /// `None` before a scene stated a cadence.
    pub(crate) fn shown_at(&self) -> Option<flui_layer::TrackTime> {
        let now = flui_layer::TrackTime::from_nanos(self.event_now().as_nanos());
        Some(self.sink.cadence()?.tick_drawn_at(now))
    }

    /// Hands the UI runtime the sink's report that the frame presented last shows every
    /// track settled ([`HeadlessSink::cadence`]'s ticks reached the version's settle time),
    /// for each open window, as a raster host hands on its executor's report
    /// (`UiRuntime::settle_tracks`). A track is told only when it rests at the reported tick,
    /// so a window whose scene holds none, or holds one still moving, is told nothing.
    fn settle_tracks(&mut self) {
        let now = flui_layer::TrackTime::from_nanos(self.event_now().as_nanos());
        let Some(at) = self.sink.take_tracks_settled(now) else {
            return;
        };
        let addresses: Vec<flui_foundation::PresentationAddress> = self
            .open
            .iter()
            .map(|window| self.address(window.id))
            .collect();
        let Some(ui_runtime) = self.ui_runtime.as_mut() else {
            return;
        };
        for address in addresses {
            let _settled = ui_runtime.settle_tracks(address, at);
        }
    }

    /// Takes every open window's semantics findings from the frame that just
    /// ran ([`crate::take_semantics_findings`]), each beside its presentation;
    /// none once the last window closed and the UI runtime retired.
    /// Every pump takes them, whatever its outcome, so a finding is never
    /// reported against a later frame.
    fn take_semantics_findings(&self) -> SemanticsFindings {
        let Some(ui_runtime) = self.try_ui_runtime() else {
            return Vec::new();
        };
        self.open
            .iter()
            .filter_map(|window| {
                let pipeline = ui_runtime.probe().widgets(window.id).pipeline_owner()?;
                let findings = crate::take_semantics_findings(&pipeline);
                (!findings.is_empty()).then_some((window.id, findings))
            })
            .collect::<Vec<_>>()
    }

    /// Leave the next `frames` frames unshown for the reason `how` names, as
    /// a real surface does: those frames render, their tree stays
    /// uncommitted, and the UI runtime recovers as `how` says. Replaces what
    /// an earlier call left to come; `frames` of 0 shows every frame again.
    pub fn leave_unshown(&mut self, frames: u32, how: UnshownFrame) {
        self.sink.unshown = NonZeroU32::new(frames).map(|frames| (frames, how));
    }

    /// Run `f` inside the UI runtime's owner scope (its interaction lane, global
    /// key registry and post-frame lane), as every UI runtime entry point does.
    ///
    /// Crate-private, as is [`ui_runtime`](Self::ui_runtime): the UI runtime's frame entry
    /// points are the host's (ADR-0083 §2), and `flui-runtime` is not an
    /// embedder API, so a test reaches the UI runtime only through this host.
    pub(crate) fn enter<R>(&self, f: impl FnOnce(&UiRuntime) -> R) -> R {
        self.ui_runtime().enter(f)
    }

    /// Drops every frame of `window` while `fails` is set, as a panic in its
    /// Scene segment does: the pump raises the dropped frame, and the runtime
    /// marks the window for a repaint and arms its retry, so each attempt drops
    /// again without a new mark until `fails` clears. A test of a dropped
    /// frame's retry and backoff drives it, since a render object's paint
    /// panic drops no frame (ADR-0478).
    ///
    /// # Panics
    ///
    /// Once the host's last window closed, which retired its UI runtime.
    pub fn fail_frames_while(&self, window: HeadlessWindowId, fails: Rc<std::cell::Cell<bool>>) {
        self.ui_runtime().probe().fail_scene(window.0, fails);
    }

    /// Has the next patch of `window`'s scene leave the nodes it publishes over stale: the
    /// defect of the `Scene` seam a recomputation must name (ADR-0406 §3), which no render
    /// object can plant, since the scene takes what the tree painted.
    #[cfg(test)]
    pub(crate) fn plant_stale_scene(&self, window: HeadlessWindowId) {
        self.ui_runtime().probe().plant_stale_scene(window.0);
    }

    /// The hosted UI runtime.
    ///
    /// # Panics
    ///
    /// Once the host's last window closed, which retired it.
    pub(crate) fn ui_runtime(&self) -> &UiRuntime {
        self.try_ui_runtime().expect(
            "a host whose last window closed has retired its UI runtime; `try_ui_runtime` \
             answers None then",
        )
    }

    /// The hosted UI runtime, `None` once the host's last window closed.
    pub(crate) fn try_ui_runtime(&self) -> Option<&UiRuntime> {
        self.ui_runtime.as_deref()
    }

    /// The owner-local post-frame handle the UI runtime installed on its build
    /// owner: a callback scheduled through it runs in the post-frame phase
    /// after this presentation has coherent geometry. An incomplete frame
    /// retains it until repair; an ordinary host-frame callback uses the
    /// scheduler's unscoped lane instead.
    ///
    /// # Panics
    ///
    /// If the UI runtime installed no owner-local post-frame handle, which a
    /// UI runtime's presentation always does.
    #[must_use]
    pub fn post_frame_handle(&self) -> PostFrameHandle {
        self.ui_runtime()
            .widgets()
            .with_build_owner(|owner| owner.post_frame_handle().cloned())
            .expect("BUG: a ui_runtime's presentation installs its owner-local post-frame handle")
    }

    /// Ask the UI runtime for a frame, as a widget's `setState` would: the next
    /// [`pump`](Self::pump) runs the pipeline even with nothing dirty.
    pub fn request_frame(&self) {
        self.ui_runtime().request_redraw();
    }

    /// Apply application motion policy to this host's UI runtime and all its
    /// presentations. Existing animations observe it at the next frame;
    /// presentations opened later inherit it before their first root build.
    ///
    /// # Panics
    ///
    /// Propagates the first inherited-data or frame-request callback failure,
    /// after the runtime has committed the preference to its presentations.
    pub fn set_motion_override(&self, preference: flui_animation::MotionOverride) {
        self.enter(|runtime| runtime.set_motion_override(preference));
    }

    /// Adds the face in `bytes` to those text is shaped with, as an application that registers one does:
    /// the next frame lays its text out again.
    ///
    /// # Panics
    ///
    /// Where the bytes hold no face.
    #[track_caller]
    pub fn register_font(&self, bytes: &'static [u8]) {
        self.fonts
            .register_font(bytes)
            .expect("the bytes of a face");
        self.enter(UiRuntime::fonts_changed);
    }

    /// The clock the UI runtime reads: the frame time, the gesture-arena
    /// deadlines and the produce gate. It moves only through
    /// [`HostClock::advance`], [`advance`](Self::advance) and
    /// [`pump`](Self::pump), each of which applies the scenario's changes
    /// that fall due.
    #[must_use]
    pub fn clock(&self) -> &HostClock {
        &self.scripted.clock
    }

    /// Move the clock forward by `dt` without a frame, and apply every
    /// change of the host's [scenario](Self::scenario) due at the new
    /// instant, as time passing between two input events does. Every path of
    /// the host that moves time goes through it.
    pub fn advance(&self, dt: Duration) {
        self.scripted.clock.advance(dt);
    }

    /// Draws the frames the sink presents from now on through a renderer of `open`.
    pub(crate) fn draw_with(&mut self, open: window_renderer::OpenRenderer) {
        self.sink.draw_with(open);
    }

    /// The sink frames are submitted through.
    #[must_use]
    pub fn sink(&self) -> &HeadlessSink {
        &self.sink
    }

    /// Makes the sink report `counters` for the next frame it presents, as a
    /// sink over a raster backend reports what its inline frame cost
    /// ([`FrameSink::take_raster_counters`](flui_runtime::sink::FrameSink::take_raster_counters)).
    /// A frame left unshown keeps them for the next one presented.
    pub fn report_raster_counters(&mut self, counters: flui_foundation::RasterCounters) {
        self.sink.next_raster = Some(counters);
    }

    /// The window the UI runtime presents into.
    #[must_use]
    pub fn window(&self) -> &HeadlessWindow {
        &self.primary.window
    }

    /// The pull-model host the UI runtime's presentation speaks to, for a window
    /// built [`HeadlessWindow::with_text_store_host`].
    #[must_use]
    pub fn text_store_host(&self) -> Option<&Rc<RecordingTextStoreHost>> {
        self.primary.text_store_host.as_ref()
    }

    /// The scenario whose clock the host frames on and whose due changes
    /// each pump applies.
    #[must_use]
    pub fn scenario(&self) -> &Scenario {
        self.scripted.clock.scenario()
    }

    /// The clipboard the UI runtime hands its widgets.
    #[must_use]
    pub fn clipboard(&self) -> ScriptedClipboard {
        self.scripted.clipboard.clone()
    }

    /// The HTTP client the UI runtime hands its widgets: every request
    /// answers what the test scripted for its URL, and no request reaches the
    /// network. Registered only with this crate's `http` feature, as a
    /// runner registers HTTP only with its own.
    #[cfg(feature = "http")]
    #[must_use]
    pub fn http(&self) -> ScriptedHttp {
        self.scripted.http.clone()
    }

    /// The primary selection the UI runtime hands its widgets where the
    /// primary window's platform has one (Linux); elsewhere a widget is
    /// refused it, as on that platform, and what this double is told reaches
    /// nobody.
    #[must_use]
    pub fn primary_selection(&self) -> ScriptedPrimarySelection {
        self.scripted.primary_selection.clone()
    }
}

/// A window of a [`HeadlessHost`]: its primary one or one it
/// [opened](HeadlessHost::open_window).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HeadlessWindowId(PresentationId);

impl HeadlessWindowId {
    /// The presentation of the UI runtime that serves this window.
    pub(crate) const fn presentation_id(self) -> PresentationId {
        self.0
    }
}

/// The closes the windows' widgets asked for since the host's last turn, in
/// order, which the turn carries out as a runner's window queue does.
type CloseAsks = Rc<std::cell::RefCell<Vec<(PresentationId, flui_platform::CloseAsker)>>>;

/// What a frame's semantics publication found wrong, by presentation.
type SemanticsFindings = Vec<(PresentationId, Vec<flui_semantics::SemanticsDiagnostic>)>;

/// What came of one turn of a [`HeadlessHost`], and what failed in it.
#[derive(Default)]
struct Turn {
    outcome: PumpOutcome,
    /// The first dropped frame the UI runtime contained and reported, as its text.
    dropped: Option<String>,
    /// The first panic that unwound out of the turn, which nothing has reported.
    escaped: FirstPanic,
    findings: SemanticsFindings,
}

/// A window of a [`HeadlessHost`]: its presentation and what the host plays
/// for it.
#[derive(Clone)]
struct HostWindow {
    id: PresentationId,
    window: Rc<HeadlessWindow>,
    accessibility: Rc<HeadlessAccessibility>,
    text_store_host: Option<Rc<RecordingTextStoreHost>>,
}

/// The text a dropped-frame report raises with; `None` for a contained
/// recovery, which does not drop the frame.
fn dropped_frame_text(report: &FrameFailureReport) -> Option<String> {
    if report.disposition != FailureDisposition::FrameDropped {
        return None;
    }
    Some(match &report.kind {
        FrameFailureKind::SamplingPanic {
            first,
            blocking,
            message,
            ..
        } => match blocking {
            Some(blocking) => format!(
                "frame sampling panicked in {:?} ({:?}); publication blocked in {:?} ({:?}): {message}",
                first.stage, first.origin, blocking.stage, blocking.origin,
            ),
            None => format!(
                "frame sampling panicked in {:?} ({:?}): {message}",
                first.stage, first.origin,
            ),
        },
        FrameFailureKind::SegmentPanic { message, phase, .. } => {
            format!("frame segment panicked in {phase:?}: {message}")
        }
        FrameFailureKind::Pipeline { error } => format!("frame pipeline failed: {error}"),
        other => format!("frame dropped: {other:?}"),
    })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use flui_foundation::geometry::Size;
    use flui_layer::testing::{Present, RasterAdapter, RasterImage, RasterizeError, WindowFrame};
    use flui_painting::paint::TextureId;

    use super::window_renderer::OpenRenderer;
    use super::{HeadlessHost, HeadlessWindow};

    /// A renderer that draws nothing, lists the textures each frame gave it an image of, and panics
    /// in a frame with a texture while the flag is set.
    struct TexturesGiven {
        given: Rc<RefCell<Vec<Vec<TextureId>>>>,
        panics: Rc<Cell<bool>>,
    }

    impl Present for TexturesGiven {
        fn adapter(&self) -> RasterAdapter<'_> {
            RasterAdapter::new("none", "none", "none")
        }

        fn present(
            &mut self,
            frame: WindowFrame<'_>,
        ) -> Result<flui_foundation::RasterCounters, RasterizeError> {
            self.given
                .borrow_mut()
                .push(frame.textures.changed().collect());
            assert!(
                frame.textures.is_empty() || !self.panics.get(),
                "the device panicked"
            );
            Ok(flui_foundation::RasterCounters::default())
        }

        fn present_recorded(&mut self, frame: WindowFrame<'_>) -> Result<String, RasterizeError> {
            self.present(frame).map(|_| String::new())
        }

        fn kept(&self) -> Result<RasterImage, RasterizeError> {
            Err("it draws nothing".into())
        }
    }

    /// [`TexturesGiven`], which panics once as it is dropped while the flag is set.
    struct PanicsAsItGoes {
        given: TexturesGiven,
        panics: Rc<Cell<bool>>,
    }

    impl Present for PanicsAsItGoes {
        fn adapter(&self) -> RasterAdapter<'_> {
            self.given.adapter()
        }

        fn present(
            &mut self,
            frame: WindowFrame<'_>,
        ) -> Result<flui_foundation::RasterCounters, RasterizeError> {
            self.given.present(frame)
        }

        fn present_recorded(&mut self, frame: WindowFrame<'_>) -> Result<String, RasterizeError> {
            self.given.present_recorded(frame)
        }

        fn kept(&self) -> Result<RasterImage, RasterizeError> {
            self.given.kept()
        }
    }

    impl Drop for PanicsAsItGoes {
        fn drop(&mut self) {
            assert!(
                !self.panics.replace(false),
                "the device panicked as it went"
            );
        }
    }

    /// A dropped-frame report the UI runtime made between pumps (from input
    /// delivery, say) is raised by the next pump, before it frames or moves
    /// the clock, and only once.
    ///
    /// Fails against a pump that clears the buffer before it runs: the
    /// report is erased unseen and the pump returns normally.
    #[test]
    fn a_report_made_between_pumps_is_raised_by_the_next_pump() {
        let mut ui_runtime = HeadlessHost::new(HeadlessWindow::new(40, 24));
        ui_runtime
            .failures
            .borrow_mut()
            .push("frame dropped: reported between pumps".to_owned());
        let before = flui_foundation::MonotonicClock::now(ui_runtime.clock());

        let raised = flui_foundation::panic::catch(|| ui_runtime.pump(Duration::from_millis(16)))
            .expect_err("the leftover report is raised");

        assert_eq!(
            raised
                .payload()
                .downcast_ref::<String>()
                .map(String::as_str),
            Some("frame dropped: reported between pumps")
        );
        assert_eq!(
            flui_foundation::MonotonicClock::now(ui_runtime.clock()),
            before,
            "the raising pump did not move the clock"
        );
        let _outcome = ui_runtime.pump(Duration::ZERO);
    }

    /// A hot reload renews the window's scene lineage within the pump whose
    /// frame then publishes it: the frame still takes the window's texture
    /// frames, from the registry its new lineage names.
    ///
    /// Fails against a sink that looks its registry up only by the lineages
    /// read before the pump: the frame publishes without its texture frame. Fails too if the
    /// window's renderer, which drew the frame before its texture came, is not handed it.
    #[test]
    fn a_frame_in_a_lineage_a_reload_renewed_takes_its_texture_frames() {
        let mut host = HeadlessHost::new(HeadlessWindow::new(100, 100));
        let given = Rc::new(RefCell::new(Vec::new()));
        let opened = Rc::clone(&given);
        host.draw_with(OpenRenderer::new(move |_| {
            Ok(Box::new(TexturesGiven {
                given: Rc::clone(&opened),
                panics: Rc::default(),
            }))
        }));
        let registry = host
            .ui_runtime()
            .texture_registry(host.ui_runtime().presentation_id())
            .expect("the window's registry");
        let texture = registry.register().expect("a texture id");
        host.attach(&flui_widgets::Texture::new(texture.id()))
            .expect("root");
        let _ = host.pump(Duration::ZERO);
        let _ = host.pump(Duration::ZERO);
        let lineage = host.sink().version().expect("a version").id().lineage();

        texture.submit_frame(flui_painting::paint::Image::from_rgba8(
            1,
            1,
            vec![7, 7, 7, 255],
        ));
        host.ui_runtime()
            .command_sender()
            .request_reassemble()
            .expect("the inbox takes the reload");
        let _ = host.pump(Duration::ZERO);
        assert_ne!(
            host.sink().version().expect("a version").id().lineage(),
            lineage,
            "the reload renewed the lineage in this pump"
        );
        let taken: Vec<_> = host
            .sink()
            .textures()
            .frames
            .iter()
            .map(|(id, image)| {
                let pixels = image.content().pixel_bytes().expect("a frame is pixels");
                (*id, pixels[0])
            })
            .collect();
        assert_eq!(
            taken,
            [(texture.id(), 7)],
            "the frame rides the renewed lineage"
        );
        assert_eq!(
            given.borrow().last(),
            Some(&vec![texture.id()]),
            "the window's renderer is given it too"
        );
    }

    /// A renderer that panics in a frame raises from the pump, is not drawn over, and the one opened
    /// for the next frame is given the texture image the panicked frame had taken.
    ///
    /// Fails if the renderer that unwound stays the window's, whose next frame carries no texture. With
    /// a reload the panic is of the frame drawn again for its late textures.
    #[test]
    fn a_renderer_that_panicked_is_replaced_and_given_the_textures_again() {
        for reloads in [false, true] {
            let mut host = HeadlessHost::new(HeadlessWindow::new(100, 100));
            let given = Rc::new(RefCell::new(Vec::new()));
            let panics = Rc::new(Cell::new(false));
            let (opened, flag) = (Rc::clone(&given), Rc::clone(&panics));
            let count = Rc::new(Cell::new(0));
            let counted = Rc::clone(&count);
            host.draw_with(OpenRenderer::new(move |_| {
                counted.set(counted.get() + 1);
                Ok(Box::new(TexturesGiven {
                    given: Rc::clone(&opened),
                    panics: Rc::clone(&flag),
                }))
            }));
            let registry = host
                .ui_runtime()
                .texture_registry(host.ui_runtime().presentation_id())
                .expect("the window's registry");
            let texture = registry.register().expect("a texture id");
            host.attach(&flui_widgets::Texture::new(texture.id()))
                .expect("root");
            let _ = host.pump(Duration::ZERO);
            let _ = host.pump(Duration::ZERO);
            assert_eq!(count.get(), 1);

            texture.submit_frame(flui_painting::paint::Image::from_rgba8(
                1,
                1,
                vec![7, 7, 7, 255],
            ));
            if reloads {
                let reload = host.ui_runtime().command_sender().request_reassemble();
                reload.expect("the inbox takes the reload");
            }
            panics.set(true);
            let _ = flui_foundation::panic::catch(|| host.pump(Duration::ZERO))
                .expect_err("the renderer's panic is raised");
            assert!(host.sink().kept_image().expect("drawn").is_err());

            panics.set(false);
            // The frame drawn again was presented already, so no other is owed until one is asked.
            let reload = host.ui_runtime().command_sender().request_reassemble();
            reload.expect("the inbox takes the reload");
            for _ in 0..4 {
                let _ = host.pump(Duration::from_secs(1));
            }
            assert_eq!(count.get(), 2, "one renderer is opened after the panic");
            assert!(
                given
                    .borrow()
                    .iter()
                    .rev()
                    .take(2)
                    .any(|frame| *frame == [texture.id()]),
                "reloads: {reloads}, {:?}",
                given.borrow()
            );
        }
    }

    /// A renderer that panics as it goes, when the window has another size, raises from the pump:
    /// the frame's texture image is kept for the renderer opened next, and the window says why it
    /// has no image.
    ///
    /// Fails if the renderer of the old size is dropped before the frame's textures are kept.
    #[test]
    fn a_renderer_that_panics_as_it_goes_costs_no_texture() {
        let mut host = HeadlessHost::new(HeadlessWindow::new(100, 100));
        let given = Rc::new(RefCell::new(Vec::new()));
        let panics = Rc::new(Cell::new(false));
        let (opened, flag) = (Rc::clone(&given), Rc::clone(&panics));
        host.draw_with(OpenRenderer::new(move |_| {
            Ok(Box::new(PanicsAsItGoes {
                given: TexturesGiven {
                    given: Rc::clone(&opened),
                    panics: Rc::default(),
                },
                panics: Rc::clone(&flag),
            }))
        }));
        let registry = host
            .ui_runtime()
            .texture_registry(host.ui_runtime().presentation_id())
            .expect("the window's registry");
        let texture = registry.register().expect("a texture id");
        host.attach(&flui_widgets::Texture::new(texture.id()))
            .expect("root");
        let _ = host.pump(Duration::ZERO);
        let _ = host.pump(Duration::ZERO);

        texture.submit_frame(flui_painting::paint::Image::from_rgba8(
            1,
            1,
            vec![7, 7, 7, 255],
        ));
        let window = host.primary_window();
        host.set_logical_size(
            window,
            flui_platform::WindowExtent::try_new(Size::new(120.0, 90.0)).expect("a size"),
        );
        panics.set(true);
        let _ = flui_foundation::panic::catch(|| host.pump(Duration::ZERO))
            .expect_err("the renderer's panic is raised");
        let Some(Err(refused)) = host.sink().kept_image() else {
            panic!("the window has no image");
        };
        assert_eq!(refused, "the renderer panicked in the frame");

        given.borrow_mut().clear();
        let reload = host.ui_runtime().command_sender().request_reassemble();
        reload.expect("the inbox takes the reload");
        for _ in 0..4 {
            let _ = host.pump(Duration::from_secs(1));
        }
        assert_eq!(given.borrow().first(), Some(&vec![texture.id()]));
    }

    /// The kept tree holds what an adapter holds: a node an incremental
    /// update detaches from the root is dropped, not kept forever.
    ///
    /// Fails against a fold that only upserts: the detached node stays.
    #[test]
    fn a_detached_node_leaves_the_published_tree() {
        use accesskit::{Node, NodeId, Role, TreeId, TreeInfo, TreeUpdate};

        use super::PlatformAccessibility as _;

        let parent = |children: Vec<NodeId>| {
            let mut node = Node::new(Role::Window);
            node.set_children(children);
            node
        };
        let bridge = super::HeadlessAccessibility::default();
        bridge.publish(&TreeUpdate {
            nodes: vec![
                (NodeId(1), parent(vec![NodeId(2)])),
                (NodeId(2), Node::new(Role::Label)),
            ],
            tree: Some(TreeInfo::new(NodeId(1))),
            tree_id: TreeId::ROOT,
            focus: NodeId(1),
        });
        bridge.publish(&TreeUpdate {
            nodes: vec![
                (NodeId(1), parent(vec![NodeId(3)])),
                (NodeId(3), Node::new(Role::Label)),
            ],
            tree: None,
            tree_id: TreeId::ROOT,
            focus: NodeId(1),
        });

        let published = bridge.published.borrow();
        let mut ids: Vec<_> = published
            .as_ref()
            .expect("a tree was published")
            .nodes
            .iter()
            .map(|(id, _)| *id)
            .collect();
        ids.sort_unstable();
        assert_eq!(ids, [NodeId(1), NodeId(3)]);
    }

    #[test]
    fn headless_host_runs_on_two_mib_stack_thread() {
        let handle = std::thread::Builder::new()
            .name("flui-2mib-stack".into())
            .stack_size(2 * 1024 * 1024)
            .spawn(|| {
                let mut host = HeadlessHost::new(HeadlessWindow::new(80, 40));
                let _ = host.pump(Duration::from_millis(16));
            })
            .expect("spawn 2 MiB stack thread");
        handle
            .join()
            .expect("headless host completes within 2 MiB stack");
    }

    /// A callback of the scheduler's unscoped lane, which a dropped frame still runs, panics in the
    /// pump of that frame: the frame's failure is the one raised, and the next pump is healthy.
    #[test]
    fn a_contained_failure_is_raised_over_a_later_unscoped_callbacks() {
        let mut host = HeadlessHost::new(HeadlessWindow::new(40, 24));
        host.attach(&flui_widgets::SizedBox::new(40.0, 24.0))
            .expect("a fresh host has no root");
        let fails = Rc::new(Cell::new(true));
        host.fail_frames_while(host.primary_window(), Rc::clone(&fails));
        let calls = Rc::new(Cell::new(0));
        let called = Rc::clone(&calls);
        host.ui_runtime()
            .scheduler()
            .add_post_frame_callback(Box::new(move |_timing| {
                called.set(called.get() + 1);
                panic!("the callback failed");
            }));

        let raised = flui_foundation::panic::catch(|| host.pump(Duration::ZERO))
            .expect_err("the frame failed");
        let text = raised.text().unwrap_or_default();
        assert!(text.contains("frame segment panicked in Scene"), "{text}");
        assert!(!text.contains("the callback failed"), "{text}");
        assert_eq!(calls.get(), 1, "the callback ran in the failed frame");

        fails.set(false);
        let _repaired = host.pump_next_frame();
        assert_eq!(host.sink().submits(), 1);
        assert_eq!(calls.get(), 1);
    }
}
