//! `UiRuntime` construction, identity, and frame-failure reporting.

use super::agent_events::ReaderWakes;
use super::commands::{UiCommandSender, WakeDebt};
use super::input::FocusCoordinator;
use super::presentation_lifecycle::HostLifecycle;
use super::{DEFAULT_COMMAND_CAPACITY, UiRuntime, UiRuntimeError};
use crate::frame_failure::{
    FailureDisposition, FrameFailureDetail, FrameFailureHandler, FrameFailureKind,
    FrameFailureReport,
};
use crate::presentation::{PresentationState, PresentationWindow, RuntimeCapabilities};
use crate::presentation_forest::PresentationForest;
use crate::runtime_services::{RuntimeHostServices, RuntimeServices};
use crossbeam_channel::bounded;
use flui_foundation::panic::{FirstPanic, catch, drop_contained};
use flui_foundation::{PresentationId, UiRuntimeId};
use flui_interaction::pointer::InteractionLane;
#[cfg(any(test, feature = "testing"))]
use flui_painting::FontCollection;
#[cfg(any(test, feature = "testing"))]
use flui_platform::PlatformTextInput;
#[cfg(test)]
use flui_rendering::pipeline::PipelineCell;
use flui_scheduler::AppLifecycleState;
#[cfg(any(test, feature = "testing"))]
use flui_scheduler::ClockSource;
use flui_view::__runtime::{BuildInProgress, GlobalKeyScope};
use std::cell::{Cell, RefCell};
use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
#[cfg(any(test, feature = "testing"))]
use std::sync::atomic::AtomicU64;
#[cfg(any(test, feature = "testing"))]
use std::sync::atomic::Ordering;

impl UiRuntime {
    /// Construct the runtime with the default inbox capacity, over the
    /// services its `host` hands it (see [`RuntimeHostServices::new`]).
    ///
    /// `device_pixel_ratio` is applied to the freshly built pipeline BEFORE
    /// this constructor returns — the window's constraints are set later,
    /// but the scale must already agree so the first frame's `RenderView`
    /// configuration and layout do not disagree on it.
    ///
    /// # Errors
    ///
    /// [`UiRuntimeError::InteractionLane`] if the owner-local interaction lane
    /// could not be created; [`UiRuntimeError::PixelRatio`] for a
    /// `device_pixel_ratio` outside the range a screen can have.
    pub fn try_new(
        window: impl Into<PresentationWindow>,
        device_pixel_ratio: f64,
        host: RuntimeHostServices<'_>,
    ) -> Result<Self, UiRuntimeError> {
        Self::with_capacity(DEFAULT_COMMAND_CAPACITY, window, device_pixel_ratio, host)
    }

    /// [`Self::try_new`] with an explicit inbox capacity.
    ///
    /// # Errors
    ///
    /// [`UiRuntimeError::InteractionLane`] if the owner-local interaction lane
    /// could not be created; [`UiRuntimeError::PixelRatio`] for a
    /// `device_pixel_ratio` outside the range a screen can have.
    ///
    /// # Panics
    ///
    /// Panics if `capacity == 0` (a zero-capacity inbox could never accept
    /// a command; every sender would spuriously report backpressure).
    pub(crate) fn with_capacity(
        capacity: usize,
        window: impl Into<PresentationWindow>,
        device_pixel_ratio: f64,
        host: RuntimeHostServices<'_>,
    ) -> Result<Self, UiRuntimeError> {
        assert!(capacity > 0, "UiRuntime inbox capacity must be non-zero");
        // The ratio is held by the type's one rule; one outside the range a
        // screen can have is refused before anything is built.
        let device_pixel_ratio = flui_foundation::geometry::DevicePixelRatio::try_new(
            device_pixel_ratio,
        )
        .ok_or(UiRuntimeError::PixelRatio {
            bits: device_pixel_ratio.to_bits(),
        })?;
        let identity = crate::runtime_services::next_identity();
        Self::construct(
            capacity,
            identity,
            window.into(),
            Some(device_pixel_ratio),
            RuntimeServices::construct(host),
        )
    }

    /// Builds the UI runtime from already-resolved pieces: identity, the
    /// presentation's window, and `services: RuntimeServices` — the host's
    /// services plus a fresh `UpdateScheduler` and the `OwnerFrame` made for
    /// it, built by `RuntimeServices::construct`, which is what makes `UiRuntime`
    /// perform zero `::instance()` calls and gives every UI runtime its own
    /// scheduler strong root instead of sharing a process-global one.
    ///
    /// `device_pixel_ratio` is `None` only for the `#[cfg(test)]`
    /// constructors, which never touched it before this function existed
    /// (`PipelineOwner::new`'s own default applies) — preserved exactly,
    /// not silently changed to an explicit `1.0`.
    ///
    /// Assembles this UI runtime's INITIAL presentation via
    /// [`PresentationState::new`], which installs the scope, the UI runtime's
    /// shared dispatch handles, and this presentation's own focus/IME
    /// before anything attaches or mounts (ADR-0043 §1). A UI runtime holds any
    /// number of presentations: [`Self::install_presentation`]
    /// (paired with [`Self::assemble_presentation`]) is how it grows
    /// PAST this initial presentation, once the UI runtime itself already
    /// exists.
    pub(super) fn construct(
        capacity: usize,
        (ui_runtime_id, presentation_id): (UiRuntimeId, PresentationId),
        window: PresentationWindow,
        device_pixel_ratio: Option<flui_foundation::geometry::DevicePixelRatio>,
        services: RuntimeServices,
    ) -> Result<Self, UiRuntimeError> {
        // The commands' places and the leases' end places bound what it holds (ADR-0421 §2).
        let (tx, rx) = bounded(capacity + super::agent_lease::MAX_RUNTIME_LEASES);
        let redraw_pending = Arc::new(AtomicBool::new(false));
        let command_wake_debt = Arc::new(WakeDebt::default());
        let RuntimeServices {
            preferences,
            owner_frame,
            scheduler,
            wake,
            owner_turn,
            needs_redraw,
            capabilities,
            clock,
            text,
            data_transfer,
            process_nonce,
            close,
            composes_host_half,
            floor_owed,
            window_snapshot,
            track_ticks,
            render_owners,
            tracks_in_frames,
        } = services;

        // The primary presentation's render owner leases its seal before anything else of the
        // runtime exists, the scheduler's wake hook included, so a refusal leaves nothing behind
        // (ADR-0565 §3).
        let pipeline_owner = render_owners
            .build(text.clone())
            .map_err(UiRuntimeError::RenderOwners)?;

        // The ui_runtime's scheduler fires the SAME platform wake its presentation
        // and command sender use. This is the edge an async completion travels:
        // a background task's `Waker::wake()` reaches the owner frame's
        // `FrameWaker`, which sets the scheduler's frame latch, whose
        // `frame_scheduled` false->true transition fires this hook. Without it
        // that demand is a bare atomic store only an already-running pump can
        // observe, so a loop blocked with nothing due sleeps through it and
        // the future silently stops advancing until unrelated input arrives.
        //
        // Installed here rather than at each constructor because `construct`
        // is the single chokepoint every `UiRuntime` is built through — a ui_runtime
        // with an unwired scheduler wake is not constructible.
        scheduler.set_on_frame_scheduled(Some(Arc::clone(&wake)));

        let sender_prototype = UiCommandSender {
            tx,
            capacity,
            places: Arc::new(std::sync::atomic::AtomicUsize::new(capacity)),
            end_places: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            redraw_pending: Arc::clone(&redraw_pending),
            wake_debt: command_wake_debt,
            presentation_id,
            wake: Arc::clone(&wake),
        };
        // A provider's answer wakes the owner the way a command does, so the
        // drain that settles it comes even to an idle loop.
        let job_wake = sender_prototype.clone();
        let owner_jobs = crate::capability::OwnerJobs::new(move || job_wake.wake_owner());
        let interaction_lane = InteractionLane::try_new()?;
        let global_key_scope = GlobalKeyScope::new();
        let build_in_progress = BuildInProgress::new();
        let drag = flui_interaction::drag::DragOwner::new(
            process_nonce,
            ui_runtime_id,
            data_transfer,
            Arc::clone(&wake),
        );

        let presentation = PresentationState::new(
            presentation_id,
            pipeline_owner,
            device_pixel_ratio,
            window,
            RuntimeCapabilities {
                global_key_scope: global_key_scope.clone(),
                build_in_progress: build_in_progress.clone(),
                async_driver: owner_frame.async_driver(),
                completion_scope: owner_frame.presentation_scope(),
                interaction_dispatch_handle: interaction_lane.dispatch_handle(),
                scheduler: &scheduler,
                wake: Arc::clone(&wake),
                command_sender: sender_prototype.clone(),
                capabilities: capabilities.clone(),
                completions: owner_jobs.completions().clone(),
                locals: owner_jobs.locals().clone(),
                close: close.clone(),
                clock: &clock,
                drag: drag.handle(),
            },
        );

        // The frame-time origin reads the ui_runtime's clock, so a manual clock's
        // frame timestamps measure from the same timeline they advance on.
        drag.attach_presentation(
            presentation_id,
            presentation.window_id(),
            presentation.hit_test_handle(),
        );
        let start = flui_foundation::MonotonicClock::now(&clock);
        let unknown = flui_platform::SystemPreferences::default();
        super::preferences::publish(
            &presentation,
            preferences
                .as_ref()
                .map_or(&unknown, |snapshot| &snapshot.values),
            start,
        );
        // The scheduler's `frame` span reports whose frame it is from the moment it opens.
        owner_frame.set_trace_runtime(ui_runtime_id.as_u64());
        let ui_runtime = Self {
            id: ui_runtime_id,
            preferences: RefCell::new(preferences),
            motion_override: Cell::new(flui_animation::MotionOverride::FollowSystem),
            application_locales: RefCell::new(None),
            error_view_builder: Cell::new(None),
            open_declarations: Cell::new(flui_view::navigation::OpenDeclarations::new()),
            page_origin: RefCell::new(None),
            geometry_turn: std::rc::Rc::new(RefCell::new(None)),
            owner_frame,
            interaction_lane,
            drag,
            global_key_scope,
            build_in_progress,
            presentations: PresentationForest::single(presentation),
            focus_coordinator: FocusCoordinator::new(presentation_id),
            host_lifecycle: Cell::new(HostLifecycle::Observed(AppLifecycleState::Resumed)),
            lifecycle_passes: Cell::new(0),
            start,
            clock,
            frame_time: Cell::new(None),
            last_frame_time: Cell::new(None),
            frame_epoch: Cell::new(flui_foundation::FrameEpoch::ZERO),
            gpu_times: Cell::new(Vec::new()),
            needs_redraw,
            input_taps: crate::InputTaps::new(Arc::clone(&wake)),
            decision_recorder: super::recording::DecisionRecorder::default(),
            agent_side: Cell::new(None),
            agent_dialogs: std::cell::OnceCell::new(),
            composes_host_half,
            floor_owed,
            window_snapshot,
            track_ticks,
            tracks_in_frames,
            native_lines: RefCell::new(None),
            wake,
            owner_turn,
            frame_wait: super::frame_wait::FrameWait::default(),
            capabilities,
            owner_jobs,
            close,
            text,
            render_owners,
            #[cfg(any(test, feature = "testing"))]
            now_secs_override: AtomicU64::new(0),
            rx,
            sender_prototype,
            redraw_pending,
            scheduler,
            frame_failure_handler: Rc::new(RefCell::new(None)),
            pending_sampling_reports: RefCell::new(Vec::new()),
            owner_checkout_active: Cell::new(false),
            anchor_owed: Cell::new(false),
            press_commit: Cell::new(None),
            pressed: Cell::new(false),
            frame_failure_detail: Cell::new(FrameFailureDetail::default()),
            free_budget: Cell::default(),
            session: Cell::new(crate::occluded_frame::Session::default()),
            _owner_affine: PhantomData,
        };
        ui_runtime.seed_runtime_lifecycle();
        ui_runtime.set_application_locales(super::application_locales::declared());
        Ok(ui_runtime)
    }

    /// A UI runtime over a focused test window, with a wake that only sets the
    /// redraw flag.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn for_test() -> Self {
        Self::for_test_with_text_input(None)
    }

    /// [`Self::for_test`], its window offering `platform_text_input`.
    ///
    /// # Panics
    ///
    /// If the UI runtime's interaction lane cannot be created.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn for_test_with_text_input(
        platform_text_input: Option<Rc<dyn PlatformTextInput>>,
    ) -> Self {
        Self::for_test_with_window(crate::presentation::test_platform_window(
            platform_text_input,
        ))
    }

    /// [`Self::for_test`] presenting into `window`.
    ///
    /// # Panics
    ///
    /// If the UI runtime's interaction lane cannot be created.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn for_test_with_window(window: Rc<dyn flui_platform::PlatformWindow>) -> Self {
        Self::for_test_on(window, ClockSource::Platform)
    }

    /// [`Self::for_test`] on `clock`, which only the test moves: a deadline the
    /// runtime arms is read back exactly, however long the test runs between.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn for_test_on_manual_clock(clock: &flui_foundation::ManualClock) -> Self {
        Self::for_test_on(
            crate::presentation::test_platform_window(None),
            ClockSource::Manual(clock.clone()),
        )
    }

    /// [`Self::for_test_with_window`] on `clock`.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn for_test_on(
        window: Rc<dyn flui_platform::PlatformWindow>,
        clock: ClockSource,
    ) -> Self {
        let identity = crate::runtime_services::next_identity();
        // The no-op `wake` still must set THIS SAME `needs_redraw` flag —
        // in production the two are the same fact through AppRuntime's
        // `frame_wake_callback` (see `Self::needs_redraw`'s field doc); a
        // disconnected no-op here would silently break every test that
        // calls `wake_frame()`/relies on the vsync/gesture continuation
        // setting `needs_redraw` (there is no window to poke in a test, so
        // only the flag half applies).
        let needs_redraw = Arc::new(AtomicBool::new(false));
        let wake_needs_redraw = Arc::clone(&needs_redraw);
        let wake: Arc<dyn Fn() + Send + Sync> =
            Arc::new(move || wake_needs_redraw.store(true, Ordering::Relaxed));
        Self::construct(
            DEFAULT_COMMAND_CAPACITY,
            identity,
            window.into(),
            None,
            RuntimeServices::construct(RuntimeHostServices::new(
                wake,
                needs_redraw,
                &FontCollection::new(),
                clock,
            )),
        )
        .expect("test UiRuntime should create an interaction lane")
    }

    /// Test-only: a clone of this UI runtime's exact `PipelineCell` — the same
    /// one its primary presentation's `renderer` and `widgets` share (one
    /// fact, one place).
    #[cfg(test)]
    pub(crate) fn pipeline_for_test(&self) -> PipelineCell {
        self.presentations.primary().pipeline().clone()
    }

    /// Test-only: this UI runtime's text context, so a test can check which font
    /// collection it was built from and which pipelines lend it.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn text_context_for_test(&self) -> &flui_rendering::TextContextHandle {
        &self.text
    }

    /// This incarnation's generational UI runtime identity.
    #[must_use]
    pub fn id(&self) -> UiRuntimeId {
        self.id
    }

    /// Install (or clear) the embedder's typed frame-failure callback.
    /// Called by each backend's bootstrap with
    /// `AppConfig::frame_failure_handler` right after UI runtime construction.
    pub fn set_frame_failure_handler(&self, handler: Option<FrameFailureHandler>) {
        let _prev = std::mem::replace(&mut *self.frame_failure_handler.borrow_mut(), handler);
    }

    /// Install the UI runtime-scoped frame-failure text-retention policy.
    pub fn set_frame_failure_detail(&self, detail: FrameFailureDetail) {
        self.frame_failure_detail.set(detail);
    }

    /// Fails every frame of `presentation` in its Scene segment while `fails`
    /// is set, as a panic there does: the frame is dropped, the runtime marks
    /// the presentation for a full repaint and arms its retry, so each attempt
    /// drops again without a new mark until `fails` clears. The driver of a
    /// test of the dropped frame's retry and backoff (ADR-0258 §6), since a
    /// render object's paint panic drops no frame (ADR-0478). An unknown
    /// presentation is left alone.
    #[cfg(feature = "testing")]
    pub fn fail_scene_for_test(
        &self,
        presentation: flui_foundation::PresentationId,
        fails: std::rc::Rc<std::cell::Cell<bool>>,
    ) {
        if let Some(state) = self.presentations.get(presentation) {
            state.set_segment_probe(
                crate::frame_failure::SegmentPhase::Scene,
                Some(Box::new(move |_| {
                    assert!(
                        !fails.get(),
                        "the test fails this frame in its Scene segment"
                    );
                })),
            );
        }
    }

    /// Has the next patch of `presentation`'s scene lose what it publishes over nodes the scene
    /// holds: the window then shows stale nodes under a tree that is not
    /// (`SceneOwner::plant_stale_nodes`), which a comparison with the scene painted whole must
    /// name (ADR-0406 §3). An unknown presentation is left alone.
    #[cfg(feature = "testing")]
    pub fn plant_stale_scene_for_test(&self, presentation: flui_foundation::PresentationId) {
        if let Some(state) = self.presentations.get(presentation) {
            state.scene.plant_stale_scene();
        }
    }

    /// The UI runtime's frame-failure text-retention policy.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn frame_failure_detail_for_test(&self) -> FrameFailureDetail {
        self.frame_failure_detail.get()
    }

    /// Report an application callback's panic that the host contained on
    /// this UI runtime's owner turn, outside any frame, as one
    /// [`FrameFailureKind::CallbackPanic`] addressed to `address`: for a
    /// UI runtime-level task, the UI runtime's primary presentation; for a
    /// presentation's close, the presentation closing, which may already be
    /// gone. The payload stays the caller's: it is read, never dropped here.
    /// `location` is where its holder says it was raised (ADR-0537).
    ///
    /// Delivered through tracing and the registered [`FrameFailureHandler`].
    pub fn report_contained_panic(
        &self,
        address: flui_foundation::PresentationAddress,
        payload: &(dyn std::any::Any + Send),
        location: Option<&flui_foundation::panic::PanicLocation>,
    ) {
        if address.ui_runtime_id != self.id {
            return;
        }
        let detail = self.frame_failure_detail.get();
        let (message, internal_invariant) = detail.panic_text(payload);
        let panic_location = detail.panic_location(location);
        let consecutive_failures = self
            .presentations
            .iter()
            .find(|presentation| presentation.id() == address.presentation_id)
            .map_or(0, PresentationState::frame_failure_streak);
        self.deliver_failure_report(FrameFailureReport {
            address,
            kind: FrameFailureKind::CallbackPanic {
                message,
                internal_invariant,
                panic_location,
            },
            disposition: FailureDisposition::Contained,
            consecutive_failures,
        });
    }

    /// Surface one frame-failure report for `presentation` through tracing
    /// and the registered handler (if any).
    ///
    /// A dropped frame increments the presentation's consecutive-failure
    /// streak. An inner contained recovery exposes the current streak but
    /// leaves it unchanged.
    ///
    /// Both panic text and the text rendering of a pipeline error pass
    /// through this UI runtime's [`FrameFailureDetail`] policy before tracing.
    /// The handler receives the same policy-filtered panic text, but retains
    /// the typed [`flui_rendering::RenderError`] and can inspect its variants
    /// without formatting it.
    ///
    /// The handler is cloned out of its cell before the call so no UI runtime
    /// borrow is held while embedder code runs; see
    /// [`FrameFailureHandler`]'s doc for the re-entrancy contract it must
    /// still honor (it runs mid-frame, inside the pump).
    pub(super) fn report_frame_failure(
        &self,
        presentation: &PresentationState,
        kind: FrameFailureKind,
    ) {
        self.deliver_failure_report(self.frame_failure_report(presentation, kind));
    }

    /// Make `presentation`, whose frame was just dropped and reported, wait
    /// before its next attempt: the interval of its frames doubled once per
    /// earlier failure in the streak, up to
    /// [`FAILURE_RETRY_CAP`](crate::frame_failure::FAILURE_RETRY_CAP).
    pub(super) fn arm_failure_retry(presentation: &PresentationState) {
        let period = super::display::interval_of(presentation);
        let delay =
            crate::frame_failure::failure_retry_delay(period, presentation.frame_failure_streak());
        let now = presentation.clock().now();
        if let Some(at) = now.checked_add(delay) {
            presentation.arm_failure_retry(at);
        }
    }

    pub(super) fn frame_failure_report(
        &self,
        presentation: &PresentationState,
        kind: FrameFailureKind,
    ) -> FrameFailureReport {
        let disposition = kind.disposition();
        let consecutive_failures = match disposition {
            FailureDisposition::FrameDropped => presentation.note_frame_failure(),
            FailureDisposition::Contained => presentation.frame_failure_streak(),
        };
        FrameFailureReport {
            address: flui_foundation::PresentationAddress {
                ui_runtime_id: self.id,
                presentation_id: presentation.id(),
            },
            kind,
            disposition,
            consecutive_failures,
        }
    }

    /// The report of a frame whose work the GPU refused. A frame its verdict
    /// already counted into the streak (a failed frame, a lost device) is
    /// reported with the streak as it stands; an `uncounted` one, a dropped
    /// frame its verdict retries at once, is counted here, so the report
    /// carries every frame of the run.
    pub(super) fn gpu_fault_report(
        &self,
        presentation: &PresentationState,
        fault: flui_foundation::GpuFault,
        uncounted: bool,
    ) -> FrameFailureReport {
        let kind = FrameFailureKind::GpuFault { fault };
        let consecutive_failures = if uncounted {
            presentation.note_frame_failure()
        } else {
            presentation.frame_failure_streak()
        };
        FrameFailureReport {
            address: flui_foundation::PresentationAddress {
                ui_runtime_id: self.id,
                presentation_id: presentation.id(),
            },
            disposition: kind.disposition(),
            kind,
            consecutive_failures,
        }
    }

    pub(super) fn queue_sampling_failure(
        &self,
        presentation: &PresentationState,
        kind: FrameFailureKind,
    ) {
        let report = self.frame_failure_report(presentation, kind);
        // The queued report is delivered without the runtime, so its agent records it here. The
        // readers of its event are woken as it is delivered, outside the pass and the checkout.
        let wakes = self.journal_failure(presentation, &report);
        self.pending_sampling_reports
            .borrow_mut()
            .push(QueuedSamplingReport { report, wakes });
    }

    /// Records `report` in `presentation`'s agent log, when an agent was handed the window,
    /// before any handler sees it, and returns the readers its event is queued for, unwoken.
    /// The journal runs contained, so a panic in it (a framework defect) still lets the report
    /// reach its handler; the panic is traced, its text kept or redacted as the report's is,
    /// and its payload discarded (ADR-0281).
    fn journal_failure(
        &self,
        presentation: &PresentationState,
        report: &FrameFailureReport,
    ) -> Option<ReaderWakes> {
        let agent = self.agent_side.get()?;
        let detail = self.frame_failure_detail.get();
        let mut caught = FirstPanic::new();
        let wakes = caught
            .contain(|| agent.journal_failure(presentation, report, detail))
            .flatten();
        if let Some(payload) = caught.held() {
            // The payload's text follows the same retention policy as the report's. A
            // subscriber's panic is contained too; the collectors discard both payloads.
            let panic = crate::frame_failure::panic_text(detail, payload);
            FirstPanic::new().contain(|| {
                tracing::error!(
                    { flui_foundation::diagnostics::PRESENTATION_ID } =
                        report.address.presentation_id.as_u64(),
                    panic = %panic,
                    "the development agent's log journal panicked; the failure is not journaled"
                );
            });
        }
        wakes
    }

    pub(crate) fn take_pending_sampling_reports(&self) -> PendingSamplingReports {
        PendingSamplingReports {
            reports: std::mem::take(&mut *self.pending_sampling_reports.borrow_mut()),
            handler: Rc::clone(&self.frame_failure_handler),
            detail: self.frame_failure_detail.get(),
        }
    }

    pub(super) fn deliver_sampling_reports_if_unleased(&self) {
        if !self.owner_checkout_active.get() {
            self.take_pending_sampling_reports().deliver();
        }
    }

    pub(super) fn deliver_failure_report(&self, report: FrameFailureReport) {
        if report.address.ui_runtime_id == self.id
            && let Some(presentation) = self
                .presentations
                .iter()
                .find(|presentation| presentation.id() == report.address.presentation_id)
            && let Some(wakes) = self.journal_failure(presentation, &report)
        {
            wakes.wake();
        }
        Self::deliver_failure_report_to(
            &self.frame_failure_handler,
            self.frame_failure_detail.get(),
            report,
        );
    }

    fn deliver_failure_report_to(
        handler: &RefCell<Option<FrameFailureHandler>>,
        detail: FrameFailureDetail,
        report: FrameFailureReport,
    ) {
        let consecutive_failures = report.consecutive_failures;
        // Diagnostics are foreign code through tracing subscribers. A failed
        // diagnostic must not prevent the report's callback or sibling frames.
        drop(catch(|| match &report.kind {
            FrameFailureKind::SamplingPanic {
                first,
                blocking,
                admitted_attempt,
                message,
                internal_invariant,
                panic_location,
            } => {
                tracing::error!(
                    { flui_foundation::diagnostics::PRESENTATION_ID } = report.address.presentation_id.as_u64(),
                    ui_runtime_id = report.address.ui_runtime_id.as_u64(),
                    consecutive_failures,
                    ?first,
                    ?blocking,
                    admitted_attempt,
                    disposition = ?report.disposition,
                    internal_invariant,
                    panic_message = %message,
                    panic_location = ?panic_location,
                    "presentation sampling failure contained"
                );
            }
            FrameFailureKind::SegmentPanic {
                message,
                phase,
                internal_invariant,
                panic_location,
            } => {
                tracing::error!(
                    { flui_foundation::diagnostics::PRESENTATION_ID } =
                        report.address.presentation_id.as_u64(),
                    ui_runtime_id = report.address.ui_runtime_id.as_u64(),
                    consecutive_failures,
                    internal_invariant,
                    phase = ?phase,
                    panic_message = %message,
                    panic_location = ?panic_location,
                    "frame segment panicked; frame dropped for this presentation only — \
                     siblings keep framing, last presented frame is retained"
                );
            }
            FrameFailureKind::Pipeline { error } => {
                let error_text = detail.pipeline_text(error);
                tracing::error!(
                    { flui_foundation::diagnostics::PRESENTATION_ID } =
                        report.address.presentation_id.as_u64(),
                    ui_runtime_id = report.address.ui_runtime_id.as_u64(),
                    consecutive_failures,
                    error = %error_text,
                    "frame pipeline failed; frame dropped for this presentation only — \
                     siblings keep framing, last presented frame is retained"
                );
            }
            FrameFailureKind::DeviceLost { recovery } => {
                tracing::warn!(
                    { flui_foundation::diagnostics::PRESENTATION_ID } =
                        report.address.presentation_id.as_u64(),
                    ui_runtime_id = report.address.ui_runtime_id.as_u64(),
                    consecutive_failures,
                    ?recovery,
                    "GPU device lost; frame dropped, retried after the backoff while the \
                     renderer's owner rebuilds the device"
                );
            }
            FrameFailureKind::GpuFault { fault } => {
                tracing::warn!(
                    { flui_foundation::diagnostics::PRESENTATION_ID } =
                        report.address.presentation_id.as_u64(),
                    ui_runtime_id = report.address.ui_runtime_id.as_u64(),
                    consecutive_failures,
                    %fault,
                    "the GPU refused the frame's work; frame dropped and retried, the device \
                     rebuilt after a run of refused frames"
                );
            }
            FrameFailureKind::RecoveredPanic {
                at,
                view_type_id,
                hook,
                message,
                internal_invariant,
                panic_location,
                context,
            } => {
                let context_text = detail.context_text(context);
                tracing::error!(
                    { flui_foundation::diagnostics::PRESENTATION_ID } =
                        report.address.presentation_id.as_u64(),
                    ui_runtime_id = report.address.ui_runtime_id.as_u64(),
                    consecutive_failures,
                    internal_invariant,
                    ?at,
                    ?view_type_id,
                    ?hook,
                    panic_message = %message,
                    panic_location = ?panic_location,
                    context = %context_text,
                    "lifecycle panic contained; frame continued for this presentation"
                );
            }
            FrameFailureKind::PaintPanic {
                render_object,
                render_id,
                site,
                message,
                internal_invariant,
                panic_location,
                context,
                unreported,
            } => {
                let context_text = detail.context_text(context);
                tracing::error!(
                    { flui_foundation::diagnostics::PRESENTATION_ID } =
                        report.address.presentation_id.as_u64(),
                    ui_runtime_id = report.address.ui_runtime_id.as_u64(),
                    internal_invariant,
                    render_object,
                    render_id = %render_id,
                    %site,
                    panic_message = %message,
                    panic_location = ?panic_location,
                    context = %context_text,
                    unreported,
                    "render object paint panic contained; its box is filled and its subtree \
                     left out until it is marked again"
                );
            }
            FrameFailureKind::CallbackPanic {
                message,
                internal_invariant,
                panic_location,
            } => {
                tracing::error!(
                    { flui_foundation::diagnostics::PRESENTATION_ID } =
                        report.address.presentation_id.as_u64(),
                    ui_runtime_id = report.address.ui_runtime_id.as_u64(),
                    consecutive_failures,
                    internal_invariant,
                    panic_message = %message,
                    panic_location = ?panic_location,
                    "application callback panic contained; the ui_runtime keeps running"
                );
            }
            FrameFailureKind::DestructorPanic {
                destroyed,
                message,
                internal_invariant,
                panic_location,
            } => {
                tracing::error!(
                    { flui_foundation::diagnostics::PRESENTATION_ID } =
                        report.address.presentation_id.as_u64(),
                    ui_runtime_id = report.address.ui_runtime_id.as_u64(),
                    internal_invariant,
                    destroyed,
                    panic_message = %message,
                    panic_location = ?panic_location,
                    "the destructor of a removed view or render object panicked; the rest of \
                     what was removed is destroyed"
                );
            }
        }));
        let handler = handler.borrow().clone();
        if let Some(handler) = handler {
            // Keep the owning envelope outside the callback's unwind boundary.
            // It may be the final owner after callback-driven unregistration.
            let failed = match catch(|| handler.call(&report)) {
                Ok(()) => catch(|| drop(handler)).is_err(),
                Err(_callback) => {
                    // The envelope is destroyed under containment after the
                    // callback failed too, before the callback's payload
                    // (ADR-0281 §3).
                    drop_contained(handler);
                    true
                }
            };
            if failed {
                drop(catch(|| {
                    tracing::error!(
                        { flui_foundation::diagnostics::PRESENTATION_ID } =
                            report.address.presentation_id.as_u64(),
                        ui_runtime_id = report.address.ui_runtime_id.as_u64(),
                        "FrameFailureHandler delivery failed; the frame failure remains contained"
                    );
                }));
            }
        }
    }
}

/// A sampling failure queued for delivery after the pass, with the readers of its log entry
/// still to wake.
pub(crate) struct QueuedSamplingReport {
    report: FrameFailureReport,
    wakes: Option<ReaderWakes>,
}

/// An owned report handoff with no runtime reference or outstanding tree loan.
/// The shared handler slot observes replacement between reports without making
/// an embedder participate in the owner runtime's checkout protocol.
pub(crate) struct PendingSamplingReports {
    reports: Vec<QueuedSamplingReport>,
    handler: Rc<RefCell<Option<FrameFailureHandler>>>,
    detail: FrameFailureDetail,
}

impl PendingSamplingReports {
    pub(crate) fn deliver(self) {
        for QueuedSamplingReport { report, wakes } in self.reports {
            if let Some(wakes) = wakes {
                wakes.wake();
            }
            UiRuntime::deliver_failure_report_to(&self.handler, self.detail, report);
        }
    }
}
