//! `UiRuntime` — the owner-affine UI-session composition root.
//!
//! One UI runtime, one owner: the runtime is the single logical owner of a
//! window's UI state and is structurally `!Send + !Sync`. Everything that
//! crosses a thread boundary does so as a typed [`UiCommandSender`]
//! capability feeding a **bounded** inbox, whose contents the owner commits
//! **only while the scheduler phase is Idle** — at frame boundaries, never
//! inside the frame transaction. This is the generalization of the
//! `RebuildHandle`/`RenderInvalidationHandle` pattern: enqueue-and-wake, never
//! touch the tree.
//!
//! # Coexistence
//!
//! Singleton retirement is complete: every service a `UiRuntime` consumes
//! (widgets binding, gesture arena, focus tree, scheduler) is owned by the
//! UI runtime itself, resolved once at construction (`RuntimeServices::construct`,
//! `runtime.rs`) rather than reached ambiently. There is no process-global
//! graph left to alias, so nothing enforces at-most-one instance any more —
//! any number of UI runtimes may be constructed and driven concurrently, on one
//! thread or several (see `dropping_ui_runtime_a_cannot_wake_ui_runtime_b` and
//! `two_ui_runtimes_two_threads_no_shared_state` in the tests). Each incarnation
//! still gets a fresh generational [`UiRuntimeId`], so results stamped for a
//! dead runtime are droppable by identity, not by convention.

mod application_locales;
mod display;
pub use display::DEFAULT_REFRESH_PERIOD;
pub(crate) mod preferences;
pub(crate) mod text_preparation;
pub use text_preparation::{TextSizingSettlement, TextSizingWork};
mod presentation_factory;
pub use presentation_factory::{AssemblyRefusal, PresentationFactory, RefusedAssembly};
mod presentation_lifecycle;
pub use freeing::{FreeBudget, Freed};
use presentation_lifecycle::HostLifecycle;
pub use presentation_lifecycle::SettledCloses;

pub use crate::occluded_frame::OwedFrameRequest;

use std::cell::{Cell, RefCell};
use std::marker::PhantomData;
#[cfg(test)]
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::Arc;
#[cfg(any(test, feature = "testing"))]
use std::sync::atomic::AtomicU64;
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(test)]
use crate::sink::SubmitVerdict;
use crossbeam_channel::Receiver;
#[cfg(test)]
use flui_foundation::PresentationId;
use flui_foundation::UiRuntimeId;
#[cfg(test)]
use flui_foundation::geometry::Size;
use flui_foundation::panic::FirstPanic;
use flui_interaction::pointer::InteractionLane;
#[cfg(test)]
use flui_platform::{PlatformInput, PlatformWindow};
#[cfg(test)]
#[cfg(test)]
use flui_rendering::constraints::BoxConstraints;
#[cfg(test)]
use flui_scheduler::SchedulerPhase;
use flui_scheduler::{OwnerFrame, UpdateScheduler};
use flui_view::__runtime::{BuildInProgress, GlobalKeyScope};

#[cfg(test)]
use super::frame_failure::{FailureDisposition, FrameFailureKind, SegmentPhase};
use super::frame_failure::{FrameFailureDetail, FrameFailureHandler};
use super::presentation_forest::PresentationForest;

/// Default bound of the owner inbox, matching the pipeline dirty-channel
/// precedent (`DEFAULT_DIRTY_CHANNEL_CAPACITY`)). Observable at
/// runtime via `UiCommandSender::capacity`; not part of the public API.
const DEFAULT_COMMAND_CAPACITY: usize = 256;

/// How many consecutive frames a presentation will re-arm after the backend
/// produced content it could not put on screen at the display rate; past it, each further attempt
/// waits out the dropped-frame backoff (ADR-0335 §2).
///
/// A frame lost this way cannot be recovered by waiting: the pipeline
/// consumed the work that produced it, so the scene would never be redrawn —
/// hence the retry. But the retry re-dirties the presentation on every
/// attempt, so an *unbounded* one is a self-sustaining repaint loop paced by
/// the runner's fallback gate (~9.5 ms, ~105 Hz). This bound is what separates
/// riding out a transient from spinning on a permanently unavailable
/// drawable.
///
/// Chosen against measurement, not intuition. Across six cold starts of the
/// native macOS backend with the drawable withdrawn at first paint, the
/// transient took 2, 2 and 3 consecutive attempts on the three runs that
/// carry this cap, and 12 (~132 ms) on the coldest, the run that motivated
/// the retention in the first place. 128 sits ~10x above the worst observed
/// (~1.2 s at the same pace), which is the direction to err: too generous
/// costs one bounded burst of wasted frames on a surface that never comes
/// back, while too tight reintroduces the blank window this bound exists to
/// sit behind. On the runs measured with the cap in place it never engaged —
/// `streak` peaked at 3 — so it is a backstop against the pathological case,
/// not a limit the ordinary transient touches.
///
/// Exhausting the budget does not park the frame. The streak is per-presentation and stays above
/// the budget until a frame presents or finds no damage, so the attempts past it wait out the
/// backoff, which doubles to one second, instead of opening a new burst: a surface that returns
/// shows the tree within a second, and one that never does costs a paint per second. A window
/// shown again after it was hidden starts a new budget (`UiRuntime::set_presentation_hidden`).
const MAX_NOT_SHOWN_RETRIES: u32 = 128;

mod agent;
mod agent_audit;
mod agent_dialog;
mod agent_emulation;
mod agent_environment;
mod agent_events;
mod agent_gesture;
mod agent_held;
mod agent_input;
mod agent_inspect;
mod agent_journal;
mod agent_layout;
mod agent_lease;
mod agent_log;
mod agent_perf;
mod agent_record;
mod agent_scroll;
mod agent_serve;
mod agent_side;
mod agent_stability;
mod agent_step;
mod agent_surfaces;
mod agent_trail;
mod agent_typing;
mod agent_wait;
mod attach;
mod commands;
mod construct;
mod embedded_surfaces;
mod frame;
mod frame_clock;
mod frame_wait;
mod freeing;
mod input;
mod late_fault;
mod navigation;
pub(crate) mod popups;
mod presentations;
mod pump;
mod recording;
mod sampling;
mod settlement;
mod tracks;
mod unsettled;
pub use unsettled::TurnDue;

pub use crate::runtime_services::RuntimeHostServices;
pub(crate) use agent::AgentError;
pub(crate) use agent::{DevAgentSlot, PendingActRead};
pub(crate) use agent_events::{EventHub, FrameCut, SettledFrame, WINDOW_EVENTS};
pub(crate) use agent_held::{HeldAct, HeldActs};
pub(crate) use agent_input::injected_pointers;
pub(crate) use agent_input::{Abandoned as AbandonedInput, AgentInput};
pub(crate) use agent_inspect::{PendingLayerRead, StagedLayerRead, deliver_each};
pub(crate) use agent_perf::FrameFact;
pub use agent_record::{NativeForms, NativeLines};
pub(crate) use agent_serve::window_answers;
pub(crate) use agent_side::AgentSide;
pub(crate) use agent_stability::AgentStability;
pub(crate) use agent_trail::read as read_trail;
pub(crate) use agent_wait::PendingWait;
pub use commands::{CommandSendError, DrainReport, UiCommand, UiCommandSender};
pub use embedded_surfaces::EmbedSurfaceError;
use input::FocusCoordinator;
pub(crate) use input::begins_contact;
pub(crate) use presentations::start_os_drags;
pub(crate) use settlement::{IN_FLIGHT_FLOOR, PendingFrame};

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// Errors constructing a [`UiRuntime`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum UiRuntimeError {
    /// The owner-local interaction lane could not be created.
    #[error("failed to create the ui_runtime interaction lane: {0}")]
    InteractionLane(#[from] flui_interaction::pointer::InteractionDispatchError),
    /// The device pixel ratio is outside the range a screen can have
    /// (`DevicePixelRatio::MIN..=MAX`).
    #[error(
        "device pixel ratio {} is outside the range a screen can have",
        f64::from_bits(*bits)
    )]
    PixelRatio {
        /// The refused ratio, as [`f64::to_bits`] gives it, so the error stays
        /// `Eq`.
        bits: u64,
    },
    /// The render id domain's table leased the primary presentation's owner no seal
    /// (ADR-0565 §3).
    #[error("the UI runtime's render owner was refused: {0}")]
    RenderOwners(flui_foundation::generation::SealRefused),
}

// ---------------------------------------------------------------------------
// Runtime
// ---------------------------------------------------------------------------

/// The independent UI owner: hosts presentations, receives the inbox, drains
/// it at Idle, and is structurally confined to its construction thread.
///
/// `!Send + !Sync` by construction (raw-pointer `PhantomData` marker) — the
/// compiler, not convention, keeps the owner on its thread. Cross-thread
/// access goes through [`UiCommandSender`] only.
pub struct UiRuntime {
    id: UiRuntimeId,
    preferences: RefCell<Option<crate::owner::SystemPreferencesSnapshot>>,
    motion_override: Cell<flui_animation::MotionOverride>,
    /// The languages the application's package declares, which every
    /// presentation's media query repeats.
    application_locales: RefCell<Option<std::sync::Arc<[flui_platform::Locale]>>>,
    /// The factory that renders a recovered failure in every presentation of
    /// this UI runtime, `None` for the default `ErrorView`. Applied to a
    /// presentation's `BuildOwner` when it is installed, and to every
    /// installed one when it changes.
    error_view_builder: Cell<Option<flui_view::ErrorViewBuilder>>,
    /// The URLs the application declares it opens, which [`Self::open_url`]
    /// admits; none until the runner sets them.
    open_declarations: Cell<flui_view::navigation::OpenDeclarations>,
    /// The origin of the page the application runs in on the web, whose URLs
    /// [`Self::open_url`] admits beside the declarations; `None` elsewhere.
    page_origin: RefCell<Option<flui_view::navigation::OpenedUrl>>,
    geometry_turn: std::rc::Rc<RefCell<Option<Vec<flui_foundation::PresentationId>>>>,
    /// The UI runtime's owner-local frame state — its post-frame queue and its
    /// async tasks — of which the UI runtime is the only strong owner (ADR-0136
    /// §2). Every frame drive passes it; teardown retires it in `Drop`, on
    /// the owner thread, before resuming any earlier failure.
    owner_frame: OwnerFrame,
    /// Owner-local interaction callback storage, activated with the UI runtime scope.
    interaction_lane: InteractionLane,
    /// The drag-and-drop sessions of this UI runtime and the OS drags delivered
    /// to its presentations (ADR-0211). One per runtime, not per presentation:
    /// a drag's value is redeemed by any presentation of its own runtime.
    drag: flui_interaction::drag::DragOwner,
    /// This UI runtime's cross-tree `GlobalKey` uniqueness domain (ADR-0043 §1),
    /// installed into every presentation's `BuildOwner` at assembly time
    /// (`PresentationState::new`). Retained here (not just handed off once)
    /// so a later-installed presentation can share the same scope: both
    /// [`Self::assemble_presentation`] (production) and its
    /// `install_second_presentation_for_test`
    /// counterpart (the isolation test suite) read it back to assemble a
    /// second presentation sharing this exact scope.
    global_key_scope: GlobalKeyScope,
    /// Which presentation's build is running, shared with every presentation's
    /// `BuildOwner` so a signal write is refused while any window of this
    /// runtime builds (ADR-0074).
    build_in_progress: BuildInProgress,
    /// The insertion-ordered set of UI-owner presentation domains this UI runtime
    /// hosts (ADR-0043 §1 — `PresentationForest`). Production topology
    /// allows any number of presentations per UI runtime; see
    /// [`PresentationForest`]'s doc. Everything that builds, lays out,
    /// focuses, or presents for one surface lives in and dies with its own
    /// `PresentationState` inside this forest — the UI runtime owns only what is
    /// genuinely cross-tree (this struct's other fields).
    presentations: PresentationForest,
    /// Runtime-level arbitration of which presentation currently owns OS
    /// keyboard focus (ADR-0043 §4). See
    /// [`FocusCoordinator`]'s own doc.
    focus_coordinator: FocusCoordinator,
    host_lifecycle: Cell<HostLifecycle>,
    /// How many lifecycle passes are running, one inside another: a pass a
    /// callback starts while another pass still has steps pending attributes
    /// no failure to a sibling (ADR-0345 §2). A pass ends before it reports
    /// its siblings' failures, so a report handler's pass is not counted
    /// inside it.
    lifecycle_passes: Cell<u32>,
    /// Wall-clock origin for the production `raw_frame_time` computation: frame
    /// times are UI runtime-relative.
    /// `raw_frame_time()` = `start.elapsed()`, stored once here so
    /// every frame this UI runtime produces shares one monotonically-increasing
    /// origin instead of drifting between the Vsync tick and elsewhere.
    start: web_time::Instant,
    /// Where this UI runtime reads time (ADR-0083 §4): its frame-time origin
    /// above, every presentation's gesture arena and [`FrameClock`] produce
    /// gate. Retained so a later-assembled presentation reads the same one.
    ///
    /// [`FrameClock`]: flui_scheduler::FrameClock
    clock: flui_scheduler::ClockSource,
    /// The timestamp of the frame [`Self::pump`] is running, published for
    /// the frame's duration so `raw_frame_time` (the `Vsync` tick) reads the frame
    /// clock instead of the wall clock. `None` outside a pump; a drop guard
    /// clears it, so a panic unwinding out of the frame does too.
    frame_time: Cell<Option<web_time::Instant>>,
    /// The time the previous frame ran at, the floor a delivered vsync is held to so the frame
    /// clock never runs backwards (ADR-0347).
    last_frame_time: Cell<Option<web_time::Instant>>,
    /// The epoch of the last frame a presentation of this runtime handed its
    /// sink: each submit takes the next one, so a settlement names the frame
    /// it settles (ADR-0305 §4).
    frame_epoch: Cell<flui_foundation::FrameEpoch>,
    /// Room for the GPU times a sink hands back after a submit, kept between frames so taking
    /// them allocates nothing once it has held a frame's worth (ADR-0388).
    gpu_times: Cell<Vec<flui_foundation::GpuFrameTime>>,
    /// Whether a redraw has been requested since the last
    /// [`Self::mark_rendered`] — a clone of `AppRuntime`'s own
    /// `needs_redraw` flag (production; a fresh, unshared flag for the
    /// `#[cfg(test)]` `for_test` constructor), so this UI runtime's own frame
    /// methods (`attach_root_widget*`, `handle_input_entered`) can flag-only
    /// request a redraw without reaching back into the loop-scoped runtime.
    /// [`Self::wake`] below shares the SAME underlying atomic through
    /// `AppRuntime`'s `frame_wake_callback`, so either side observes the
    /// other's writes.
    needs_redraw: Arc<AtomicBool>,
    /// Platform wake: sets `needs_redraw` and pokes the installed window so
    /// an idle event loop wakes up. In production this is `AppRuntime`'s
    /// `frame_wake_callback()`; retained here (not just cloned into
    /// [`UiCommandSender`]) so this UI runtime's own frame methods can wake the
    /// loop directly (the vsync/gesture-deadline continuation and the
    /// render-retry path all need this).
    wake: Arc<dyn Fn() + Send + Sync>,
    /// The host's turn of the owner that carries no frame
    /// ([`RuntimeHostServices::with_owner_turn`]), asked for when the frames go
    /// off or come back; [`Self::wake`] asks for it while they are off or do
    /// not come.
    owner_turn: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Since when its work waits for a frame.
    frame_wait: frame_wait::FrameWait,
    /// The tap registry and the records awaiting delivery (ADR-0215 §1).
    input_taps: crate::InputTaps,
    /// The arena observers a recording keeps, and what they reported.
    decision_recorder: recording::DecisionRecorder,
    /// The development agent's owner side, once [`Self::dev_agent_window`] vended a window here:
    /// until then nothing of the agent's exists to serve (ADR-0402).
    agent_side: Cell<Option<&'static dyn agent_side::AgentSide>>,
    /// The agent's side of the questions windows ask a person (ADR-0558), once
    /// [`Self::dev_agent_window`] vended a window here.
    agent_dialogs: std::cell::OnceCell<std::rc::Rc<agent_dialog::AgentDialogs>>,
    /// Whether the host answers settledness after each of its turns
    /// ([`RuntimeHostServices::composes_host_half`]); fixed at construction, so no order of
    /// events answers a settled wait from the runtime's half on a host that composes one.
    composes_host_half: bool,
    /// Which in-flight floors the host owes ([`RuntimeHostServices::with_floor_owed`]); every
    /// floor without it. Read by the wake and by the runtime's half of what keeps the
    /// application from being idle alike.
    floor_owed: Option<std::rc::Rc<dyn Fn(flui_foundation::PresentationAddress) -> bool>>,
    /// Live window snapshot handler ([`RuntimeHostServices::with_window_snapshot`]);
    /// `None` on hosts that draw no pixels (ADR-0472 §4).
    window_snapshot: Option<crate::snapshot::WindowSnapshotHandler>,
    /// The ticks of a window's motion tracks ([`RuntimeHostServices::with_track_ticks`]).
    track_ticks: Option<crate::runtime_services::TrackTicksSource>,
    /// Whether frames move the motion tracks ([`RuntimeHostServices::with_tracks_in_frames`]).
    tracks_in_frames: bool,
    /// The fan-out of the host's native journal, once the host attached one: the recordings of
    /// the `native` layer join it.
    native_lines: RefCell<Option<agent_record::NativeLines>>,
    /// The providers this UI runtime's presentations acquire platform
    /// capabilities from: the registry the host gave it, handed to the initial
    /// presentation at construction and to every later one through
    /// [`Self::assemble_presentation`] (ADR-0152).
    capabilities: crate::capability::CapabilityRegistry,
    /// Where providers' answers come back to the owner thread: drained after
    /// the command inbox at every Idle drain, retired when the UI runtime drops.
    owner_jobs: crate::capability::OwnerJobs,
    /// What every presentation closes and persists through, installed like
    /// [`Self::capabilities`].
    close: crate::runtime_services::CloseServices,
    /// The UI runtime's owner-thread text service (ADR-0416 §3): a `TextContext`
    /// over the app's font collection, built in
    /// [`RuntimeServices::construct`](crate::runtime_services::RuntimeServices::construct).
    /// One per UI runtime, never per presentation: each presentation's pipeline
    /// holds a clone of this handle and lends the context to its layout,
    /// intrinsic and dry queries (ADR-0416 §3). It drops with the
    /// UI runtime and its presentations.
    text: flui_rendering::TextContextHandle,
    /// Where this runtime's render owners lease; every presentation factory copies it
    /// (ADR-0565 §3).
    render_owners: crate::render_owners::RenderOwners,
    /// Test-only injectable clock, stored as the f64 bits in a u64 atomic
    /// (rather than an `Option<f64>`/`Cell<f64>`) so [`Self::raw_frame_time`] can
    /// read it with a single relaxed load; `0u64` is the "not set" sentinel
    /// (see [`Self::set_now_secs_for_test`] for why a genuine `t=0.0` is
    /// nudged to the smallest positive subnormal instead).
    #[cfg(any(test, feature = "testing"))]
    now_secs_override: AtomicU64,
    rx: Receiver<UiCommand>,
    /// Prototype for [`Self::command_sender`]: crossbeam receivers cannot
    /// mint senders, so the runtime keeps one sender to clone from. Holding
    /// it here does not keep the channel alive past the runtime: `rx` drops
    /// with the runtime and every outstanding sender turns `OwnerGone`.
    sender_prototype: UiCommandSender,
    redraw_pending: Arc<AtomicBool>,
    /// This UI runtime's OWN scheduler — the strong root every `WeakUpdateScheduler`
    /// this UI runtime vends (tickers, `PostFrameHandle`s) upgrades against.
    /// Built fresh per UI runtime by [`RuntimeServices::construct`](crate::runtime_services::RuntimeServices::construct), never a
    /// process-global singleton: when this UI runtime drops, this field drops
    /// with it, and every retained weak handle starts failing closed.
    /// Read directly for the idle-only commit-gate phase probe in
    /// [`Self::drain_commands`] and vended to the app runner's lifecycle sites
    /// via [`Self::scheduler`].
    scheduler: UpdateScheduler,
    /// The embedder's typed frame-failure callback, if one was registered
    /// (`AppConfig::frame_failure_handler`, wired by each backend's
    /// bootstrap via [`Self::set_frame_failure_handler`]). Runtime-scoped,
    /// never process-global; cloned out of the cell before every delivery
    /// so the callback runs with no UI runtime borrow held.
    frame_failure_handler: Rc<RefCell<Option<FrameFailureHandler>>>,
    /// Addressed scheduling reports accepted while the runtime is checked out.
    /// They leave with an owned delivery batch before its owner lease returns.
    pending_sampling_reports: RefCell<Vec<construct::QueuedSamplingReport>>,
    /// An owner lease defers operation diagnostics until its registry residence
    /// is restored. Direct runtime transactions deliver at their own boundary.
    pub(crate) owner_checkout_active: Cell<bool>,
    /// The commit anchor is owed (ADR-0142 item 5): a frame drive closed its
    /// presentations' commits and has not yet run every queued grant with
    /// them open again — the drive unwound, or a presentation's anchor
    /// failed. The next owner turn pays it ([`Self::pay_owed_anchor`]) and
    /// only a completed anchor clears it; a wake that failed does not.
    anchor_owed: Cell<bool>,
    /// The presentation whose press is committing its composition before the
    /// press is dispatched (ADR-0142 item 4). Pointer input owner code sends
    /// that presentation from inside the commit (an `on_changed` that
    /// dispatches a press) is not a second contact, and is dropped.
    press_commit: Cell<Option<flui_foundation::PresentationId>>,
    /// A press reached a window here and the owner of the UI runtimes has not asked yet
    /// ([`take_press`](Self::take_press)).
    pressed: Cell<bool>,
    /// Runtime-scoped policy for retaining unstructured frame-failure text.
    /// Set once by the runner from `AppConfig`; a shared-UI runtime secondary
    /// presentation inherits this existing UI runtime policy.
    frame_failure_detail: Cell<FrameFailureDetail>,
    /// How much of what left the trees each operation destroys.
    free_budget: Cell<freeing::FreeBudget>,
    /// Whether the user's session is locked and whether the machine sleeps, as
    /// the host's notices last said, apart: a covered window owes its surface
    /// no frame while either holds (ADR-0357).
    session: Cell<crate::occluded_frame::Session>,
    /// `*const ()` is `!Send + !Sync`; `PhantomData` of it makes the runtime
    /// so at zero cost (thread-affinity marker).
    _owner_affine: PhantomData<*const ()>,
}

impl std::fmt::Debug for UiRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UiRuntime")
            .field("ui_runtime_id", &self.id)
            .field("presentation_id", &self.presentations.primary().id())
            .field("presentation_count", &self.presentations.len())
            .field("text", &self.text)
            .field("pending_commands", &self.rx.len())
            .field(
                "redraw_pending",
                &self.redraw_pending.load(Ordering::Relaxed),
            )
            .finish_non_exhaustive()
    }
}

/// Outcome of one complete presentation segment, from build through
/// finalization, pipeline work, post-pipeline tail, and scene construction.
/// `Idle` and `Errored` produce no scene to submit. `Errored` carries the
/// retry decision: rejected input waits for invalidation, while a transient
/// failure requests another frame.
#[derive(Debug)]
pub(crate) enum FramePaintOutcome {
    /// The frame's patch was applied: the presentation's current version,
    /// with the damage since the version the raster side last acknowledged
    /// (ADR-0304 §7). Moved into the sink, which keeps what it needs of it.
    Painted(flui_layer::ScenePublication),
    /// Nothing was dirty this frame; no new content to composite.
    Idle,
    /// The complete segment failed: a structured pipeline error, or a panic
    /// escaped from Build, Finalize, Pipeline, Tail, or Scene and was caught by
    /// the presentation boundary. The frame was dropped.
    Errored {
        /// Transient failures retry automatically; rejected input waits for invalidation.
        retry: bool,
    },
}

/// Whether [`UiRuntime::record_submit_telemetry`] drains a presentation's
/// pending input epochs into the [`flui_scheduler::FrameSnapshot`] it
/// records, or merely reads them without consuming them.
///
/// `Retain` exists for exactly one shape: a submit failure whose own caller
/// has already armed a retry. **Two** verdict arms in the frame transaction
/// behind [`UiRuntime::render_frame`] are that shape —
/// `SurfaceStale` (covering a lost surface, a validation failure, and a
/// stale surface-generation stamp) and `DeviceLost`.
/// Each underlying failure flavor is pinned by its own
/// `*_retry_preserves_the_original_input_epoch_for_the_presented_frame`
/// test, so flipping either arm back to `Drain` turns one red. Draining on such an arm
/// leaves the
/// eventual retry's own real submit with nothing pending to attribute to
/// the frame that actually reaches the screen, so the inputs that arrived
/// before the failure would never be attributed to any frame at all. Every
/// other outcome (a real present, or a submit failure with no armed retry)
/// uses `Drain`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EpochDisposition {
    /// Drain pending epochs into the recorded snapshot (the common case).
    Drain,
    /// Read pending epochs into the recorded snapshot without consuming
    /// them, for a failed submit a retry will resubmit shortly.
    Retain,
}

impl Drop for UiRuntime {
    fn drop(&mut self) {
        // Every live presentation this ui_runtime hosts closes when the ui_runtime
        // drops. The forest supports N resident presentations, and addressed
        // close may already have removed any subset of siblings before this
        // whole-ui_runtime teardown runs.
        //
        // Deliberately NOT wrapped in `enter()`: this runs during `Drop`,
        // which can itself run during thread-local destruction (e.g. a
        // ui_runtime still alive when its owning thread exits) where touching
        // ANOTHER thread-local (the registry activation stack `enter()`
        // pushes onto) aborts the process
        // ("cannot access a Thread Local Storage value during or after
        // destruction"). A `State::dispose()` hook that needs a `GlobalKey`
        // lookup during ui_runtime teardown is out of scope for this fix; the
        // registries this ui_runtime's `WidgetsBinding`s expose are simply
        // inactive here, matching every other un-entered context.
        let presentations = self.presentations.take_all();
        let mut first = FirstPanic::new();
        // Every presentation's authority is withdrawn before any of them runs
        // a callback or destructor: closing A must not let A's code drive a
        // sibling B that has not closed yet (ADR-0123).
        let mut keys = Vec::new();
        for presentation in &presentations {
            // Withdrawing a presentation runs contained so siblings are withdrawn.
            if let Some((withdrawn, abandoned)) =
                first.contain(|| presentation.withdraw_for_ui_runtime_close(&self.interaction_lane))
            {
                keys.extend(withdrawn);
                first.absorb(abandoned);
            }
        }
        for key in keys {
            // A withdrawn key's drop runs contained at close.
            first.contain(|| drop(key));
        }
        // End every live drag session and conclude any pending OS drop with
        // `DropConclusion::Failed` before presentations close (ADR-0211). When
        // an earlier failure is held or the thread is unwinding, skip optional
        // application drag callbacks while still concluding OS drops
        // (ADR-0281 §3).
        let drag_mode = if first.is_held() || std::thread::panicking() {
            flui_interaction::__runtime::CloseMode::PreservingFailure
        } else {
            flui_interaction::__runtime::CloseMode::Ordinary
        };
        first.contain(|| self.drag.stop_with_mode(drag_mode));
        for presentation in &presentations {
            // An incoming unwind is a held failure: optional callbacks are
            // skipped, values are still destroyed (ADR-0281 §3).
            let mode = if first.is_held() || std::thread::panicking() {
                flui_interaction::__runtime::CloseMode::PreservingFailure
            } else {
                flui_interaction::__runtime::CloseMode::Ordinary
            };
            // A presentation's close runs contained so siblings still close.
            first.contain(|| {
                presentation.close_with_mode_in(mode, &self.interaction_lane);
            });
        }
        // Each presentation is destroyed under containment, after a failure
        // too; the first failure stays the one resumed (ADR-0281 §3).
        for presentation in presentations {
            first.contain(|| drop(presentation));
        }
        // Retire remaining drag entries, items, observers, offers, and pending
        // OS drags individually under containment so none run in drop glue
        // after `first.resume()` (ADR-0281 §3).
        first.contain(|| self.drag.retire());
        // The ui_runtime is the only strong owner of its owner-local post-frame
        // callbacks and async tasks: retire them here, on the owner thread,
        // after the presentations (whose widgets may still cancel tasks) and
        // before any earlier failure resumes, so every capture is dropped
        // once, here, and never by a later unwind (ADR-0136 §2). Each value
        // is dropped under its own catch; the ui_runtime's first failure stays
        // authoritative.
        if let Some(payload) = self.owner_frame.retire() {
            first.record(payload);
        }
        // Its capability completions end next, under the same rule: a
        // waiting closure's captures and a future's waker run here, contained,
        // and never after the first failure resumes (ADR-0152).
        first.absorb(self.owner_jobs.retire());
        // The application values the runtime's own fields still hold are
        // destroyed here too, under the same catch, and never by the drop glue
        // that runs after this body: once a failure resumes below, a capture
        // that failed in that glue would be a second panic in one unwind, and
        // abort. Queued commands carry cross-thread signal writes'
        // closures; the frame-failure handler is the embedder's. After a
        // failure they are destroyed too, each under its own catch, and the
        // first failure stays the one resumed (ADR-0281 §3).
        //
        // The inbox closes before any of them runs: a destructor that sends
        // through a surviving sender is refused with `OwnerGone` instead of
        // queueing a capture that only the drop glue would reach. A command a
        // worker thread queued between the drain and the close is dropped
        // with the receiver, under the same catch.
        let rx = std::mem::replace(&mut self.rx, crossbeam_channel::never());
        let commands: Vec<UiCommand> = rx.try_iter().collect();
        // The command receiver's drop runs contained at runtime close.
        first.contain(|| drop(rx));
        let handler = self.frame_failure_handler.borrow_mut().take();
        // The capability providers are application values too: the last
        // registry clone is usually this one.
        let capabilities = std::mem::take(&mut self.capabilities);
        let mut retired = FirstPanic::new();
        for command in commands {
            retired.contain(|| drop(command));
        }
        retired.contain(|| drop(handler));
        retired.contain(|| drop(capabilities));
        first.absorb(retired);
        first.resume();
    }
}

#[cfg(test)]
mod frame_failure_phase_tests;

#[cfg(test)]
mod frame_commit_state_tests;

#[cfg(test)]
mod frame_failure_recovery_tests;

#[cfg(test)]
mod frame_failure_paint_tests;

#[cfg(test)]
mod tests;
