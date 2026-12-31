//! Presentations hosted by a `UiRuntime`: installation, entry, per-presentation access, hide and close.

use super::UiRuntime;
use crate::presentation::{PresentationState, PresentationWindow};
use flui_foundation::{PresentationId, panic::FirstPanic};
use flui_interaction::binding::GestureBinding;
#[cfg(any(test, feature = "testing"))]
use flui_interaction::focus::FocusManager;
use flui_view::__runtime::GlobalKeyRegistryComposite;
#[cfg(any(test, feature = "testing"))]
use std::rc::Rc;

impl UiRuntime {
    pub(crate) fn presentation_ids(&self) -> impl Iterator<Item = PresentationId> + '_ {
        self.presentations.iter().map(PresentationState::id)
    }

    pub(crate) fn reserve_presentation(&mut self) {
        self.presentations.reserve_presentation();
    }

    /// Set one presentation's input policy, preserving active contact admission.
    ///
    /// # Errors
    /// Returns an unavailable error for a stale presentation, or the binding's
    /// mode-change error while a contact admitted the previous policy.
    pub fn set_pointer_resampling(
        &self,
        id: PresentationId,
        policy: crate::presentation::PointerResampling,
    ) -> Result<(), crate::presentation::PointerResamplingError> {
        let presentation = self
            .presentations
            .get(id)
            .ok_or(crate::presentation::PointerResamplingError::PresentationUnavailable)?;
        presentation.gestures().set_resampling_enabled(
            policy == crate::presentation::PointerResampling::FrameAligned,
        )?;
        Ok(())
    }

    /// Current presentation incarnation.
    #[must_use]
    pub fn presentation_id(&self) -> PresentationId {
        self.presentations.primary().id()
    }

    /// True if `id` names this UI runtime's ONLY currently-hosted presentation.
    ///
    /// `runner.rs`'s `RuntimeTask::ClosePresentation` handling reads this
    /// BEFORE calling [`Self::close_presentation_entered`]: closing the
    /// UI runtime's sole presentation would leave the forest empty, and every
    /// other method on this UI runtime (`widgets()`, `presentation_id()`, a
    /// future frame pump) assumes `PresentationForest::primary()` always
    /// resolves — closing the last presentation is closing the UI runtime, and
    /// must route there instead (see that match arm's own doc).
    #[must_use]
    pub fn is_sole_presentation(&self, id: PresentationId) -> bool {
        self.presentations.len() == 1 && self.presentations.get(id).is_some()
    }

    /// The presentation id that would become this UI runtime's PRIMARY if `id`
    /// were removed right now — WITHOUT actually removing it.
    ///
    /// Owner close delivery reads this before teardown/dispose hooks. It
    /// withdraws the closing address from logical and native routing before
    /// those hooks can reenter, while retaining the surviving primary's route.
    /// Reentrant work addressed to the closing presentation must be refused,
    /// never redirected to the survivor.
    ///
    /// Mirrors exactly what `PresentationForest::remove`'s `Vec::remove`
    /// shift produces: if `id` is the CURRENT primary, the new primary is
    /// whichever presentation is next in mount order; otherwise removing
    /// `id` cannot move index 0 at all, so the primary is unchanged.
    /// `None` only if `id` names the UI runtime's only presentation — unreachable
    /// from that same dispatch handling, which checks
    /// [`Self::is_sole_presentation`] first and never reaches this call in
    /// that case.
    #[must_use]
    pub fn primary_id_excluding(&self, id: PresentationId) -> Option<PresentationId> {
        if self.presentations.primary().id() != id {
            return Some(self.presentations.primary().id());
        }
        self.presentations
            .iter()
            .find(|presentation| presentation.id() != id)
            .map(PresentationState::id)
    }

    /// Number of presentations this UI runtime currently hosts — for the
    /// isolation test suite (production topology allows any number).
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn presentation_count(&self) -> usize {
        self.presentations.len()
    }

    /// This UI runtime's `WidgetsBinding` for the presentation named `id` — for
    /// the isolation test suite, which uses it to register a `GlobalKey`
    /// directly into a NON-primary presentation without going through
    /// [`Self::enter`] (registration itself needs no active composite; only
    /// resolution via [`flui_view::GlobalKey::current_element`] does).
    ///
    /// # Panics
    ///
    /// If `id` names no presentation of this UI runtime.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn presentation_widgets_for_test(
        &self,
        id: PresentationId,
    ) -> &flui_view::__runtime::WidgetsBinding {
        self.presentations
            .get(id)
            .expect("BUG: presentation_widgets_for_test called with an unknown id")
            .widgets()
    }

    /// This UI runtime's `GestureBinding` for the presentation named `id` — the
    /// addressed counterpart to [`Self::gestures`] (primary-only), for the
    /// tests proving focus-loss cancellation reaches exactly the binding
    /// the addressed presentation's pointer input lands in.
    ///
    /// # Panics
    ///
    /// If `id` names no presentation of this UI runtime.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn presentation_gestures_for_test(&self, id: PresentationId) -> &GestureBinding {
        self.presentations
            .get(id)
            .expect("BUG: presentation_gestures_for_test called with an unknown id")
            .gestures()
    }

    /// Assemble another presentation for this UI runtime, sharing its exact
    /// `GlobalKeyScope` and UI runtime-level dispatch handles — WITHOUT
    /// installing it into the forest yet. Deliberately split from
    /// [`Self::install_presentation`] below: a caller that must register a
    /// `WindowRegistry` mapping before this presentation is safely
    /// dispatchable (`runner.rs::install_presentation_alongside`) can do so
    /// BETWEEN assembly and installation — if registration fails, the
    /// assembled-but-never-installed `PresentationState` is simply dropped
    /// (no forest membership to roll back; its construction has no
    /// observable side effect on anything this UI runtime shares, since nothing
    /// has attached/mounted into it yet).
    ///
    /// `window` becomes this presentation's own native window (cursor,
    /// haptics, redraw-poke — see `PresentationState::new`'s wiring).
    /// Its pipeline is seeded with the scale of the window's snapshot before
    /// construction — the same DPR-before-first-frame ordering
    /// the UI runtime's constructor uses for its own primary presentation
    /// (there, the caller reads the window's scale factor and passes it in
    /// as `device_pixel_ratio`; here, `window` is already in hand, so this
    /// method reads it directly instead of requiring every caller to
    /// remember to). Without this, a non-primary presentation's
    /// `RenderView` and first frame would disagree with its OWN window's
    /// actual scale — silently defaulting to `1.0` regardless of what
    /// the window's snapshot actually reports.
    ///
    /// # Errors
    ///
    /// [`RefusedAssembly`](super::RefusedAssembly) with the window when the render id
    /// domain's table leased the presentation's owner no seal (ADR-0565 §3).
    pub fn assemble_presentation(
        &self,
        window: impl Into<PresentationWindow>,
    ) -> Result<PresentationState, super::RefusedAssembly> {
        self.presentation_factory().assemble(window.into())
    }

    /// Install an already-[`assembled`](Self::assemble_presentation)
    /// presentation into this UI runtime's forest — the production entry point.
    ///
    /// The caller is responsible for minting this presentation's
    /// `WindowRegistry` mapping BEFORE calling this (typically between
    /// `assemble_presentation` and this call) — `UiRuntime` has no access to
    /// that registry (ADR-0037 §2), exactly the same split
    /// [`Self::close_presentation_entered`]'s own doc states for teardown.
    /// `runner.rs::install_presentation_alongside` is that caller in
    /// production; `Self::install_second_presentation_for_test`
    /// (`cfg(test)`-only, no stable link target in a non-test doc build) is
    /// the test-only counterpart for `UiRuntime`-only tests that never touch
    /// `AppRuntime`/`WindowRegistry` at all.
    pub fn install_presentation(&mut self, presentation: PresentationState) -> PresentationId {
        let presentation_id = presentation.id();
        let snapshot = self.preferences.borrow().clone();
        let unknown = flui_platform::SystemPreferences::default();
        let application_locales = self.application_locales.borrow().clone();
        presentation
            .media_query
            .update(|data| data.application_locales = application_locales);
        presentation.set_motion_override(self.motion_override.get());
        presentation.set_error_view_builder(self.error_view_builder.get());
        // A window installed covered owes its surface as one covered later does, in this
        // runtime's session.
        presentation.follow_sight(self.session.get(), presentation.clock().now());
        super::preferences::publish(
            &presentation,
            snapshot
                .as_ref()
                .map_or(&unknown, |snapshot| &snapshot.values),
            flui_foundation::MonotonicClock::now(&self.clock),
        );
        self.drag.attach_presentation(
            presentation_id,
            presentation.window_id(),
            presentation.hit_test_handle(),
        );
        // Installing runs no user code and moves no focus: the window's
        // snapshot, which the host delivers next inside the owner's turn,
        // takes the focus from its siblings (forgetting their held keys and
        // cancelling their pointer sequences) and delivers the change to the
        // application's lifecycle (ADR-0345 §2). Clearing the siblings'
        // focus here would leave that transfer nothing to do.
        self.seed_presentation_lifecycle(&presentation);
        self.presentations.install(presentation);
        presentation_id
    }

    /// What presentation `id`'s next frame clears to: its window's colour, transparent where the
    /// window system draws a backdrop behind it (ADR-0469 §1). `None` when the presentation is not
    /// hosted here.
    #[must_use]
    pub fn scene_background(&self, id: PresentationId) -> Option<flui_layer::SceneBackground> {
        Some(self.presentations.get(id)?.scene_background())
    }

    /// The handle widgets start drag sessions with (ADR-0211). Weak: it does
    /// not keep the runtime's sessions alive. Widgets reach it through their
    /// presentation; a test drives sessions with it directly.
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn drag_handle(&self) -> flui_interaction::drag::DragHandle {
        self.drag.handle()
    }

    /// Enter the OS drag sessions that drags decided on since the last call:
    /// each is handed to its presentation's window, which may run a modal loop
    /// inside. A window that cannot start one sends the drag back to its window.
    ///
    /// Call at the outermost quiescent point, with no dispatch, borrow or frame
    /// in progress (ADR-0211 §7). A runtime published to an
    /// [`OwnerHost`](crate::owner::OwnerHost) needs no call: the host enters them
    /// when its outermost callback finishes. This is for a runtime driven
    /// without one.
    ///
    /// # Panics
    ///
    /// With the first panic of a start or of a refusal's observer, once every
    /// session was started or sent back to its window.
    pub fn enter_pending_os_drags(&self) {
        let mut first = FirstPanic::new();
        let refused = start_os_drags(self.take_os_drag_starts(), &mut first);
        // Drag refusals are told contained so the first failure is kept.
        first.contain(|| self.os_drags_refused(refused));
        first.resume();
    }

    /// Whether a drag decided on an OS session the host has not entered yet.
    pub(crate) fn has_pending_os_drags(&self) -> bool {
        self.drag.has_pending_os_drags()
    }

    /// The OS sessions to start, each with its window's drag source. Nothing is
    /// started here: the caller starts them with the runtime released, so the
    /// OS loop a start runs can deliver to this runtime.
    pub(crate) fn take_os_drag_starts(&self) -> Vec<OsDragEntry> {
        self.enter(|ui_runtime| {
            ui_runtime
                .drag
                .take_pending_os_drags()
                .into_iter()
                .map(|pending| OsDragEntry {
                    source: ui_runtime
                        .presentations
                        .get(pending.presentation)
                        .and_then(|presentation| {
                            presentation.with_window(|window| window.drag_source())
                        })
                        .flatten(),
                    pending,
                })
                .collect()
        })
    }

    /// Send the drags whose OS session could not start back to their windows.
    pub(crate) fn os_drags_refused(&self, refused: Vec<OsDragRefusal>) {
        if refused.is_empty() {
            return;
        }
        // Each refusal tells its source's observer; one that panics leaves the
        // rest told, and the first failure is the one that propagates.
        self.enter(|ui_runtime| {
            let mut first = FirstPanic::new();
            for (key, error) in refused {
                // A drag refusal receiver runs contained so the others are told.
                first.contain(|| {
                    ui_runtime.drag.os_drag_refused(key, error);
                });
            }
            first.resume();
        });
    }

    /// [`Self::install_presentation`], with a throwaway test window — for
    /// `UiRuntime`-only tests (this module's own `mod tests`, plus
    /// `runner.rs`'s dispatch-seam tests) that exercise a genuine
    /// multi-presentation UI runtime WITHOUT ever touching `AppRuntime`'s
    /// `WindowRegistry` — that layer is a different module's own test
    /// concern (`runner.rs`'s `install_presentation_alongside`, exercised by
    /// the three tests that need a REAL window mapping for the second
    /// presentation). `pub(crate)` so `runner.rs`'s own tests that only need
    /// forest membership, never registry routing, can still use it.
    #[cfg(test)]
    pub(crate) fn install_second_presentation_for_test(&mut self) -> PresentationId {
        let window: Rc<dyn flui_platform::PlatformWindow> =
            Rc::new(flui_platform::testing::MockWindow::new().focused(false));
        let presentation = self
            .assemble_presentation(window)
            .expect("the presentation is assembled");
        self.install_presentation(presentation)
    }

    /// The presentation keyboard input currently routes to
    /// (`FocusCoordinator`) — for the isolation suite proving
    /// `WindowFocus` events move it.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn active_presentation_for_test(&self) -> PresentationId {
        self.focus_coordinator.active()
    }

    /// Whether `id`'s own [`FrameClock`](flui_scheduler::FrameClock) is
    /// currently marked hidden — for
    /// the isolation suite (`runner.rs`) proving `WindowVisibility` events
    /// gate exactly the presentation they were addressed to, never a
    /// sibling's. `None` if `id` is not resident (already closed, or a
    /// forged/mixed address).
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn presentation_hidden_for_test(&self, id: PresentationId) -> Option<bool> {
        self.presentations.get(id).map(|p| p.clock().is_hidden())
    }

    /// Whether `id` has begun closing: a close was carried out, now or when
    /// the last hold on it was released, or the UI runtime is stopping. For
    /// the testing kit, which reports a close the platform would see. `None`
    /// if `id` is not resident.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn presentation_closing_for_test(&self, id: PresentationId) -> Option<bool> {
        self.presentations
            .get(id)
            .map(|presentation| presentation.closing_requested.get())
    }

    /// Hands `request` to the door of presentation `id`,
    /// `PresentationState::dispatch_semantics_action`, and answers what the door answers: the
    /// testing kit's route to the door the hosts and the development agent pass, its closing
    /// checks and the tap regions' activation included (ADR-0424 §7).
    ///
    /// # Errors
    ///
    /// [`SemanticsActionError::PresentationClosed`](flui_semantics::SemanticsActionError::PresentationClosed)
    /// when `id` is not resident or is closing; the error of the request's resolution
    /// otherwise.
    #[cfg(any(test, feature = "testing"))]
    pub fn dispatch_semantics_action_for_test(
        &self,
        id: PresentationId,
        request: flui_semantics::SemanticsActionRequest,
    ) -> Result<flui_semantics::ActionOutcome, flui_semantics::SemanticsActionError> {
        self.presentations.get(id).map_or(
            Err(flui_semantics::SemanticsActionError::PresentationClosed),
            |presentation| presentation.dispatch_semantics_action(request),
        )
    }

    /// The device pixel ratio `id`'s render pipeline paints and publishes
    /// semantics bounds at — for the dispatcher test proving a `Resized`
    /// event rescales exactly the presentation it was addressed to. `None`
    /// if `id` is not resident.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn presentation_device_pixel_ratio_for_test(&self, id: PresentationId) -> Option<f64> {
        self.presentations.get(id).map(|presentation| {
            presentation
                .renderer()
                .root_pipeline_owner()
                .device_pixel_ratio()
                .get()
        })
    }

    /// The retained-scene totals of `id`, for a test kit that reports what a
    /// frame's patch cost. `None` if `id` is not resident, or while a frame
    /// holds its scene.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn presentation_scene_totals_for_test(
        &self,
        id: PresentationId,
    ) -> Option<crate::testing::SceneTotals> {
        self.presentations
            .get(id)
            .and_then(|presentation| presentation.scene.totals().ok())
    }

    /// The most recently recorded [`FrameSnapshot`](flui_scheduler::FrameSnapshot)
    /// of `id`'s frame clock, without allocating. `None` if `id` is not
    /// resident or has not recorded a frame yet.
    #[must_use]
    pub fn latest_frame_snapshot(
        &self,
        id: PresentationId,
    ) -> Option<flui_scheduler::FrameSnapshot> {
        self.presentations
            .get(id)
            .and_then(|presentation| presentation.clock().latest_frame())
    }

    /// Whether `id`'s pipeline holds a semantics tree: something (assistive
    /// technology, or an agent) asked for one and a frame has run since. `None`
    /// if `id` is not resident.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn presentation_collects_semantics_for_test(&self, id: PresentationId) -> Option<bool> {
        self.presentations.get(id).map(|presentation| {
            presentation
                .pipeline()
                .with(|pipeline| pipeline.semantics_owner().is_some())
        })
    }

    /// This UI runtime's own scheduler — the strong root. `runner.rs`'s
    /// UI runtime-scoped lifecycle sites (`UiRuntime::update_host_lifecycle`, the
    /// per-backend frame pumps) read through here instead of a process-global
    /// singleton; see [`Self::scheduler`]'s field doc for the ownership
    /// story.
    #[must_use]
    pub fn scheduler(&self) -> &flui_scheduler::UpdateScheduler {
        &self.scheduler
    }

    /// This UI runtime's owner-local frame state (its post-frame queue and async
    /// tasks). Test-only: production drives every frame through
    /// [`Self::pump`], whose frame drive passes it to
    /// `OwnerFrame::drive_frame` itself so no host can drive a frame
    /// that forgets it. A test that hand-assembles a frame drive passes it the
    /// same way — by parameter, the same reason [`Self::scheduler`] exists
    /// rather than a process-global lookup.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn owner_frame(&self) -> &flui_scheduler::OwnerFrame {
        &self.owner_frame
    }

    /// Enter this UI runtime's owner scope.
    ///
    /// A composite `GlobalKey` registry spanning every presentation this
    /// UI runtime hosts (ADR-0043 §1) is active for the entire dynamic
    /// extent of `f`, including lifecycle/build callbacks — whole-frame,
    /// exactly as a single presentation's own registry always was: command
    /// drains, deferred arena resolutions, and hot-reload reassemble all
    /// resolve keys UI runtime-wide regardless of which presentation's own
    /// segment is running. Nested entry is stack-shaped and panic unwinding
    /// restores the previously active ui_runtime.
    ///
    /// Does NOT activate the owner frame: `PostFrameHandle`
    /// addresses its lane directly (a `Weak` pointer minted once per
    /// presentation), so `schedule` needs no ambient "active lane"
    /// scope to succeed. The frame drive drains that lane by passing it
    /// explicitly through `OwnerFrame::drive_frame`, not by anything entered here.
    pub fn enter<R>(&self, f: impl FnOnce(&Self) -> R) -> R {
        self.interaction_lane.enter(|| {
            let composite = GlobalKeyRegistryComposite::assemble(
                self.presentations.iter().map(PresentationState::widgets),
            );
            composite.enter(|| f(self))
        })
    }

    /// The primary presentation's owner-local widgets binding. For the host
    /// only: a caller that drives the tree through it outside
    /// [`Self::enter`] bypasses the UI runtime's entry scope.
    #[must_use]
    pub fn widgets(&self) -> &flui_view::__runtime::WidgetsBinding {
        self.presentations.primary().widgets()
    }

    /// The presentation whose `BuildOwner` holds the graph that minted `slot`,
    /// with that owner's writer source. `None` once that presentation has
    /// closed, or for a slot minted outside this UI runtime.
    ///
    /// Each binding's read lock is released before this returns, so the
    /// caller runs the write with no lock held.
    pub(super) fn signal_writer_for(
        &self,
        slot: flui_view::SignalSlot,
    ) -> Option<(&PresentationState, flui_view::WriterSource)> {
        self.presentations.iter().find_map(|presentation| {
            presentation
                .widgets()
                .with_build_owner(|owner| owner.writer_source_for(slot))
                .map(|source| (presentation, source))
        })
    }

    /// The PRIMARY presentation's live root media-query source (see the field
    /// doc).
    ///
    /// Infallible by this UI runtime's own invariant: a UI runtime always hosts at least
    /// one presentation, and [`Self::presentation_id`] is that primary — so
    /// the root-attach paths that wrap a tree in `MediaQueryRoot` can call
    /// this directly. An event ADDRESSED to a particular presentation (a
    /// resize, safe-area or appearance report stamped at enqueue time) must
    /// use [`Self::media_query_for`] instead: that id travels through a queue
    /// shared by every presentation the UI runtime hosts, so it can name a
    /// presentation that was closed before the event was delivered.
    pub(crate) fn media_query(&self) -> &std::rc::Rc<crate::media_query_root::MediaQuerySource> {
        &self.presentations.primary().media_query
    }

    /// The ADDRESSED presentation's live root media-query source, or `None`
    /// when this UI runtime no longer hosts it.
    ///
    /// `None` is an ordinary outcome of addressed delivery, not a bug: an
    /// event is admitted when it is ENQUEUED (its dispatcher's address is in
    /// the registry then) and delivered later, in FIFO order, behind whatever
    /// was already queued. A close for that same presentation enqueued in
    /// between therefore runs first and removes it, leaving this lookup with
    /// nothing to write to. Every sibling addressed handler in this UI runtime
    /// ([`Self::handle_input_addressed`], [`Self::update_window_focus`],
    /// [`Self::update_window_execution`]) treats that same interleaving the
    /// same way: drop the addressed effect, keep the UI runtime-wide one.
    pub(crate) fn media_query_for(
        &self,
        id: PresentationId,
    ) -> Option<&std::rc::Rc<crate::media_query_root::MediaQuerySource>> {
        self.presentations
            .get(id)
            .map(|presentation| &presentation.media_query)
    }

    /// The host observed `brightness` in presentation `id`'s window: the one the window shows,
    /// which is another while one is emulated. `None` when this UI runtime no longer hosts `id`.
    pub(crate) fn observe_brightness_for(
        &self,
        id: PresentationId,
        brightness: flui_platform::Brightness,
    ) -> Option<flui_platform::Brightness> {
        (self.presentations.get(id))
            .map(|presentation| presentation.emulation.observe_brightness(brightness))
    }

    /// Hold `keyboard` as presentation `id`'s soft-keyboard inset: each frame
    /// samples it at its vsync while it moves (ADR-0277 §3); the window-state
    /// operation that holds it asks for the first of those frames. Nothing when
    /// this UI runtime no longer hosts `id`.
    pub(crate) fn hold_keyboard_inset_for(
        &self,
        id: PresentationId,
        keyboard: flui_platform::SoftKeyboard,
    ) {
        if let Some(presentation) = self.presentations.get(id) {
            presentation.keyboard.set(keyboard);
        }
    }

    /// Write `presentation`'s moving keyboard into its `view_insets` at
    /// `vsync`, the time of the frame being built, and ask for the next frame
    /// until the motion ends: the frame that reaches the end publishes the
    /// target and asks for no more.
    pub(super) fn sample_keyboard_inset(
        &self,
        presentation: &PresentationState,
        vsync: flui_platform::EventTime,
    ) {
        let keyboard = presentation.keyboard.get();
        if keyboard.motion().is_none() {
            return;
        }
        let occlusion = keyboard.at(vsync);
        let settled = keyboard.settles_at().is_none_or(|end| vsync >= end);
        if settled {
            presentation.keyboard.set(keyboard.settled());
        }
        presentation
            .media_query
            .update(|data| data.view_insets = occlusion);
        if !settled {
            self.request_redraw_for(presentation);
        }
    }

    /// The primary presentation's gesture binding.
    #[must_use]
    pub fn gestures(&self) -> &GestureBinding {
        self.presentations.primary().gestures()
    }

    /// Cancel in-flight pointer sequences on the ADDRESSED presentation's
    /// own gesture binding, and drop the open sequences its held pointer
    /// queue still waits to replay (`HeldPointerQueue::drop_open_sequences`).
    ///
    /// Pointer input routes per presentation
    /// ([`Self::handle_input_addressed`] dispatches to
    /// `presentation.gestures()`), so a focus-loss cancellation must reach
    /// the same binding that presentation's Downs landed in — the
    /// UI runtime-level [`Self::gestures`] wrapper is primary-only, and under a
    /// shared-UI runtime window policy it would cancel a sibling presentation's
    /// sequences while leaving the defocused window's own drag stranded. A
    /// presentation this UI runtime no longer hosts is a traced no-op, matching
    /// the addressed-input path's posture for the same race.
    pub(crate) fn cancel_pointer_sequences_for(&self, presentation_id: PresentationId) {
        let Some(presentation) = self.presentations.get(presentation_id) else {
            tracing::debug!(
                { flui_foundation::diagnostics::PRESENTATION_ID } = presentation_id.as_u64(),
                "dropping a pointer-sequence cancellation addressed to a presentation this \
                 ui_runtime no longer hosts"
            );
            return;
        };
        // Held input first: an open sequence still waiting for a commit
        // would otherwise replay its Down after this cancel and open a route
        // whose Up went to another window. No user code runs while the queue
        // is borrowed.
        presentation
            .held_pointer_input()
            .borrow_mut()
            .drop_open_sequences();
        presentation.gestures().cancel_active_pointers();
    }

    /// Focus state for the UI runtime's current primary presentation.
    /// [`Self::handle_input_addressed`] reads the ADDRESSED
    /// presentation's own `focus_manager()` directly instead of through this
    /// primary-only wrapper; kept for the tests that still exercise a
    /// single-presentation UI runtime's focus tree without addressing.
    // Test-only: production input dispatch reads the addressed
    // presentation's own `focus_manager()` (`handle_input_addressed`).
    #[must_use]
    #[cfg(any(test, feature = "testing"))]
    pub fn focus_manager(&self) -> Rc<FocusManager> {
        self.presentations.primary().focus_manager()
    }

    /// Presentation `id`'s external-texture registry, which its host
    /// drains before each frame renders. `None` for an unknown presentation.
    #[must_use]
    pub fn texture_registry(&self, id: PresentationId) -> Option<flui_layer::TextureRegistry> {
        self.presentations
            .get(id)
            .map(|presentation| presentation.texture_registry().clone())
    }

    /// Weak text-input capability for this exact presentation.
    #[must_use]
    #[cfg(any(test, feature = "testing"))]
    pub fn text_input_handle(&self) -> flui_interaction::text_input::TextInputHandle {
        self.presentations.primary().text_input_handle()
    }

    /// Reassemble every mounted presentation with the code now loaded, keeping every `State`
    /// (ADR-0393 §1) and adopting into `image` the elements an earlier image built (ADR-0394 §2).
    /// Runs under the whole-frame composite `enter()` already activates, so a key resolved
    /// mid-fan-out still finds any presentation's tree; every presentation reassembles whatever
    /// the others did. A presentation whose reassemble panics (an image's code, a retained
    /// annotation's `Drop`) does not stop the others: `first` holds its panic, for the caller to
    /// raise once its own bookkeeping is done, and the adoptions are those of the presentations
    /// that finished. The last handle on the image, and the loader's `Drop` with it, may be this
    /// call's, so it is dropped under `first` too. `None` when no presentation is mounted.
    #[cfg(feature = "hot-reload")]
    pub(crate) fn reassemble_presentations(
        &self,
        image: flui_view::dev_reload::ReassembleImage,
        first: &mut FirstPanic,
    ) -> Option<flui_view::dev_reload::Adoptions> {
        let mut all: Option<flui_view::dev_reload::Adoptions> = None;
        for presentation in self.presentations.iter() {
            let adoptions = first.contain(|| presentation.reassemble(image.clone()));
            let all = all.get_or_insert_with(flui_view::dev_reload::Adoptions::default);
            if let Some(adoptions) = adoptions {
                all.merge(adoptions);
            }
        }
        first.contain(move || drop(image));
        all
    }

    /// Reassemble every mounted presentation with the code now loaded, adopting into `image` the
    /// elements an earlier image built, and redraw when there was one (ADR-0393 §1, ADR-0394 §2).
    /// Says which elements stay behind; `None` when no presentation is mounted. A panic of one
    /// presentation's reassemble is held in `first` after the others ran and the redraw is
    /// requested as after any reassemble, its wake (the host's code) under `first` as well: the
    /// caller raises the first panic with [`FirstPanic::resume`] once it has recorded the
    /// reassemble.
    #[cfg(feature = "hot-reload")]
    pub fn perform_reassemble_entered(
        &self,
        image: flui_view::dev_reload::ReassembleImage,
        first: &mut FirstPanic,
    ) -> Option<flui_view::dev_reload::Adoptions> {
        let adoptions = self.reassemble_presentations(image, first);
        if adoptions.is_some() {
            first.contain(|| self.request_redraw());
        }
        adoptions
    }

    /// What every mounted presentation's tree did since its last reassemble with the elements an
    /// update or a mount found behind (ADR-0394 §2), taken: a refused one raises to a restart.
    #[cfg(feature = "hot-reload")]
    pub fn take_adoptions_entered(&self) -> flui_view::dev_reload::Adoptions {
        let mut all = flui_view::dev_reload::Adoptions::default();
        for presentation in self.presentations.iter() {
            all.merge(presentation.take_adoptions());
        }
        all
    }

    /// The view types of every mounted presentation's elements still behind the image its tree
    /// keeps (ADR-0394 §2), each named once: what the outcome of a reassemble names once the
    /// frame after it ends.
    #[cfg(feature = "hot-reload")]
    pub fn behind_entered(&self) -> flui_view::dev_reload::Adoptions {
        let mut all = flui_view::dev_reload::Adoptions::default();
        for presentation in self.presentations.iter() {
            all.merge(presentation.behind());
        }
        all
    }

    /// Gate `presentation_id`'s own
    /// [`FrameClock`](flui_scheduler::FrameClock) on whether its window can be
    /// seen (`WindowObservation::Visibility`), beside the UI runtime-wide
    /// `AppLifecycleState` the same observation drives. A stale or unknown
    /// `presentation_id` (already closed, or a forged or mixed address) is a
    /// traced no-op, as in [`Self::notify_presentation_focus_gained`].
    ///
    /// While hidden, [`FrameClock::poll`](flui_scheduler::FrameClock::poll)
    /// skips the presentation's segment with its demand retained, and its tree
    /// work wakes no host (`has_pending_tree_work`); the one frame it draws is
    /// the one it owes a kept surface while covered (`PresentationState::follow_sight`,
    /// ADR-0357). Shown again, it wakes the runtime when its clock's demand or any frame
    /// work waits (tree work, a kept `schedule_frame`), unconditionally rather than through
    /// [`FrameClock::try_arm_redraw_request`](flui_scheduler::FrameClock::try_arm_redraw_request),
    /// whose latch may still be armed from a poke the loop delivered and
    /// wasted while the presentation was hidden.
    pub(crate) fn set_presentation_hidden(&self, presentation_id: PresentationId, hidden: bool) {
        let Some(presentation) = self.presentations.get(presentation_id) else {
            tracing::debug!(
                { flui_foundation::diagnostics::PRESENTATION_ID } = presentation_id.as_u64(),
                "dropping a visibility change for a presentation this ui_runtime no longer hosts"
            );
            return;
        };
        let shown_again = presentation.clock().is_hidden() && !hidden;
        presentation.clock().set_hidden(hidden);
        // What the window owes its surface while unseen is read from the state that made it so.
        presentation.follow_sight(self.session.get(), presentation.clock().now());
        if shown_again {
            // A withdrawal of its surface from here on is a new one, ridden out at the display
            // rate once any dropped-frame wait already running ends (ADR-0335 §2).
            presentation.clear_not_shown_streak();
        }
        presentation.sync_haptics_visibility();
        // An unseen presentation asks for no frame, so the tree work and the post-frame
        // callbacks it gathered meanwhile may never have reached its clock's demand: any of
        // them is what the shown window draws now.
        let shown_work = presentation.has_frame_work()
            || presentation.gestures().has_pending_motion()
            || (presentation.frame_commit_state() == crate::epoch::FrameCommitState::Committed
                && presentation.gestures().has_pending_hover_refresh());
        if !hidden
            && (!presentation.clock().demand_mask().is_empty() || (shown_again && shown_work))
        {
            self.wake_frame();
        }
    }

    /// Close and remove exactly one presentation from this UI runtime's forest.
    ///
    /// Called from `runner.rs`'s `dispatch_platform_ui_runtime` loop, which
    /// special-cases `RuntimeTask::ClosePresentation` to call this with
    /// `&mut self` directly (the UI runtime sits checked out of `AppRuntime`'s
    /// registry as an owned local at that point, so `&mut` is naturally
    /// available — no other caller reaches this method). That same
    /// dispatch has ALREADY set `dispatched_ui_runtime_id` for the whole
    /// checkout, so a dispose callback this method's own step 3 runs is
    /// covered by the identical TLS deferral guard every other UI runtime-map
    /// mutation already respects: one deferral authority, not a second one
    /// to keep in sync with it. See `runner.rs::close_presentation` for the
    /// request-shaped public entry point (`enqueue + wake`) that gets here.
    ///
    /// A no-op (returns `false`) if `id` does not name a presentation this
    /// UI runtime currently hosts.
    ///
    /// # Contract — six steps, in order
    ///
    /// 1. **Unregistering this presentation's window mapping from the
    ///    process-wide `WindowRegistry` is NOT this method's job.**
    ///    `UiRuntime` has no access to that registry (`AppRuntime`-owned,
    ///    ADR-0037 §2's single authority) — the caller must have already
    ///    removed the registry entry before calling this. The real (and
    ///    today's only) caller is `dispatch_platform_ui_runtime`'s
    ///    `RuntimeTask::ClosePresentation` handling in `runner.rs`, NOT
    ///    `AppRuntime`'s UI runtime-teardown path (`apply_uninstall`/
    ///    `teardown_platform_ui_runtime` close a WHOLE UI runtime and never call this
    ///    method at all — a UI runtime's own `Drop` closes every remaining
    ///    presentation directly). That dispatch handling unregisters this
    ///    exact presentation's own window mapping first when a SIBLING
    ///    presentation is staying open, and routes to a full UI runtime
    ///    uninstall instead of calling this method at all when `id` names
    ///    the UI runtime's only presentation (seeing [`Self::is_sole_presentation`]
    ///    return `true`) — this method's own contract never has to reason
    ///    about leaving the forest empty.
    /// 2. IME detach + focus deactivate — `PresentationState::close`'s
    ///    first half.
    /// 3. `detach_root_widget` through this exact presentation's own
    ///    `WidgetsBinding` — `PresentationState::close`'s second half —
    ///    run inside [`Self::enter`], so a `State::dispose()` a
    ///    descendant runs here gets the SAME UI runtime-shared capabilities
    ///    (post-frame/interaction handles, TLS deferral) any other
    ///    frame/lifecycle callback gets, and can resolve a `GlobalKey`
    ///    living in any OTHER presentation this UI runtime hosts. The composite
    ///    includes `id` itself: until `detach_root_widget` takes its
    ///    binding's write lock, `id`'s own keys resolve (a lifecycle observer
    ///    told it is detaching sees them); during the removal walk its
    ///    registry reports itself busy and the composite skips it
    ///    (`flui-view`'s `key::registry`, "Re-entrancy"), so a dispose hook
    ///    resolves `id`'s keys to nothing rather than re-entering the lock
    ///    the walk holds. An install/uninstall request a
    ///    dispose hook makes here defers through the dispatched-path TLS
    ///    guard described above. Any BUILD SCHEDULING it does still routes
    ///    only within THIS presentation's own tree:
    ///    `RebuildHandle`/`ExternalBuildScheduler` are minted one-per-owner
    ///    and never shared, so a dispose hook has no path to a sibling
    ///    presentation's build inbox even if it tries.
    /// 4. **Async-task disposition:** the UI runtime-level `AsyncDriver` is not
    ///    told about this closure — an in-flight task this presentation
    ///    spawned is NOT cancelled here, matching `PresentationState`'s own
    ///    `Drop` (which also does not reach into the driver). Its eventual
    ///    completion fails closed against the now-dropped tree for the same
    ///    reason step 3's dispose hooks do:
    ///    `async_completion_after_presentation_teardown_fails_closed_no_sibling_reach`
    ///    is the proof.
    /// 5. `GlobalKeyScope` claims still tagged to this presentation's
    ///    `BuildOwner` are reclaimed, traced — automatic, via `BuildOwner`'s
    ///    own `Drop`, once step 6 drops the last reference to it.
    /// 6. The removed `PresentationState` — and with it its `WidgetsBinding`
    ///    (whose drop triggers step 5), `RenderingBinding`, and every
    ///    other owned resource — drops after [`Self::enter`] returns.
    ///
    /// # Why this is two calls, not one `&mut`-threaded closure
    ///
    /// [`Self::enter`] hands its closure `&Self` (shared) — every caller
    /// only needs read access to the UI runtime for the duration of a
    /// frame/lifecycle callback, so it does not hand out `&mut`. Steps 2–3
    /// only need `&PresentationState` (`PresentationState::close` takes
    /// `&self`), so they run inside one `self.enter(...)` call. Steps 4–6
    /// (the actual `Vec` removal + drop) need `&mut self.presentations`,
    /// which happens in a SEPARATE, sequential statement after that call
    /// returns — not nested inside it, so there is no borrow conflict and
    /// no need to give `PresentationForest` interior mutability.
    pub fn close_presentation_entered(&mut self, id: PresentationId) -> bool {
        self.close_presentation_after_failure(id, FirstPanic::new())
    }

    pub(crate) fn close_presentation_after_failure(
        &mut self,
        id: PresentationId,
        failure: FirstPanic,
    ) -> bool {
        if self.presentations.get(id).is_none() {
            failure.resume();
            return false;
        }
        // Stopping a presentation runs contained so the first failure is kept.
        let mut first_panic = FirstPanic::new();
        first_panic.contain(|| {
            self.enter(|ui_runtime| {
                if ui_runtime.focus_coordinator.active() == id
                    && let Some(surviving) = ui_runtime.primary_id_excluding(id)
                {
                    ui_runtime.focus_coordinator.note_focus_gained(surviving);
                }
                // Its drags end and the offers it was shown are left while its
                // tree still stands. A receiver that panics does not keep the
                // presentation from stopping; an earlier failure stays first.
                let mut failure = failure;
                failure.contain(|| {
                    ui_runtime.drag.detach_presentation(id);
                });
                ui_runtime.stop_presentation_after_failure(id, failure);
            });
        });
        // Membership removal must complete even when an observer or disposer panics.
        let removed = self.presentations.remove(id);
        if first_panic.is_held()
            && let Some(presentation) = &removed
        {
            // A close that already owes a failure omits optional callbacks, and
            // runs contained so cleanup continues.
            first_panic.contain(|| {
                presentation
                    .close_with_mode(flui_interaction::__runtime::CloseMode::PreservingFailure);
            });
        }
        // The removed presentation is destroyed under containment, after a
        // failure too; the first failure stays the one resumed (ADR-0281 §3).
        first_panic.contain(|| drop(removed));
        first_panic.contain(|| self.synchronize_window_lifecycle());
        first_panic.resume();
        true
    }
}

/// One OS drag session to start, with the drag source of the window it starts in.
pub(crate) struct OsDragEntry {
    source: Option<std::rc::Rc<dyn flui_platform::transfer::drag::PlatformDragSource>>,
    pending: flui_interaction::drag::PendingOsDrag,
}

/// A drag whose OS session could not start, to send back to its window.
pub(crate) type OsDragRefusal = (
    flui_platform::transfer::drag::DragSessionKey,
    flui_platform::transfer::drag::DragError,
);

/// Start every one of `entries`, with the runtime released, so the OS loop a
/// start runs can deliver to it. A window with no drag source, one that
/// refuses, and one whose start panics each name the drag to send back to its
/// window; the first panic is kept in `first`, and the starts after it still
/// run.
pub(crate) fn start_os_drags(
    entries: Vec<OsDragEntry>,
    first: &mut FirstPanic,
) -> Vec<OsDragRefusal> {
    let mut refused = Vec::new();
    for OsDragEntry { source, pending } in entries {
        let key = pending.key();
        // An OS drag start runs contained; a failure refuses only that drag.
        match first.contain(|| pending.start(source.as_deref())) {
            Some(Ok(())) => {}
            Some(Err(error)) => refused.push((key, error)),
            None => {
                // The start never answered: the drag goes back to its window,
                // and a later one may start.
                let not_now =
                    flui_platform::Unsupported::new(flui_platform::UnsupportedReason::Unavailable);
                refused.push((key, not_now.into()));
            }
        }
    }
    refused
}
