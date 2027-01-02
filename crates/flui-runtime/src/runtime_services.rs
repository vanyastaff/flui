//! What a UI runtime resolves once when it is constructed: the services its host
//! hands it, its own scheduler and the handles derived from it, and a fresh
//! identity.

use std::fmt;
use std::num::NonZeroU32;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use flui_foundation::generation::Generation;
use flui_foundation::{PresentationAddress, PresentationId, UiRuntimeId};
use flui_layer::TrackTicks;
use flui_painting::{FontCollection, TextContext};
use flui_platform::transfer::drag::ProcessNonce;
use flui_platform::transfer::{DragTransport, NullDragTransport};
use flui_rendering::TextContextHandle;
use flui_scheduler::{ClockSource, OwnerFrame, UpdateScheduler};
use flui_view::__runtime::{FlushRegistry, OwnerNotify};
use flui_view::CloseReason;

/// What a host hands a [`UiRuntime`](crate::ui_runtime::UiRuntime) it builds: the
/// services the host owns and every UI runtime shares, as opposed to the
/// scheduler and identity each UI runtime makes for itself.
///
/// [`new`](Self::new) takes what every UI runtime needs; the `with_*` methods add
/// what a host may lack.
pub struct RuntimeHostServices<'a> {
    pub(crate) wake: Arc<dyn Fn() + Send + Sync>,
    pub(crate) owner_turn: Option<Arc<dyn Fn() + Send + Sync>>,
    pub(crate) needs_redraw: Arc<AtomicBool>,
    pub(crate) capabilities: crate::capability::CapabilityRegistry,
    pub(crate) fonts: &'a FontCollection,
    pub(crate) clock: ClockSource,
    pub(crate) preferences: Option<crate::owner::SystemPreferencesSnapshot>,
    pub(crate) data_transfer: Rc<dyn DragTransport>,
    pub(crate) process_nonce: ProcessNonce,
    pub(crate) flush_registry: Option<FlushRegistry>,
    pub(crate) close_vetoes: Vec<CloseReason>,
    pub(crate) composes_host_half: bool,
    pub(crate) floor_owed: Option<Rc<dyn Fn(PresentationAddress) -> bool>>,
    pub(crate) window_snapshot: Option<crate::snapshot::WindowSnapshotHandler>,
    pub(crate) track_ticks: Option<TrackTicksSource>,
    pub(crate) time_line_sink: Option<TimeLineSink>,
    pub(crate) render_owners: crate::render_owners::RenderOwners,
    pub(crate) tracks_in_frames: bool,
}

impl fmt::Debug for RuntimeHostServices<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RuntimeHostServices")
            .finish_non_exhaustive()
    }
}

impl<'a> RuntimeHostServices<'a> {
    /// The services every UI runtime needs.
    ///
    /// `wake` is the platform wake: it must deliver a wake to the owner's
    /// event loop without spawning a thread — in production
    /// `AppRuntime::frame_wake_callback()`. `needs_redraw` is a clone of
    /// that same runtime's flag (see `UiRuntime::needs_redraw`).
    ///
    /// `fonts` is the app's shared font collection; the UI runtime owns a
    /// `TextContext` built from it (ADR-0416 §3), which lives exactly as long
    /// as the UI runtime.
    ///
    /// `clock` is where the UI runtime reads time: its frame-time origin, every
    /// presentation's gesture-arena deadlines and its frame clock's produce
    /// gate. A host passes [`ClockSource::Platform`]; a headless test driver
    /// passes the [`ClockSource::Manual`] clock it advances by hand.
    #[must_use]
    pub fn new(
        wake: Arc<dyn Fn() + Send + Sync>,
        needs_redraw: Arc<AtomicBool>,
        fonts: &'a FontCollection,
        clock: ClockSource,
    ) -> Self {
        Self {
            wake,
            owner_turn: None,
            needs_redraw,
            capabilities: crate::capability::CapabilityRegistry::empty(),
            fonts,
            clock,
            preferences: None,
            data_transfer: Rc::new(NullDragTransport),
            process_nonce: ProcessNonce::mint(),
            flush_registry: None,
            close_vetoes: Vec::new(),
            composes_host_half: false,
            floor_owed: None,
            window_snapshot: None,
            track_ticks: None,
            time_line_sink: None,
            render_owners: crate::render_owners::RenderOwners::default(),
            tracks_in_frames: false,
        }
    }

    /// The services of a lib test whose render owners lease from `seals`, a table of its own
    /// (ADR-0565 §3).
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_render_seals(
        mut self,
        seals: &'static flui_foundation::generation::SealPool<flui_foundation::markers::Render>,
    ) -> Self {
        self.render_owners = crate::render_owners::RenderOwners::on(seals);
        self
    }

    /// How any thread asks the host for a turn of the owner that carries no
    /// frame. A window system gives a window nobody sees no frame, so while the
    /// runtime runs none its wake asks for this turn too, and the host answers
    /// it with
    /// [`RuntimeOperation::Background`](crate::owner::RuntimeOperation::Background)
    /// (ADR-0507). The runtime also asks for it when a pump leaves values that wait to be
    /// destroyed ([`OwnerHost::runtimes_to_free`](crate::owner::OwnerHost::runtimes_to_free),
    /// ADR-0541 §3), and whenever its frames go off or
    /// come back. Without it only the frame `wake` asks for is asked for: a
    /// host whose test pumps the runtime itself.
    #[must_use]
    pub fn with_owner_turn(mut self, owner_turn: Arc<dyn Fn() + Send + Sync>) -> Self {
        self.owner_turn = Some(owner_turn);
        self
    }

    /// The providers every presentation of the UI runtime acquires platform
    /// capabilities from (`ctx.capability::<C>()`, ADR-0152). Without it every
    /// acquisition answers `NotRegistered`.
    #[must_use]
    pub fn with_capabilities(mut self, registry: crate::capability::CapabilityRegistry) -> Self {
        self.capabilities = registry;
        self
    }

    /// The platform's one data-transfer source, which this runtime's drag
    /// sessions answer the OS through (ADR-0211). Without it the runtime sees
    /// no OS drag.
    #[must_use]
    pub fn with_data_transfer(mut self, source: Rc<dyn DragTransport>) -> Self {
        self.data_transfer = source;
        self
    }

    /// The nonce of the platform instance this runtime runs in, shared by every
    /// runtime of the host so a drag between them is known to be in-process.
    /// Without it the runtime mints its own, and no other runtime recognizes
    /// its drags as in-process.
    #[must_use]
    pub fn with_process_nonce(mut self, nonce: ProcessNonce) -> Self {
        self.process_nonce = nonce;
        self
    }

    /// The host's flush registry, which every presentation of the UI runtime
    /// hands the `Persisted` documents of its widgets. The host keeps the
    /// registry's `FlushHost` outside every UI runtime and writes what was
    /// published when the application or the session ends. Without it a
    /// document publishes nowhere.
    #[must_use]
    pub fn with_flush_registry(mut self, registry: FlushRegistry) -> Self {
        self.flush_registry = Some(registry);
        self
    }

    /// The reasons the platform lets the application refuse a close for:
    /// every presentation's close guard holds a close for these and lets
    /// every other one through. Without it no close is refused.
    #[must_use]
    pub fn with_close_vetoes(mut self, vetoes: &[CloseReason]) -> Self {
        self.close_vetoes = vetoes.to_vec();
        self
    }

    /// The host gathers its half of what keeps the application from being idle and hands the
    /// whole list to [`UiRuntime::answer_settled`](crate::ui_runtime::UiRuntime::answer_settled)
    /// after every turn (ADR-0400 §3): only that call answers a wait that reads settledness, a
    /// wait's timeout and the idle end, and every answer counts both halves
    /// (`SettleScope::Complete`). Without it the runtime answers them itself at the end of each
    /// turn from its half alone, never idle (`SettleScope::RuntimeOnly`). Fixed for the
    /// runtime's lifetime.
    #[must_use]
    pub fn composes_host_half(mut self) -> Self {
        self.composes_host_half = true;
        self
    }

    /// Whether the host owes the in-flight floor of a presentation, by its address (ADR-0305
    /// §5): `false` where its raster side has settled every frame it holds of that window and
    /// asked the window for the frame that drains them, which the window's own host delivers.
    /// The runtime's wake ([`UiRuntime::next_wake`](crate::ui_runtime::UiRuntime::next_wake))
    /// and its half of what keeps the application from being idle
    /// ([`UiRuntime::unsettled`](crate::ui_runtime::UiRuntime::unsettled)) both read it, so the
    /// two cannot disagree. Called on the owner thread, reading the host's own state only.
    /// Without it every floor is owed.
    #[must_use]
    pub fn with_floor_owed(
        mut self,
        floor_owed: impl Fn(PresentationAddress) -> bool + 'static,
    ) -> Self {
        self.floor_owed = Some(Rc::new(floor_owed));
        self
    }

    /// Installs the host's count of the ticks the raster side drew a window's motion tracks at,
    /// by its presentation's address, for `perf.stop` ([`TrackTicks`]). It is read as a span
    /// begins and as it ends, on the owner thread. Without it a report has no
    /// ticks.
    #[must_use]
    pub fn with_track_ticks(
        mut self,
        ticks: impl Fn(PresentationAddress) -> Option<TrackTicks> + 'static,
    ) -> Self {
        self.track_ticks = Some(Rc::new(ticks));
        self
    }

    /// Installs the host's out-of-frame time-line sync hook for a presentation (ADR-0603 §3):
    /// tells the raster slot whether to keep frame timings (`keep`) and drains any ready
    /// [`FrameTiming`](flui_foundation::FrameTiming) sets into `into`, returning how many sets
    /// were dropped by inbox overflow before this drain. Called on `perf.start`, `perf.read`,
    /// and `perf.stop` so idle windows drain tail frames and disable engine timing immediately.
    #[must_use]
    pub fn with_time_line_sink(
        mut self,
        sync: impl Fn(PresentationAddress, bool, &mut Vec<flui_foundation::FrameTiming>) -> u64
        + 'static,
    ) -> Self {
        self.time_line_sink = Some(Rc::new(sync));
        self
    }

    /// Has the frames of this runtime move the motion tracks of its scenes (ADR-0554 §4): the host
    /// draws a frame when it likes and has no clock beside it, so while a track is on its way each
    /// frame publishes the scene again, painting nothing, and hit tests read the tracks where the
    /// frame drawn last left them. Without it the raster side moves them between frames, or the
    /// sink does in [`FrameSink::draw_tracks`](crate::sink::FrameSink::draw_tracks).
    #[must_use]
    pub fn with_tracks_in_frames(mut self) -> Self {
        self.tracks_in_frames = true;
        self
    }

    /// Installs the host's live window snapshot handler for `window.screenshot`
    /// (ADR-0472 §4). Without it (for example on the headless host),
    /// `window.screenshot` answers `not_supported`.
    #[must_use]
    pub fn with_window_snapshot(
        mut self,
        handler: impl Fn(
            PresentationAddress,
            Option<flui_foundation::geometry::DeviceRect>,
            crate::snapshot::WindowSnapshotCallback,
        ) + 'static,
    ) -> Self {
        self.window_snapshot = Some(Rc::new(handler));
        self
    }

    /// Seed this runtime from the same host's latest accepted observation.
    /// First root construction observes this revision; queued older revisions
    /// cannot replace it after the runtime is installed.
    #[must_use]
    pub fn with_preferences(
        mut self,
        preferences: crate::owner::SystemPreferencesSnapshot,
    ) -> Self {
        self.preferences = Some(preferences);
        self
    }
}

/// What [`UiRuntime`](crate::ui_runtime::UiRuntime)'s constructors need to wire it
/// up: the host's services, plus a fresh, UI runtime-owned [`UpdateScheduler`] —
/// the strong root — and the [`OwnerFrame`] made for that SAME scheduler, the
/// only strong owner of the UI runtime's owner-local post-frame callbacks and async
/// tasks (ADR-0136 §2). Resolved once, here, so the UI runtime's own source reaches
/// no process-global scheduler.
pub(crate) struct RuntimeServices {
    pub(crate) preferences: Option<crate::owner::SystemPreferencesSnapshot>,
    pub(crate) owner_frame: OwnerFrame,
    pub(crate) scheduler: UpdateScheduler,
    /// The platform wake the UI runtime's scheduler, presentations and command
    /// sender fire: the host's own, and its owner turn while no frame runs
    /// ([`wake_with_turn`]).
    pub(crate) wake: Arc<dyn Fn() + Send + Sync>,
    /// The host's owner turn ([`RuntimeHostServices::with_owner_turn`]).
    pub(crate) owner_turn: Option<Arc<dyn Fn() + Send + Sync>>,
    /// The host's redraw flag, which `wake` also sets.
    pub(crate) needs_redraw: Arc<AtomicBool>,
    /// The providers every presentation of this UI runtime acquires platform
    /// capabilities from (ADR-0152).
    pub(crate) capabilities: crate::capability::CapabilityRegistry,
    /// Where the UI runtime reads time: its frame-time origin, and every
    /// presentation's gesture arena and frame clock.
    pub(crate) clock: ClockSource,
    /// The UI runtime's text service (ADR-0416 §3): one per UI runtime, built from the
    /// app's [`FontCollection`] and dropped with the UI runtime. Every
    /// presentation's pipeline holds a clone of the handle and lends the
    /// context to its layout (ADR-0416 §3).
    pub(crate) text: TextContextHandle,
    /// The platform's data-transfer source, for drag sessions.
    pub(crate) data_transfer: Rc<dyn DragTransport>,
    /// The platform instance's nonce, naming this runtime's drags.
    pub(crate) process_nonce: ProcessNonce,
    /// What every presentation closes and persists through.
    pub(crate) close: CloseServices,
    /// Whether the host answers settledness ([`RuntimeHostServices::composes_host_half`]).
    pub(crate) composes_host_half: bool,
    /// Which in-flight floors the host owes ([`RuntimeHostServices::with_floor_owed`]).
    pub(crate) floor_owed: Option<Rc<dyn Fn(PresentationAddress) -> bool>>,
    /// Live window snapshot handler ([`RuntimeHostServices::with_window_snapshot`]).
    pub(crate) window_snapshot: Option<crate::snapshot::WindowSnapshotHandler>,
    /// The ticks of a window's motion tracks ([`RuntimeHostServices::with_track_ticks`]).
    pub(crate) track_ticks: Option<TrackTicksSource>,
    /// Out-of-frame time-line sync ([`RuntimeHostServices::with_time_line_sink`]).
    pub(crate) time_line_sink: Option<TimeLineSink>,
    /// Where the runtime's render owners lease (ADR-0565 §3).
    pub(crate) render_owners: crate::render_owners::RenderOwners,
    /// Whether frames move the motion tracks ([`RuntimeHostServices::with_tracks_in_frames`]).
    pub(crate) tracks_in_frames: bool,
}

/// The count [`RuntimeHostServices::with_track_ticks`] installs.
pub(crate) type TrackTicksSource = Rc<dyn Fn(PresentationAddress) -> Option<TrackTicks>>;

/// The out-of-frame time-line sync [`RuntimeHostServices::with_time_line_sink`] installs.
pub(crate) type TimeLineSink =
    Rc<dyn Fn(PresentationAddress, bool, &mut Vec<flui_foundation::FrameTiming>) -> u64>;

impl RuntimeServices {
    /// Builds a brand-new `UpdateScheduler` for a UI runtime about to be
    /// constructed, beside the `host`'s services. Every `UiRuntime`
    /// constructor calls this instead of reaching for a process-global
    /// scheduler — each UI runtime gets its OWN strong root, torn down when the
    /// UI runtime drops — and its own [`TextContext`] over the host's fonts, so a
    /// face registered on the collection reaches this UI runtime as it reaches
    /// every other.
    pub(crate) fn construct(host: RuntimeHostServices<'_>) -> Self {
        let RuntimeHostServices {
            wake,
            owner_turn,
            needs_redraw,
            capabilities,
            fonts,
            clock,
            preferences,
            data_transfer,
            process_nonce,
            flush_registry,
            close_vetoes,
            composes_host_half,
            floor_owed,
            window_snapshot,
            track_ticks,
            time_line_sink,
            render_owners,
            tracks_in_frames,
        } = host;
        // Frame times come from `clock`, so the scheduler measures frames on it.
        let scheduler = flui_scheduler::SchedulerBuilder::new()
            .clock(clock.clone())
            .build();
        let wake = match &owner_turn {
            Some(owner_turn) => wake_with_turn(wake, Arc::clone(owner_turn), &scheduler),
            None => wake,
        };
        let close = CloseServices::new(flush_registry, &close_vetoes, Arc::clone(&wake));
        Self {
            owner_frame: OwnerFrame::try_new(&scheduler)
                .expect("BUG: a fresh scheduler has no owner frame"),
            scheduler,
            wake,
            owner_turn,
            needs_redraw,
            capabilities,
            clock,
            preferences,
            text: TextContextHandle::new(TextContext::new(fonts)),
            data_transfer,
            process_nonce,
            close,
            composes_host_half,
            floor_owed,
            window_snapshot,
            track_ticks,
            time_line_sink,
            render_owners,
            tracks_in_frames,
        }
    }
}

/// The wake of a UI runtime whose host gives its owner turns: the frame `wake`
/// asks for and, while `scheduler`'s frames do not run, a turn of the owner,
/// since the window system may hold that frame until the window is seen again.
///
/// The work a wake is for was queued before it, so it asks after `wake` and
/// reads the frames last ([`FrameWaker::frames_run`](flui_scheduler::FrameWaker::frames_run)).
fn wake_with_turn(
    wake: Arc<dyn Fn() + Send + Sync>,
    owner_turn: Arc<dyn Fn() + Send + Sync>,
    scheduler: &UpdateScheduler,
) -> Arc<dyn Fn() + Send + Sync> {
    let frames = scheduler.frame_waker();
    Arc::new(move || {
        wake();
        if !frames.frames_run() {
            owner_turn();
        }
    })
}

/// Monotonic incarnation counter: every successfully constructed UI runtime gets
/// a fresh `UiRuntimeId` generation, so a recreated UI runtime never compares equal
/// to its predecessor.
static NEXT_INCARNATION: AtomicU32 = AtomicU32::new(1);

/// Mints a fresh, process-unique `(UiRuntimeId, PresentationId)` pair. Slot 0 is
/// the single-window slot; a multi-window registry would mint other slots.
pub(crate) fn next_identity() -> (UiRuntimeId, PresentationId) {
    next_identity_with_counter(&NEXT_INCARNATION)
}

fn next_identity_with_counter(counter: &AtomicU32) -> (UiRuntimeId, PresentationId) {
    let incarnation = counter
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
            // Zero is permanent exhaustion; `Generation::LAST` is the last
            // generation minted, and the step after it stores zero.
            let generation = Generation::try_from(NonZeroU32::new(current)?).ok()?;
            Some(generation.next().map_or(0, Generation::as_u32))
        })
        .expect("BUG: ui_runtime incarnation space exhausted");
    let generation = NonZeroU32::new(incarnation)
        .and_then(|incarnation| Generation::try_from(incarnation).ok())
        .expect("BUG: the counter holds only a generation it admitted, or zero");
    (
        UiRuntimeId::new_gen(0, generation),
        PresentationId::new_gen(0, generation),
    )
}

#[test]
#[cfg(test)]
fn exhausted_incarnations_never_alias_previous_ui_runtimes() {
    // A local counter reaches an otherwise impractical failure boundary without
    // changing the process-global identity source used by unrelated ui_runtime tests.
    let counter = AtomicU32::new(Generation::LAST.as_u32() - 1);
    let (before_last, before_last_presentation) = next_identity_with_counter(&counter);
    let (last, last_presentation) = next_identity_with_counter(&counter);
    assert_ne!(before_last, last);
    assert_ne!(before_last_presentation, last_presentation);
    for _ in 0..3 {
        assert!(flui_foundation::panic::catch(|| next_identity_with_counter(&counter)).is_err());
    }
    let fresh = AtomicU32::new(1);
    let (ui_runtime, presentation) = next_identity_with_counter(&fresh);
    assert_ne!(ui_runtime, last);
    assert_ne!(presentation, last_presentation);
}

/// What a UI runtime hands each presentation for closing and persisting: the
/// host's flush registry, the reasons a close may be refused for, and the one
/// channel through which every presentation's close guard tells the owner it
/// has something to settle.
#[derive(Clone)]
pub(crate) struct CloseServices {
    pub(crate) flush_registry: Option<FlushRegistry>,
    pub(crate) vetoes: Arc<[CloseReason]>,
    pub(crate) notify: OwnerNotify,
    /// Set by `notify`, taken by the owner's next settle.
    pub(crate) settle_owed: Arc<AtomicBool>,
}

impl CloseServices {
    /// Services whose guards signal the owner through the platform `wake`.
    pub(crate) fn new(
        flush_registry: Option<FlushRegistry>,
        vetoes: &[CloseReason],
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let settle_owed = Arc::new(AtomicBool::new(false));
        let owed = Arc::clone(&settle_owed);
        // The owner settles on its next turn, which the wake brings; a wake
        // the loop no longer takes leaves the flag set, and nothing is lost.
        let notify = OwnerNotify::new(move |_| {
            owed.store(true, Ordering::Release);
            wake();
            Ok(())
        });
        Self {
            flush_registry,
            vetoes: vetoes.into(),
            notify,
            settle_owed,
        }
    }
}
