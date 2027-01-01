//! Frame production: draw, paint, commit, render and frame telemetry.

use super::{EpochDisposition, FrameFact, FramePaintOutcome, UiRuntime};
use crate::epoch::FrameCommitState;
use crate::frame_failure::{FrameFailureKind, SegmentPhase};
use crate::held_input::HeldPointerReplay;
use crate::presentation::PresentationState;
use crate::renderer_binding::ViewHitTest;
use flui_foundation::geometry::Size;
use flui_foundation::panic::FirstPanic;
use flui_foundation::panic::catch;
use flui_foundation::{MemoryHolderKind, PresentationId};
use flui_layer::TrackTime;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::pipeline::PipelineOwner;
use flui_scheduler::__runtime::DriveFrame as _;
use flui_scheduler::{
    DemandKind, FramePhase, FramePhaseDurations, FrameSnapshot, FrameTimes, Instant, PresentOutcome,
};
use flui_view::__runtime::BindingRuntime as _;

/// The span every piece of work done for one presentation nests under, so the capture layer in
/// `flui-devtools` can tell the presentations of one runtime apart.
pub(super) fn presentation_span(presentation: PresentationId) -> tracing::Span {
    tracing::debug_span!(
        target: "flui.frame",
        "presentation",
        presentation = presentation.as_u64()
    )
}

impl UiRuntime {
    // ========================================================================
    // Frame production
    // ========================================================================

    /// Draw a frame and return the [`Scene`](flui_layer::Scene) holding the
    /// version it produced, if any. Test-only —
    /// production drives frames through [`Self::pump`].
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn draw_frame(&self, constraints: BoxConstraints) -> Option<flui_layer::Scene> {
        match self
            .enter(|ui_runtime| {
                let mut first = FirstPanic::new();
                let drawn = first.contain(|| ui_runtime.draw_frame_entered(constraints));
                // As `render_frame` does after the build, whether the frame ends or unwinds
                // (ADR-0211 §16).
                first.contain(|| ui_runtime.drag.withdraw_unregistered_answers());
                first.resume();
                drawn.expect("BUG: a draw that produced no outcome holds its panic")
            })
            .1
        {
            // (the third tuple element, `any_retry_needed`, is a retry-arming
            // concern for `render_frame`; this test helper only
            // reports what was painted)
            FramePaintOutcome::Painted(publication) => {
                Some(flui_layer::Scene::from_version(publication.scene))
            }
            FramePaintOutcome::Idle | FramePaintOutcome::Errored { .. } => None,
        }
    }

    /// The draw step alone (the crate-private `render_frame`), for a test outside this
    /// crate that pins the submit classification against a scripted backend.
    /// Test-only — production drives frames through [`Self::pump`].
    #[cfg(any(test, feature = "testing"))]
    pub fn render_frame_for_test<S: crate::sink::FrameSink + ?Sized>(&self, sink: &mut S) -> bool {
        self.render_frame(sink)
    }

    /// The complete build+layout+paint pipeline for one frame.
    ///
    /// Sample every presentation at the pump's selected time before any build.
    /// Each operation owns provenance, one frame-clock admission decision and
    /// recovery. A delivery failure preserves committed state; a computation
    /// or unknown blocker rejects only its admitted attempt (ADR-0199).
    /// Reports seal those decisions before diagnostics. Revalidate authority
    /// and retained premises immediately before each segment; a newly failing
    /// validation is a separate preparation operation.
    ///
    /// Process eligible segments in mount order and return the last producer
    /// and outcome alongside aggregate retry debt. The single constraints set
    /// and sink do not provide simultaneous multi-surface submission.
    pub(crate) fn draw_frame_entered(
        &self,
        primary_constraints: BoxConstraints,
    ) -> (PresentationId, FramePaintOutcome, bool) {
        // Sampling may dirty any presentation. Finish every operation and
        // establish recovery before the build walk.
        let mut sampling = self.sample_presentations(primary_constraints);

        // OwnerFrame's complete frame operation polls async work once in
        // the mid-frame slot, before this persistent pipeline. The pipeline
        // cannot independently poll tasks and re-enter frame capabilities.

        let mut any_retry_needed = sampling
            .iter()
            .any(super::sampling::PresentationSampling::rejected);
        let mut last_outcome = if any_retry_needed {
            FramePaintOutcome::Errored { retry: true }
        } else {
            FramePaintOutcome::Idle
        };
        let mut producer = self.presentations.primary().id();
        // Whether ANY presentation needs a failure retry THIS pump — returned separately from
        // `last_outcome`, which only ever describes the LAST segment that
        // ran: with more than one presentation mounted, an earlier
        // presentation's failure followed by a sibling's clean `Painted`
        // must still arm the caller's retry instead of letting the pump
        // settle as rendered (`mark_rendered()` would clear the wake the
        // failure needs).
        for operation in &mut sampling {
            let presentation = operation.presentation();
            let constraints = self.root_constraints(presentation, primary_constraints);
            // Another presentation's animation/input callback may have changed
            // this retained attempt after its earlier pre-phase reconciliation.
            // Do not publish obsolete geometry or combine a retained old tick
            // with the new inputs: sample a fresh replacement next pump.
            if operation.reconcile_for_segment(self, constraints) {
                presentation.clock().mark_demand(DemandKind::Dirty);
                any_retry_needed = true;
                continue;
            }
            let Some(super::sampling::AdmittedSegment {
                decision,
                segment_start,
                woken,
                pending,
                republish,
                resuming,
                completion,
            }) = operation.take_segment()
            else {
                continue;
            };

            let scoped = self.scheduler.phase() == flui_scheduler::SchedulerPhase::Frame;
            if scoped && completion && !pending && !woken && !republish && !resuming {
                presentation.complete_segment();
                continue;
            }

            // The presentation-frame transaction boundary (ADR-0048): a
            // panic that escaped every inner recovery layer (per-element
            // build recovery substitutes an `ErrorView`; the pipeline contains
            // a render object's layout panic as `RenderError::Poisoned` and
            // its paint panic in the node, ADR-0478) is caught HERE, per presentation, so
            // it poisons at most this presentation's own frame. Without
            // this seam the unwind aborts every later sibling's segment in
            // this same loop and then kills the process through the
            // runner's `resume_unwind` — frame failure would be
            // process-global, not presentation-local. Unwind safety, which `catch`
            // asserts, follows the same reasoning as every inner boundary in this
            // workspace: the tree types are lock-free interior-mutability
            // structures whose guards release during unwind (a lock
            // does not poison), and the pipeline retains NEEDS_LAYOUT/dirty
            // marks on failure, so the next pump re-attempts from retained
            // premises rather than trusting partially-updated ones. What is
            // NOT re-established by unwinding is named honestly in
            // ADR-0048's consistency audit; nothing here claims full
            // transactionality of mid-segment mutations.
            // Read before the build: a move the build itself makes is shown by the next frame.
            let focus_at_start = presentation.focus_manager().transitions();
            presentation.tell_time_line(FrameFact::SegmentBegan);
            let attempt = catch(|| {
                // A subscriber that panics here fails the segment, which is contained below.
                let _segment = presentation_span(presentation.id()).entered();
                let now = self.frame_time.get().unwrap_or(segment_start);
                let fresh = super::text_preparation::admit(presentation, constraints, now);
                Self::draw_prepared_frame_for_presentation(
                    presentation,
                    constraints,
                    &self.text,
                    fresh,
                    self.track_time(now),
                )
            });

            // A removal during the segment's one repeat left the focus on a
            // node that is gone; nothing else may ask for the frame that
            // moves it.
            if presentation.focus_manager().has_orphaned_focus() {
                self.request_redraw_for(presentation);
            }

            // Publish readiness before diagnostics or deferred owner code can
            // query render objects changed by this attempt.
            if matches!(&attempt, Ok(Ok(_))) {
                presentation.focus_drawn.set(focus_at_start);
                presentation.pipeline().publish_layout();
                if scoped {
                    presentation.complete_segment();
                }
            } else {
                presentation.pipeline().withdraw_layout();
                if scoped {
                    presentation.suspend_completion_segment();
                }
            }

            // The semantics diagnostics run a `tracing` subscriber, user code
            // that may read this pipeline, so they are reported once layout
            // availability reflects the attempt, a failed one included (a
            // finding an earlier subscriber left must not wait for a frame
            // that may never come). A subscriber that panics replaces neither
            // the frame's outcome nor its error; what it left unreported goes
            // back to the pipeline for the next frame.
            if let Err(payload) = catch(|| {
                presentation.pipeline().report_semantics_diagnostics();
            }) {
                drop(payload);
                // What it left unreported went back to the pipeline, which
                // no pending-work check counts: schedule the frame that
                // retries it.
                self.request_redraw_for(presentation);
            }

            // Drain exactly once after the entire attempt, outside the
            // catch. This includes recoveries produced by the layout
            // fixpoint and post-pipeline lazy service, even when later tail
            // or scene work unwinds. Vec order is the recovery order.
            for recovered in presentation.widgets().take_recovered_panics() {
                let kind = self
                    .frame_failure_detail
                    .get()
                    .recovered_panic_kind(recovered);
                self.report_frame_failure(presentation, kind);
            }
            // The paint panics the pipeline committed, in the same place: a
            // Tail or Scene unwind after paint loses none, and the detail
            // policy applies before any text leaves the drain (ADR-0478 §5).
            let paint_panics = presentation
                .pipeline()
                .with_mut(flui_rendering::PipelineOwner::take_paint_panics);
            if !paint_panics.panics.is_empty() {
                let detail = self.frame_failure_detail.get();
                for kind in detail.paint_panic_kinds(paint_panics) {
                    self.report_frame_failure(presentation, kind);
                }
            }

            let result = match attempt {
                Ok(Ok(outcome)) => {
                    super::text_preparation::finish_laid_out(presentation);
                    // A terminal clean result resets only after every
                    // contained report from this attempt was delivered. A
                    // painted scene is not through yet: its sink's verdict
                    // resets the streak once the frame commits, so frames
                    // that fail at submit back off like any dropped frame.
                    if !matches!(outcome, FramePaintOutcome::Painted(_)) {
                        presentation.reset_frame_failure_streak();
                    }
                    outcome
                }
                Ok(Err(error)) => {
                    if let flui_rendering::RenderError::TextPreparationPending(frontier) = &*error {
                        if super::text_preparation::pending(presentation, frontier.clone()) {
                            // Native preparation retains its logical segment;
                            // no scene, tree revision or failure streak is published.
                            continue;
                        }
                        super::text_preparation::finish(presentation);
                    } else {
                        super::text_preparation::finish(presentation);
                    }
                    if matches!(
                        *error,
                        flui_rendering::RenderError::TextPreparationPending(_)
                    ) {
                        // An unresolved source has no producer to advance this
                        // layout. Retain its work until the owner changes input.
                        presentation
                            .pipeline()
                            .with_mut(PipelineOwner::defer_layout_until_input);
                    }
                    let waits_for_input = matches!(
                        *error,
                        flui_rendering::RenderError::TextLayout(_)
                            | flui_rendering::RenderError::TextContextBusy
                            | flui_rendering::RenderError::TextPreparationPending(_)
                    );
                    self.report_frame_failure(presentation, FrameFailureKind::Pipeline { error });
                    if !waits_for_input {
                        Self::arm_failure_retry(presentation);
                    }
                    FramePaintOutcome::Errored {
                        retry: !waits_for_input || presentation.has_pending_work_snapshot(),
                    }
                }
                Err(payload) => {
                    super::text_preparation::finish(presentation);
                    let failed_phase = presentation.segment_phase();
                    let detail = self.frame_failure_detail.get();
                    let (message, internal_invariant) = detail.panic_text(payload.payload());
                    let panic_location = detail.panic_location(payload.location());
                    // The payload may contain several panicking destructors.
                    // It is destroyed contained before any recovery or diagnostics.
                    drop(payload);
                    // The report counts the failure into the streak the retry
                    // is paced by, and the retry is armed before the platform
                    // wake or the failure handler, code the runtime does not
                    // own, can unwind.
                    let report = self.frame_failure_report(
                        presentation,
                        FrameFailureKind::SegmentPanic {
                            message,
                            phase: failed_phase,
                            internal_invariant,
                            panic_location,
                        },
                    );
                    Self::arm_failure_retry(presentation);
                    let mut held = FirstPanic::new();
                    if matches!(failed_phase, SegmentPhase::Tail | SegmentPhase::Scene) {
                        // The pipeline already consumed this presentation's
                        // paint dirtiness before either post-pipeline segment
                        // began. Re-dirty the exact failed presentation here,
                        // while its identity is still local to this catch;
                        // a later clean sibling must not steal attribution.
                        held.contain(|| self.mark_needs_full_repaint_for(presentation));
                    }
                    held.contain(|| self.deliver_failure_report(report));
                    held.resume();
                    FramePaintOutcome::Errored { retry: true }
                }
            };
            if matches!(
                &result,
                FramePaintOutcome::Painted(_) | FramePaintOutcome::Errored { .. }
            ) {
                let tree_revision = presentation.advance_tree_revision();
                tracing::trace!(
                    target: "flui.frame",
                    event = "tree_revision_advanced",
                    { flui_foundation::diagnostics::PRESENTATION_ID } =
                        presentation.id().as_u64(),
                    tree_revision = tree_revision.as_u64(),
                    "Presentation tree revision advanced"
                );
            }
            // Telemetry: remember this segment's span so `render_frame`
            // (this method's own caller, which decides whether/how to submit)
            // can attach it to a `FrameSnapshot` at its own submit point --
            // see `PresentationState::last_segment_span`'s own doc for why
            // this is a side channel rather than a local variable, and why
            // it lives on the presentation rather than the shared
            // `FrameClock`. `take_last_segment_span` (never a plain `get`)
            // is what makes this per-pump: a presentation whose segment does
            // NOT run some later pump sees `None` here, not this pump's
            // stale value.
            let segment_end = presentation.clock().now();
            presentation.set_last_segment_span(segment_start, segment_end);
            // The owners ran, whatever came of it: the time line closes what they wrote as one
            // segment (ADR-0603 §2).
            presentation.tell_time_line(FrameFact::SegmentEnded);
            // Latch "first frame confirmed sent" only for an unconditional
            // `Produce` that did not error, and not for `ProduceWithheld`: a withheld
            // result was never sent, by construction, so confirming it as
            // sent would be self-contradictory and would wrongly disarm a
            // later `defer_first_frame` call. `render_frame` below
            // separately re-checks `is_deferred()` at its own submit point
            // before honoring whatever this segment produced.
            if decision.is_produce() && !matches!(result, FramePaintOutcome::Errored { .. }) {
                presentation.clock().mark_first_frame_sent();
            }
            // A dropped frame that backs off is woken by its retry deadline,
            // not by a frame asked for now.
            if matches!(result, FramePaintOutcome::Errored { retry: true })
                && presentation.failure_retry_at().is_none()
            {
                any_retry_needed = true;
            }
            // The scene this segment's outcome replaces is never submitted (one sink, the last
            // scene goes), so no verdict resets its presentation's streak: its clean segment
            // does, as for a segment that painted nothing.
            if matches!(last_outcome, FramePaintOutcome::Painted(_))
                && let Some(dropped) = self.presentations.get(producer)
            {
                dropped.reset_frame_failure_streak();
            }
            last_outcome = result;
            producer = presentation.id();
        }
        (producer, last_outcome, any_retry_needed)
    }

    /// The constraints `presentation`'s root is laid out with this frame: the
    /// frame's surface for the primary, and each other presentation's own
    /// window, in logical pixels, falling back to `primary` for a window that
    /// is gone or reports no area.
    pub(super) fn root_constraints(
        &self,
        presentation: &PresentationState,
        primary: BoxConstraints,
    ) -> BoxConstraints {
        if presentation.id() == self.presentations.primary().id() {
            return primary;
        }
        presentation
            .with_window(|window| {
                let state = window.state();
                state.metrics.map_or(
                    state.content_size.get(),
                    flui_foundation::geometry::WindowMetrics::logical,
                )
            })
            .filter(|size| {
                size.width.is_finite()
                    && size.height.is_finite()
                    && size.width > 0.0
                    && size.height > 0.0
            })
            .map_or(primary, BoxConstraints::tight)
    }

    /// Drive one frame on this UI runtime's scheduler — begin frame, persistent
    /// callbacks with `pipeline`, post-frame callbacks — as its
    /// presentations' text-store transaction (ADR-0027 §3), then run the
    /// commit anchor.
    ///
    /// Every presentation's commit gate is shut for the whole drive, so an
    /// input method's lock asked for anywhere inside it (a build, a
    /// post-frame callback, a nested platform pump) is refused (sync) or
    /// queued (async), and no platform edit lands in a tree mid-frame. The
    /// gates restore their enclosing state on every exit, a panic's unwind
    /// included. The queued
    /// grants run only after `OwnerFrame::drive_frame` returned, with the
    /// scheduler back in `Idle`: an edit a grant makes there marks the tree
    /// dirty and schedules the next frame like any other owner-thread edit,
    /// where the same edit inside the frame would have its visual-update
    /// request dropped.
    ///
    /// Crate-private: a host drives a frame only through [`Self::pump`],
    /// which runs its begin, draw and end frame steps inside this drive.
    pub(crate) fn drive_frame(
        &self,
        now: Instant,
        mut prepare: impl FnMut(),
        pipeline: impl FnMut() -> bool,
    ) -> bool {
        let mut commits_closed = None;
        let commit_slot = &mut commits_closed;
        // Owed until the anchor below completes: a drive that unwinds leaves
        // it to the next owner turn (ADR-0142 item 5).
        self.anchor_owed.set(true);
        // The frames every presentation has rendered or dropped so far: a drive that unwinds
        // having added none (the begin step, say) had no frame to report.
        let frames_seen = || {
            self.presentations.iter().fold(0_u64, |seen, presentation| {
                seen.saturating_add(presentation.frames_rendered())
                    .saturating_add(presentation.frames_dropped())
            })
        };
        let seen_before = frames_seen();
        // A callback that panics after the frame presented unwinds out of the drive, but the
        // frame happened: what an agent is owed for it is still delivered below, and the panic
        // continues after.
        let mut first_panic = FirstPanic::new();
        let result = first_panic.contain(|| {
            self.owner_frame.drive_frame(
                now,
                move || {
                    prepare();
                    *commit_slot = Some(TextCommitsClosed::close(self));
                },
                pipeline,
            )
        });
        drop(commits_closed);
        // A frame has passed: the readings the actions an agent ran owe are taken from the tree it
        // left, the events it produced are emitted, and the waits an agent parked see the window as
        // the frame left it, events included.
        if (result.is_some() || frames_seen() != seen_before)
            && let Some(agent) = self.agent_side.get()
        {
            // Contained: the platform's wake is user code, and the drive's own failure, when
            // there is one, is the one that continues.
            first_panic.contain(|| agent.after_frame(self));
        }
        // Raised, never discarded: a held failure leaves no value to return, whether or not the
        // thread is already unwinding.
        if let Some(caught) = first_panic.into_caught() {
            caught.raise();
        }
        let result = result
            .expect("BUG: a drive that did not unwind returned")
            .expect("BUG: the runtime's live frame owner must admit its frame transaction");
        // The frame boundary, the anchor's grants run: injected input goes on, one tick per
        // boundary, even after an anchor that failed, whose failure continues first.
        let mut boundary = flui_foundation::panic::FirstPanic::new();
        boundary.contain(|| self.run_commit_anchor());
        if let Some(agent) = self.agent_side.get() {
            // A held act that passes on this frame queues its input, whose first tick goes out
            // at this boundary.
            boundary.contain(|| agent.advance_held_acts(self, now));
            boundary.contain(|| agent.advance_input(self, now));
        }
        boundary.resume();
        result
    }

    /// The commit anchor: each presentation's queued grants, against the
    /// stores that queued them, with the failure an owner callback parked in
    /// its gate reported first (ADR-0142 items 2 and 5).
    ///
    /// Each presentation's anchor is contained, so one that fails does not
    /// hold back its siblings' grants; the first failure is resumed once
    /// every presentation ran. The debt is cleared only when every
    /// presentation's anchor completed with its commits open: after a
    /// failure, or with a presentation's commits still closed (its native
    /// text preparation waits), the next owner turn runs it again.
    pub(super) fn run_commit_anchor(&self) {
        let mut first = FirstPanic::new();
        let mut paid = true;
        for presentation in self.presentations.iter() {
            if presentation.text_input().is_transaction_open() {
                // Its commits are still closed (a frame, a native text
                // preparation): its anchor comes when they reopen.
                paid = false;
                continue;
            }
            // Deferred text-input grants run contained so others still run.
            let completed = first
                .contain(|| {
                    let _ran = presentation.text_input().run_deferred_grants();
                })
                .is_some();
            paid &= completed && !presentation.text_input().is_transaction_open();
            presentation.rearm_completion();
        }
        self.anchor_owed.set(!paid);
        first.resume();
    }

    /// Pay the commit anchor if this UI runtime owes it: a frame drive that
    /// did not complete its anchor, or a failure owner code raised after a
    /// grant the platform asked for outside any dispatch or anchor, which
    /// waits in a presentation's gate (ADR-0142 item 5). Every owner turn
    /// pays it first: the inbox drain, the background pump and the pump,
    /// before its frame.
    ///
    /// # Panics
    ///
    /// Resumes the anchor's first failure, as [`Self::run_commit_anchor`].
    pub(crate) fn pay_owed_anchor(&self) {
        let owed = self.anchor_owed.get()
            || self
                .presentations
                .iter()
                .any(|presentation| presentation.text_input().holds_failure());
        if owed {
            self.run_commit_anchor();
        }
    }

    /// Whether the commit anchor is owed ([`Self::pay_owed_anchor`]).
    pub(crate) fn owes_anchor(&self) -> bool {
        self.anchor_owed.get()
    }

    /// Record whether this UI runtime is checked out of its owner's slot:
    /// while it is, every presentation's stores admit only their owner's own
    /// calls (ADR-0142 item 6). A platform entry from elsewhere queues its
    /// grant for [`Self::finish_checkout`].
    pub(crate) fn set_text_commits_checked_out(&self, checked_out: bool) {
        for presentation in self.presentations.iter() {
            presentation.text_input().set_checked_out(checked_out);
        }
    }

    /// The end of an owner turn, before the runtime returns to its slot:
    /// the commit anchor runs, so a grant a platform entry queued while the
    /// runtime was checked out runs at the end of the turn it came in.
    ///
    /// # Panics
    ///
    /// Resumes the anchor's first failure, as [`Self::run_commit_anchor`].
    pub(crate) fn finish_checkout(&self) {
        self.enter(UiRuntime::run_commit_anchor);
    }

    /// One presentation's build+layout+paint segment, parameterized by
    /// `presentation` rather than hard-wired to `self.presentations.primary()`.
    ///
    /// **Why the caller's dirty gate cannot skip a segment this body would
    /// have produced `Painted` for:** `run_frame_with_layout_builders`
    /// itself returns `None` (this function's `Idle` outcome) whenever
    /// nothing is dirty, a decision the pipeline owns.
    /// `Self::has_pending_work` (build pending OR
    /// a dirty render node) is exactly the union of conditions that
    /// decision depends on, so gating the CALL on the same union, one level
    /// up, changes nothing observable: either both agree nothing is dirty
    /// (skip here, `Idle` there — same outcome, cheaper), or either finds
    /// real work and the segment runs.
    #[cfg(test)]
    pub(super) fn draw_frame_for_presentation(
        presentation: &PresentationState,
        constraints: BoxConstraints,
        text: &flui_rendering::TextContextHandle,
    ) -> Result<FramePaintOutcome, flui_foundation::TreeError<flui_rendering::RenderError>> {
        Self::draw_prepared_frame_for_presentation(
            presentation,
            constraints,
            text,
            true,
            TrackTime::REST,
        )
    }

    fn draw_prepared_frame_for_presentation(
        presentation: &PresentationState,
        constraints: BoxConstraints,
        text: &flui_rendering::TextContextHandle,
        fresh: bool,
        at: TrackTime,
    ) -> Result<FramePaintOutcome, flui_foundation::TreeError<flui_rendering::RenderError>> {
        presentation.enter_segment_phase(SegmentPhase::Build);
        let mut phases = PhaseStopwatch::start(presentation);

        #[cfg(test)]
        presentation.record_flush();

        // Phase 1: enter the widget frame unconditionally. `draw_frame`
        // already skips `build_scope` when nothing is dirty, but its frame
        // entry also discards any undrained lifecycle-panic records from the
        // preceding frame. A pipeline-only segment must still perform that
        // cleanup: lazy child service below can produce records after the
        // preceding frame's build phase, leaving no pending build to make a
        // conditional call here run on the next frame.
        if fresh {
            presentation.widgets().draw_frame_with_phase_marker(
                presentation.segment_phase_marker(),
                SegmentPhase::Finalize,
            );
        }

        phases.lap(FramePhase::Build);

        // The first build of a tree mounted its Routers: a URL the platform
        // opened before it and no Router took is dropped now, not opened by a
        // Router mounted later (ADR-0330 §5).
        if !presentation.url_owner.is_warm() && presentation.widgets().root_element().is_some() {
            presentation.url_owner.end_cold_start();
        }

        // Phase 2 & 3: Layout, Paint, Semantics, one pass each
        // over the owner in place.
        presentation.enter_segment_phase(SegmentPhase::Pipeline);
        presentation
            .renderer()
            .root_pipeline_owner()
            .with_mut(|owner| owner.set_root_constraints(Some(constraints)));
        let widgets = presentation.widgets();
        widgets.settle_layout_with_builders(presentation.pipeline())?;
        phases.lap(FramePhase::Layout);
        // Focus leaves a node the build or layout removed now, with the tree
        // settled and no tree borrow held: the move runs focus listeners. What
        // the move dirties is rebuilt and laid out once more before paint;
        // anything it dirties beyond that waits for the next frame, which the
        // frame tail requests.
        if Self::settle_orphaned_focus(presentation) {
            presentation.enter_segment_phase(SegmentPhase::Build);
            widgets.rebuild_within_frame();
            phases.lap(FramePhase::Build);
            presentation.enter_segment_phase(SegmentPhase::Pipeline);
            widgets.settle_layout_with_builders(presentation.pipeline())?;
            phases.lap(FramePhase::Layout);
        }
        // After every build of the frame: a `LayoutBuilder` or the focus
        // settle above can mount or remove a Router or a `PopScope`.
        presentation.sync_system_navigation();
        presentation.show_laid_out();
        // Paint buffers its patch in the presentation's scene, and the root
        // around the pipeline's frame node and the debug overlays joins it in
        // the same patch. A semantics error drops the patch: the pipeline,
        // finding it never applied, repaints from the root on the retry.
        //
        // The scene is lent out of its slot from here to the publication:
        // the code the frame runs meanwhile (paint bodies, callbacks, a
        // subscriber) finds it lent and is refused, never a borrow error.
        // A second frame never gets here while it is lent: `pump` takes the
        // runtime by `&mut`, and a re-entered internal pump is refused by the
        // owner frame's admission before any segment runs
        // (`rejected_nested_pump_preserves_outer_commits_and_animation_time`).
        let mut scene = presentation.scene.lend().expect(
            "BUG: a frame is admitted once at a time, so its presentation's scene is in its slot",
        );
        let dpr = presentation
            .pipeline()
            .with(flui_rendering::pipeline::PipelineOwner::device_pixel_ratio);
        let target = crate::presentation_scene::SceneTarget::of(constraints, dpr);
        // A version the surface withheld is published again as it is when this frame paints
        // nothing (ADR-0304 §7). One applied for another target, or superseded by a newer
        // version, is not what the screen should show: the tree repaints in full.
        let held_retry = scene.held_retry(target);
        if held_retry == crate::presentation_scene::HeldRetry::Repaint {
            Self::mark_root_needs_paint(presentation);
        }
        // A texture update the held version owes a publication for rides it again when this
        // frame paints nothing (ADR-0304 §8); a version applied for another target owes none,
        // since the repaint the target change asked for carries the update.
        let textures_republish =
            scene.owes_texture_frame(presentation.texture_registry(), Some(target));
        // The build banner a development tool reported, laid out for this frame's surface and
        // kept clear of the performance overlay's readout the frame shows. A banner that changed
        // is published even when the pipeline paints nothing (`PresentationScene::produce`).
        let banner = |readout: Option<flui_foundation::geometry::Rect<f64>>| {
            presentation
                .build_banner
                .banner(
                    flui_foundation::geometry::Size::new(
                        constraints.max_width,
                        constraints.max_height,
                    ),
                    readout,
                )
                .and_then(|content| {
                    let owner = presentation
                        .pipeline()
                        .with(flui_rendering::pipeline::PipelineOwner::root_id)?;
                    Some(crate::presentation_scene::OverlayFrame {
                        content,
                        text,
                        device_pixel_ratio: dpr.get(),
                        owner,
                    })
                })
        };
        // The background the window asks for, read before the scene's patch
        // opens: a version that clears to another one is published with full
        // damage even when the pipeline paints nothing.
        let background = presentation.scene_background();
        let painted = {
            let pipeline = presentation.pipeline();
            scene.produce(
                background,
                |writer| pipeline.run_frame(writer),
                banner,
                || pipeline.scene_frame_node(),
                || {
                    pipeline
                        .with(flui_rendering::pipeline::PipelineOwner::root_id)
                        .and_then(|owner| {
                            let readout = presentation.performance_overlay_readout()?;
                            Some(crate::presentation_scene::OverlayFrame {
                                content: readout,
                                text,
                                device_pixel_ratio: pipeline
                                    .with(
                                        flui_rendering::pipeline::PipelineOwner::device_pixel_ratio,
                                    )
                                    .get(),
                                owner,
                            })
                        })
                },
            )?
        };

        presentation.enter_segment_phase(SegmentPhase::Tail);
        presentation.show_native_views_to_readers();

        // Production<->headless convergence point: the lazy-sliver safety net.
        // The fixpoint above already serviced child requests between its
        // layout passes; this drains only what a pass-bound-limited frame's
        // final `run_frame` layout emitted, and is a no-op otherwise.
        {
            let w = presentation.widgets();
            w.service_child_requests(presentation.pipeline());
        }

        if !painted {
            phases.lap(FramePhase::Paint);
            // A frame with no patch (the pipeline painted nothing and the build banner holds
            // still) publishes nothing, unless the screen is owed the held
            // version: the surface withheld it, a texture update it owes a publication for
            // waits for the raster host, which takes it with the publication and damages the
            // texture's users alone (ADR-0304 §7, §8), or the window lost what it showed, and
            // the submit draws the whole window (`PresentationState::carry_lost_content`), or its
            // tracks are on their way, only frames move them and time has passed.
            if held_retry != crate::presentation_scene::HeldRetry::Republish
                && !textures_republish
                && !presentation.owes_lost_content()
                && !presentation.owes_debug_overlays()
                && !presentation.tracks_moved(at)
            {
                return Ok(FramePaintOutcome::Idle);
            }
            // The held version again, with the damage since the acknowledged base, which is none
            // once the raster side showed it: the pipeline, its probes and input regions already
            // read it, and only the system bars' style is staged once more.
            presentation.enter_segment_phase(SegmentPhase::Scene);
            let publication = scene.republish();
            presentation
                .overlay_style
                .stage(&publication.scene, constraints.biggest());
            drop(scene);
            return Ok(FramePaintOutcome::Painted(publication));
        }

        // Phase 4: apply the patch and publish the version.
        presentation.enter_segment_phase(SegmentPhase::Scene);
        presentation.tell_time_line(FrameFact::SceneBegan);
        let produced = scene.apply(target);
        let outcome = match produced {
            crate::presentation_scene::Produced::Applied { version, released } => {
                // The pipeline's probes, input regions, leader watches and
                // follower hit-testing read the applied version.
                presentation.pipeline().scene_applied(scene.owner());
                presentation
                    .overlay_style
                    .stage(&version, constraints.biggest());
                presentation.stage_input_regions();
                // What the patch replaced drops with no borrow held: an
                // annotation's `Drop` is user code.
                let publication = scene.publication();
                // Back in its slot before anything it released drops.
                drop(scene);
                drop(version);
                presentation.scene.restock(released);
                FramePaintOutcome::Painted(publication)
            }
            crate::presentation_scene::Produced::Refused { released, retry } => {
                drop(scene);
                drop(released);
                // A second refusal in a row is not cured by a rebuild: the frame
                // fails and the next one waits for a change to ask for it.
                FramePaintOutcome::Errored { retry }
            }
        };
        presentation.tell_time_line(FrameFact::SceneEnded);
        phases.lap(FramePhase::Paint);
        Ok(outcome)
    }

    /// Move `presentation`'s focus off a node this frame removed; whether the
    /// primary focus changed.
    fn settle_orphaned_focus(presentation: &PresentationState) -> bool {
        let manager = presentation.focus_manager();
        let primary = || manager.primary_focus().map(|node| node.id());
        let before = primary();
        manager.settle_orphaned_focus();
        primary() != before
    }

    /// The epoch of the frame about to be handed to a sink: the one after the
    /// last frame any presentation of this runtime submitted.
    pub(crate) fn next_frame_epoch(&self) -> flui_foundation::FrameEpoch {
        let epoch = self.frame_epoch.get().next();
        self.frame_epoch.set(epoch);
        epoch
    }

    /// Commit a painted presentation after the sink accepts its scene: the tree revision the
    /// frame was painted from and the input regions it carries, both captured when it was
    /// submitted.
    ///
    /// Returns the first panic a tracing subscriber raised for the `commit` span, for the caller to
    /// resume once the verdict's own obligations have run.
    pub(super) fn commit_painted_frame(
        &self,
        presentation: &PresentationState,
        tree_revision: crate::epoch::TreeRevision,
        input_regions: &std::rc::Rc<[flui_platform::input::regions::InputRegion]>,
    ) -> FirstPanic {
        debug_assert!(
            self.presentations.get(presentation.id()).is_some(),
            "commit target must belong to this ui_runtime"
        );
        // The scene is already accepted, so the commit happens whatever a subscriber does with the
        // span: a failure to open it is held, the commit runs, and the first failure resumes after.
        let mut subscriber_panic = FirstPanic::new();
        let (scope_span, commit_span) = match subscriber_panic.contain(|| {
            let scope = presentation_span(presentation.id()).entered();
            let commit = tracing::debug_span!(target: "flui.frame", "commit").entered();
            (scope, commit)
        }) {
            Some((scope, commit)) => (Some(scope), Some(commit)),
            None => (None, None),
        };
        let committed_revision = presentation.commit_tree_revision(tree_revision);
        presentation.publish_input_regions(std::rc::Rc::clone(input_regions));
        // A commit event subscriber's panic is held; the commit completes.
        subscriber_panic.contain(|| {
            tracing::trace!(
                target: "flui.frame",
                event = "tree_revision_committed",
                { flui_foundation::diagnostics::PRESENTATION_ID } = presentation.id().as_u64(),
                tree_revision = committed_revision.as_u64(),
                presented_revision = committed_revision.as_u64(),
                "Presentation tree revision committed"
            );
        });
        // The commit span exits before the presentation span it nests in, and its
        // drop runs contained so the commit completes.
        subscriber_panic.contain(|| {
            drop(commit_span);
            drop(scope_span);
        });
        subscriber_panic
    }

    /// Replays the input `presentation` held for a commit: its pointer input, then the OS drag
    /// hovers it held. A commit that is not the one the input waits for (an older frame settled, a
    /// text barrier, a segment in flight) leaves it held for the one that is
    /// ([`PresentationState::held_input_is_due`]). A failure in the pointer replay does not strand
    /// the hovers, and a handler that takes the layout away leaves them held; the first failure
    /// resumes after both.
    pub(super) fn replay_committed_held_input(&self, presentation: &PresentationState) {
        let mut held = FirstPanic::new();
        if presentation.held_input_is_due() {
            held.contain(|| self.replay_committed_held_pointer_input(presentation));
        }
        if presentation.held_input_is_due() {
            held.contain(|| self.release_committed_held_drags(presentation));
        }
        if !self.holds_input(presentation) {
            presentation.release_input_commit();
        }
        held.resume();
    }

    /// Replays the pointer input `presentation` held for a commit it has had.
    fn replay_committed_held_pointer_input(&self, presentation: &PresentationState) {
        let Some(mut replay) = HeldPointerReplay::begin(presentation.held_pointer_input()) else {
            return;
        };
        let mut replayed = 0usize;
        for mut held in replay.by_ref() {
            let row = held.take_row();
            if row.is_some() {
                // Verdicts reached earlier in the frame precede this input's
                // row; the ones its dispatch reaches follow it.
                self.admit_decisions();
            }
            let dispatch =
                Self::dispatch_pointer_event_entered(presentation, held.surface, &held.event);
            // Recorded before a dispatch failure resumes: the event was
            // dispatched, so its row is not lost with the unwind.
            if let Some(row) = row {
                row.dispatched(&held.event, dispatch.as_ref().ok().copied().flatten());
            }
            replayed = replayed.saturating_add(1);
            if let Err(caught) = dispatch {
                self.finish_addressed_input_dispatch(presentation, FirstPanic::from(caught));
            }
        }
        replay.complete();
        if replayed != 0 {
            self.request_redraw_for(presentation);
        }
    }

    /// The draw step of the frame transaction: render one frame through
    /// `sink`, inside the UI runtime entry [`Self::pump`] already holds, so
    /// scheduler callbacks and the full build/layout/paint/submit transaction
    /// share one activation instead of creating a nested scope.
    ///
    /// Crate-private: a host reaches it only through [`Self::pump`], so no
    /// code outside this crate can draw a frame that skips begin or end frame
    /// (tests outside it use `render_frame_for_test`, under `testing`).
    ///
    /// The host chooses the sink it hands the pump: `flui-app` passes its
    /// raster host on the desktop, Android and iOS runners and a direct sink
    /// over a borrowed backend on the web runner; tests pass a scripted one.
    /// Every sink feeds the same classification arms below
    /// through [`SubmitVerdict`](crate::sink::SubmitVerdict), so the
    /// retry/telemetry semantics cannot drift between them.
    ///
    /// Returns whether the frame reached `present()`, which the runner's
    /// no-present fallback throttle needs: the display paces a presented frame,
    /// whose successor waits for room in the swap chain, in the host (ADR-0495)
    /// or in the present, but a frame that never presents (nothing dirty, no
    /// damage, occluded surface, surface lost) carries no such pacing signal.
    ///
    /// Step by step: settle any lone arena member queued by an earlier event
    /// whose owner boundary could not finish (e.g. after a panic); flush
    /// coalesced pointer moves; draw the frame (`Self::draw_frame_entered`);
    /// classify its result and, when the actual producer is not deferred,
    /// submit a non-empty painted scene and commit an accepted verdict;
    /// re-hit-test stationary pointing devices against each committed
    /// presentation's own tree; then arm retry work or mark the
    /// pump rendered as applicable. The producer's `FrameClock::is_deferred`
    /// submit gate is DELIBERATELY
    /// separate from `draw_frame_entered`'s own segment gate: first-frame
    /// deferral withholds only the submit, never the build/layout/paint
    /// work (the framework still does all the work to produce frames, but
    /// those frames are never sent to the engine), so a deferred presentation's segment can very
    /// much have produced a real `Painted` outcome here, and this check is
    /// what keeps it off the engine. A stale/lost surface, a lost device,
    /// and a pipeline `Errored` outcome all count as a dropped (not
    /// settled) frame, arming a retry via [`Self::wake_frame`] instead of
    /// [`Self::mark_rendered`]'s idle-clear — but only the submit verdicts
    /// additionally set the local `retry_draw`: a full repaint after a
    /// submit that consumed the scene, the withheld version republished
    /// after `NotShown` (ADR-0304 §7). A Tail/Scene panic also consumed the
    /// pipeline, but its per-presentation catch immediately re-dirties the
    /// exact failed presentation before a later sibling can become the
    /// pump's producer. A structured pipeline error and a generic `Failed`
    /// submit do neither; they did not produce a reusable scene or are not
    /// retried, respectively.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn render_frame<S: crate::sink::FrameSink + ?Sized>(&self, sink: &mut S) -> bool {
        let mut input_panic = FirstPanic::new();
        let frame_time = self
            .frame_time
            .get()
            .unwrap_or_else(|| flui_foundation::MonotonicClock::now(&self.clock));
        for presentation in self.presentations.iter() {
            presentation.watch_redraw_requests();
        }
        for presentation in self.presentations.iter() {
            // Deferred arena resolutions run contained for each presentation.
            input_panic.contain(|| {
                presentation.gestures().drain_deferred_arena_resolutions();
            });
            // A delivered frame's vsync, when the host reported one, anchors
            // motion sampling on the event timeline (ADR-0207 §2).
            let request = presentation.frame_request.take();
            let vsync = request.map(|request| request.vsync);
            (presentation.frame_seen_at).set(request.and_then(|request| request.target_present));
            // Gesture motion runs contained so the frame's obligations run.
            input_panic.contain(|| {
                let gestures = presentation.gestures();
                if gestures.is_resampling_enabled() {
                    let frame_time = vsync
                        .and_then(|vsync| {
                            flui_interaction::__runtime::wake_instant(gestures, vsync)
                        })
                        .unwrap_or(frame_time);
                    let period = gestures.sample_period();
                    let lookback = flui_interaction::pointer::resample_lookback_for(period);
                    let sample = frame_time.checked_sub(lookback).unwrap_or(frame_time);
                    if let Some(next) = sample.checked_add(period) {
                        gestures
                            .flush_pending_moves_at(sample, next)
                            .expect("BUG: positive sampling period creates an advancing window");
                    }
                } else {
                    gestures.flush_pending_moves();
                }
            });
        }
        input_panic.absorb(self.wake_pending_pointer_samples(input_panic.is_held()));
        input_panic.resume();

        let (width, height) = sink.surface_size();
        let in_flight_limit = sink.in_flight_limit();
        let dpr = self
            .presentations
            .primary()
            .renderer()
            .root_pipeline_owner()
            .with(PipelineOwner::device_pixel_ratio);
        let constraints = BoxConstraints::tight(Size::new(
            dpr.to_logical(width as f64),
            dpr.to_logical(height as f64),
        ));
        let mut drawing = FirstPanic::new();
        let drawn = drawing.contain(|| self.draw_frame_entered(constraints));
        // A receiver this build unmounted no longer answers for the drag it accepted: the OS is
        // told before it can resolve a drop from that answer, after a frame that unwound as well
        // (ADR-0211 §16). A failure telling it waits for the frame's own work, so a painted scene
        // is still submitted and its obligations kept, and resumes once the frame is done.
        let mut withdrawal = FirstPanic::new();
        withdrawal.contain(|| self.drag.withdraw_unregistered_answers());
        let Some((producer_id, outcome, any_retry_needed)) = drawn else {
            drawing.absorb(withdrawal);
            drawing.resume();
            unreachable!("BUG: a draw that produced no outcome holds its panic");
        };
        // The presentation whose segment produced `outcome` above is never
        // inferred as `primary()`: test scaffolding can attach content to a
        // secondary and exercises this attribution. Production secondary
        // windows share a UI runtime only without content, because this
        // transaction has one constraints set, one sink, and retains only the
        // last produced scene. Admitting content in a shared UI runtime needs
        // per-presentation constraints, sinks, and submit routing; this
        // producer lookup does not define last-scene-wins behavior.
        let producer = self
            .presentations
            .get(producer_id)
            .unwrap_or_else(|| self.presentations.primary());

        // The submit gate: withheld while the PRODUCER's own first frame is
        // deferred -- see this method's own doc for why this is a SEPARATE
        // check from `draw_frame_entered`'s segment gate, not a redundant
        // re-check of the same decision.
        let should_send = !producer.clock().is_deferred();

        let mut presented = false;
        // `any_retry_needed`, not "the producer's outcome was Errored": with more
        // than one presentation mounted, an earlier presentation's failed
        // segment followed by a clean sibling `Painted` must still arm the
        // retry — keying this off the LAST outcome alone would end such a
        // pump in `mark_rendered()`, clearing the very wake the failed
        // presentation's retry needs (and on a pump whose failure consumed
        // its build-dirty state, nothing else would ever reopen the gate).
        let mut retry_needed = any_retry_needed;
        // Tracks a NARROWER condition than `retry_needed`: what a SUBMIT
        // verdict owes the retry beyond its wake: a repaint
        // ([`Self::mark_needs_full_repaint_for`]) or the withheld version again. A
        // post-pipeline Tail/Scene panic has already re-dirtied the exact
        // failed presentation in the per-presentation catch; it never sets
        // this pump-local flag. A structured pipeline error, or a panic in
        // Build/Finalize/Pipeline, has not successfully produced a scene and
        // likewise does not use this submit-specific flag.
        let mut retry_draw = super::settlement::RetryDraw::Wake;
        let mut replay_committed_input = false;
        // Only a scene the screen shows (or already showed: no damage) may
        // change the system bars; a withheld one takes its style with it, and the next
        // painted frame probes its own.
        let mut overlay_styles = None;
        // The first panic of a layer read's reply, resumed with the rest of this tail's panics.
        let mut hover_panic = FirstPanic::new();
        use crate::sink::SubmitVerdict;
        // A withheld scene gets no verdict to reset the streak: its clean segment does.
        if !should_send && matches!(outcome, FramePaintOutcome::Painted(_)) {
            producer.reset_frame_failure_streak();
        }
        if should_send && let FramePaintOutcome::Painted(publication) = outcome {
            // What the frame commits once its verdict is known, captured before the sink sees it:
            // the layer reads parked for this scene read it now, and are answered once a verdict
            // says the scene was shown.
            let pending = Self::capture_pending_frame(producer, frame_time, &publication.scene);
            // The sink this frame reaches paces the presentation's next frames (ADR-0305 §5).
            producer.set_in_flight_limit(in_flight_limit);
            // The verdict is kept apart from the span's teardown: a subscriber that panics when
            // the `submit` span exits must not lose a verdict the sink already returned.
            let mut submitted = None;
            let mut attempted_epoch = None;
            let span_outcome = catch(|| {
                let _presentation = presentation_span(producer.id()).entered();
                let _submit = tracing::debug_span!(target: "flui.frame", "submit").entered();
                // The stamp the sink settles this frame by, taken only once the sink is
                // reached: a frame a subscriber stopped first takes no epoch.
                let epoch = self.next_frame_epoch();
                attempted_epoch = Some(epoch);
                let mut publication = publication;
                // A window that lost what it showed is drawn whole until a frame from the first
                // one submitted since is shown.
                producer.carry_lost_content(&mut publication, epoch);
                producer.carry_debug_overlays(epoch);
                sink.set_debug_overlays(producer.debug_overlays());
                sink.keep_frame_timings(producer.times_frames());
                // The raster side samples the frame's tracks from the frame's time on, and
                // the events that follow are hit-tested at the same ticks (ADR-0439 §3).
                publication.cadence =
                    self.state_track_cadence(producer, &publication.scene, frame_time, epoch);
                submitted = Some((epoch, sink.submit(epoch, publication)));
                producer.tell_time_line(FrameFact::Submitted(epoch));
            });
            let (epoch, render_verdict) = match (submitted, span_outcome) {
                (Some(submitted), Ok(())) => submitted,
                // The sink answered and only the subscriber failed: settle what the verdict owes,
                // then resume that failure with the first panic of the frame.
                (Some(submitted), Err(payload)) => {
                    hover_panic.absorb(FirstPanic::from(payload));
                    submitted
                }
                // The sink panicked, or the span failed before it was called. Either way the scene
                // is lost after the pipeline consumed its paint work: the repaint and the wake are
                // owed before the first failure resumes, and a later failure of theirs yields to it.
                (None, Err(payload)) => {
                    if let Some(epoch) = attempted_epoch {
                        producer.debug_overlays_unshown(epoch);
                    }
                    let mut later = FirstPanic::new();
                    later.contain(|| Self::abandon_pending_frame(producer, pending));
                    later.contain(|| {
                        self.mark_needs_full_repaint_for(producer);
                        self.wake_frame();
                    });
                    if let Some(later) = later.into_payload() {
                        flui_foundation::panic::discard_payload(later);
                    }
                    // A failure telling the OS about a drag came before the sink's.
                    withdrawal.absorb(FirstPanic::from(payload));
                    withdrawal
                        .into_caught()
                        .expect("BUG: a payload was just recorded")
                        .raise();
                }
                (None, Ok(())) => {
                    unreachable!("BUG: the submit closure returns only after the sink answered")
                }
            };
            let pending = pending.stamped(epoch);
            let queued = match render_verdict {
                SubmitVerdict::Queued => Some(None),
                SubmitVerdict::QueuedReplacing(replaced) => Some(Some(replaced)),
                SubmitVerdict::Presented
                | SubmitVerdict::NoPresent
                | SubmitVerdict::NotShown
                | SubmitVerdict::Retry
                | SubmitVerdict::SurfaceStale
                | SubmitVerdict::DeviceLost
                | SubmitVerdict::Failed
                | SubmitVerdict::Refused
                | SubmitVerdict::Skipped => None,
            };
            if let Some(replaces) = queued {
                // The sink took the frame and settles it later, by its stamp: the record waits
                // for that settlement, which arms whatever retry its verdict needs.
                hover_panic.absorb(Self::queue_pending_frame(producer, pending, replaces));
            } else {
                // A frame the sink answered inline with a verdict that commits it supersedes every
                // frame it queued before: what they read waits for a later scene, and a settlement
                // of theirs that still arrives is stale, so it cannot commit an older tree or older
                // input regions. A frame that commits nothing leaves them to their settlements,
                // which may still show them.
                let commits = matches!(
                    render_verdict,
                    SubmitVerdict::Presented | SubmitVerdict::NoPresent
                );
                let superseded = if commits {
                    std::mem::take(&mut *producer.pending_frames.borrow_mut())
                } else {
                    std::collections::VecDeque::new()
                };
                for superseded in superseded {
                    hover_panic.contain(|| Self::abandon_pending_frame(producer, superseded));
                }
                let mut raster_counters = None;
                hover_panic.contain(|| {
                    raster_counters = sink.take_raster_counters();
                });
                let mut gpu_fault = None;
                hover_panic.contain(|| {
                    gpu_fault = sink.take_gpu_fault();
                });
                let held = std::mem::replace(&mut hover_panic, FirstPanic::new());
                let tail = self.settle_pending_frame(
                    producer,
                    pending,
                    render_verdict,
                    raster_counters.as_ref(),
                    gpu_fault,
                    held,
                );
                presented = tail.presented;
                retry_needed |= tail.retry_needed;
                retry_draw = tail.retry_draw;
                replay_committed_input = tail.replay_committed_input;
                overlay_styles = tail.overlay_styles;
                hover_panic = tail.held;
            }
            // The GPU times of this presentation's earlier frames, read back since the last
            // submit: each lands on its own frame's snapshot (ADR-0388).
            hover_panic.absorb(self.record_gpu_times(producer, sink));
        }
        // The tracks of the scene the window shows move with its frame, before the hover below
        // reads where they stand (ADR-0439 §3, §4).
        let mut tracks_move = false;
        hover_panic.contain(|| {
            let moved;
            (moved, tracks_move) = self.draw_tracks(producer, frame_time, sink);
            presented |= moved;
        });

        // The surfaces of the popups follow the tree the window shows, before the hover below reads
        // what their pointers are over.
        for presentation in self
            .presentations
            .iter()
            .filter(|presentation| presentation.frame_commit_state() == FrameCommitState::Committed)
        {
            hover_panic.absorb(presentation.follow_popups());
        }

        // Each window refreshes from its own acknowledged tree. A sibling's
        // failed segment cannot substitute its tree or suppress this work.
        for presentation in self
            .presentations
            .iter()
            .filter(|presentation| presentation.frame_commit_state() == FrameCommitState::Committed)
            // Hover holds while a scroll is latched (ADR-0208 rule 6).
            .filter(|presentation| !presentation.gestures().is_hover_frozen())
        {
            hover_panic.absorb(Self::refresh_hover_of(presentation));
        }

        // The one place a frame decides whether the loop continues itself.
        // A frame that presents is followed by the compositor's own pacing,
        // but a frame that did NOT present continues the loop only if this
        // decision arms a wake — so a stall is legible here and nowhere
        // else: `presented=false retry_needed=false` is a frame that
        // consumed the work and left nothing to come back for. Same target
        // and level as `flui.pace`'s wake trace, which fires once per
        // platform wake; this one fires once per frame.
        // What the verdict owes (the retry, or the rendered mark) runs before a held failure of the
        // layer-read reply or of the sink's own span resumes; the work is contained so that it
        // cannot replace that failure.
        // The verdict's debt runs contained so it cannot replace a failure.
        let mut settle_panic = FirstPanic::new();
        settle_panic.contain(|| {
            tracing::trace!(
                target: "flui.pace",
                event = "frame_tail",
                presented,
                any_retry_needed,
                retry_needed,
                retry_draw = ?retry_draw,
                "frame tail resolved"
            );

            if retry_needed {
                // `wake_frame()` alone re-opens `draw_frame_entered`'s
                // per-presentation segment gate but never touches `PipelineOwner`'s
                // own independent dirty tracking — the frame that just failed to
                // submit had already consumed whatever was dirty producing the
                // scene it tried to send, so an otherwise-unchanged tree finds
                // nothing dirty on the retry pump, produces `Idle`, and
                // `mark_rendered()` clears the flag having never reached
                // `render_scene`: one no-op frame, then the retry silently parks.
                //
                // `retry_draw` (set only by the submit verdicts; post-pipeline
                // segment panics were already re-dirtied at their exact
                // per-presentation catch) gives the retry its work: a
                // [`Self::mark_needs_full_repaint_for`] after a submit that
                // consumed the scene (see that function's own doc for why
                // `mark_needs_paint`, not `mark_needs_layout`, is the right
                // weight), or, after `NotShown`, the withheld version owed to
                // the scene, which the retry publishes again without painting
                // (ADR-0304 §7). Addressed to `producer` — the presentation
                // whose segment actually produced the scene that just failed
                // to submit, resolved above and NEVER assumed to be
                // `primary()` (this method's own doc, at the `producer`
                // binding, explains why the two can differ).
                //
                // Steady-state cost of a PERMANENTLY failing submit: unlike the
                // pre-frame device-recovery path, this arm is not gated by
                // the raster executor's rebuild backoff — a surface that keeps
                // failing every submit retries every wake, throttled only by
                // `frame_pacing.rs`'s fallback wake (one display period after
                // the last present), running a full-tree paint each time
                // (a withheld frame past its budget waits out the
                // dropped-frame backoff instead, ADR-0335).
                self.owe_retry_draw(producer, retry_draw);
                // Still called unconditionally for every `retry_needed` cause,
                // retryable pipeline `Errored` included: unlike the pre-frame success arm
                // (which runs synchronously right before this same call's own
                // `render_frame`, so nothing external needs poking),
                // every cause here fails INSIDE this call — the retry can only
                // happen on a LATER wake, so the platform still needs the poke
                // `wake_frame()` provides regardless of whether a repaint was
                // also marked above.
                self.wake_frame();
            } else {
                self.mark_rendered();
            }
        });
        // A subscriber or waker that failed while the frame settled what the sink's verdict owes
        // is secondary to the failure that came first.
        hover_panic.absorb(settle_panic);
        // Held input the commit released replays before the first panic resumes, as a queued
        // frame's settlement does, so a panic that came first does not strand it. Also replay
        // presentations that already committed and still hold input (e.g. restored after a
        // contained panic or appended reentrantly during a previous replay) even on an Idle frame.
        for presentation in self.presentations.iter() {
            let due_here = (replay_committed_input && presentation.id() == producer.id())
                || (presentation.held_input_is_due() && self.holds_input(presentation));
            if due_here {
                hover_panic.contain(|| self.replay_committed_held_input(presentation));
            }
        }
        // A failure telling the OS about a drag came before these; keep it held
        // so the post-`mark_rendered` wakes and overlay-style delivery still run.
        withdrawal.absorb(hover_panic);
        let mut delivery_panic = FirstPanic::new();

        // Animation continuation wake — deliberately placed AFTER
        // `mark_rendered()`/the retry check above, not inside
        // `draw_frame_entered`'s vsync loop where an earlier version of
        // this method raised it. Reason, found by a production-sequence
        // probe rather than assumed:
        // `draw_frame_entered`'s own tick already ran (this method called
        // it above), so `presentation.vsync().has_running()` here reads
        // the SAME post-tick state the ticker's should-schedule-tick check
        // reads — but `mark_rendered()` unconditionally clears
        // `needs_redraw` to `false`, and a `wake_frame()` call made BEFORE
        // that point (inside `draw_frame_entered`) gets silently clobbered
        // within this SAME callback. On the real desktop path, where the
        // next platform callback's own dirty gate (`wake_action`, in
        // `frame_pacing.rs`) reads `needs_redraw()`/`has_pending_work()` fresh —
        // neither of which a bare running controller with no other
        // tree-visible effect keeps true — that clobber is a genuine,
        // silent stall: the controller never receives another tick after
        // its anchor frame.
        //
        // Marks a fresh `Animation` demand here (this pump's own mask was
        // already cleared by the produce above) specifically so
        // `try_arm_redraw_request` has something nonempty to arm — this is
        // demand for the NEXT pump, a different concern from the
        // before-tick mark in `draw_frame_entered` that feeds THIS pump's
        // own segment. Still edge-triggered (coalesces repeated callbacks
        // under backpressure into one wake, same as before this move) —
        // only the ordering relative to `mark_rendered()` changed.
        for presentation in self.presentations.iter() {
            let ticks = presentation.vsync().has_running() && !presentation.motion_is_paused();
            // A motion track the window's frames move wants the next one as a ticker does.
            let tracks = tracks_move && presentation.id() == producer.id();
            if (ticks || tracks)
                && self.scheduler.frames_enabled()
                && presentation.text_preparation.borrow().segment.is_none()
                && !presentation.clock().is_hidden()
            {
                presentation.clock().mark_demand(DemandKind::Animation);
                if presentation.clock().try_arm_redraw_request() {
                    delivery_panic.contain(|| self.wake_frame());
                }
            }
        }

        // Last, so a panicking chrome callback skips none of the frame's own
        // obligations; this frame's mark_rendered must not erase accepted
        // sampling debt either, so the wakes still run before it resumes.
        if let Some(styles) = overlay_styles {
            // A chrome callback's panic is held so the frame's obligations run.
            delivery_panic.contain(|| {
                producer.with_window(|window| producer.overlay_style.deliver(window, styles));
            });
        }
        delivery_panic.absorb(self.wake_pending_pointer_samples(true));
        delivery_panic.contain(|| self.wake_for_late_demand(retry_needed));
        // A failure telling the OS about a drag came before the frame's delivery.
        withdrawal.absorb(delivery_panic);
        withdrawal.resume();
        presented
    }

    /// Re-hit-tests `presentation`'s stationary pointing devices against its committed tree, so
    /// hover follows what the screen shows. A frame that changed nothing a hit test reads, under
    /// pointers that have not moved since the last refresh, hit-tests none of them: the tracker
    /// is told the tree's revision. Returns the first panic of a hit test or of the refresh,
    /// after the refresh ran.
    pub(super) fn refresh_hover_of(presentation: &PresentationState) -> FirstPanic {
        let hit_panic = std::cell::Cell::new(FirstPanic::new());
        let partial = std::cell::Cell::new(false);
        // Hover refresh runs contained so the frame's obligations run; its
        // failure follows the hit tests' own.
        let mut refresh = FirstPanic::new();
        refresh.contain(|| {
            let tracker = presentation.gestures().mouse_tracker();
            // Read at now, before the probes below read their tracks at now or later: a track
            // at rest then is at rest for every probe.
            let revision = presentation.hit_revision(presentation.hit_time(None));
            tracker.refresh_devices(revision, |surface, position, kind| {
                let mut result = presentation.gestures().hit_paths().path();
                // A committed frame has published its layout, so the
                // tree answers; a render object's panic is a miss and
                // reported after the refresh. Each device is probed in
                // the tree of the surface it hovers, its tracks read where the window shows
                // them now.
                let query = presentation.pointer_hit_query(kind, None);
                match presentation.hit_test_surface(surface, &mut result, position, query) {
                    ViewHitTest::Answered { panic: None } => {}
                    ViewHitTest::Answered {
                        panic: Some(payload),
                    } => {
                        let mut held = hit_panic.take();
                        held.absorb(FirstPanic::from(payload));
                        hit_panic.set(held);
                        partial.set(true);
                    }
                    ViewHitTest::TreeBusy => partial.set(true),
                }
                result
            });
        });
        // An answer missing a panicked subtree, or a busy tree's empty one, is asked again at
        // the next refresh, though nothing a hit test reads changed, even when a callback of
        // this refresh unwound out of it. Nothing holds the tracker here: the refresh borrows it
        // only inside scoped blocks, released as a panic unwinds.
        if partial.get() {
            presentation.gestures().mouse_tracker().forget_refresh();
        }
        let mut first = hit_panic.into_inner();
        first.absorb(refresh);
        first
    }

    /// Ask for the next frame when this one raised demand its pipeline will
    /// not serve.
    ///
    /// Two kinds arrive after a presentation's segment has consumed its dirt
    /// and so reach no host gate on their own: a redraw request made after the
    /// segment took the presentation's redraw bit (an orphaned focus, a
    /// semantics subscriber that panicked), which [`Self::mark_rendered`]
    /// would otherwise clear; and a visual update the scheduler declined
    /// because the frame was still in its pipeline slot (a hover callback's
    /// state change, a paint-time mark), which leaves the tree dirty with no
    /// frame scheduled. A frame that already armed its retry needs neither,
    /// and a presentation waiting out a dropped frame's backoff is woken by
    /// its retry deadline instead.
    fn wake_for_late_demand(&self, retry_needed: bool) {
        let late_visual_update = self.scheduler.take_late_visual_update();
        if retry_needed {
            return;
        }
        let late = self.presentations.iter().any(|presentation| {
            presentation.failure_retry_at().is_none()
                // A presentation at its in-flight limit is woken by the settlement that frees a
                // place (ADR-0305 §5).
                && !presentation.frames_in_flight().is_saturated()
                && !presentation.device_abandoned()
                && (presentation.redraw_requested_since_watch()
                    || (late_visual_update && presentation.has_pending_work_snapshot()))
        });
        if late {
            self.wake_frame();
        }
    }

    fn wake_pending_pointer_samples(&self, include_hover_refresh: bool) -> FirstPanic {
        let mut first = FirstPanic::new();
        for presentation in self
            .presentations
            .iter()
            .filter(|presentation| !presentation.closing_requested.get())
        {
            let hover_refresh = include_hover_refresh
                && presentation.frame_commit_state() == FrameCommitState::Committed
                && presentation.gestures().has_pending_hover_refresh();
            if presentation.gestures().has_pending_pointer_samples()
                || presentation.gestures().has_pending_motion()
                || hover_refresh
            {
                // A redraw request runs contained so the other presentations run.
                first.contain(|| self.request_redraw_for(presentation));
            }
        }
        first
    }

    /// Finalize and record this pump's [`flui_scheduler::FrameSnapshot`] for
    /// `presentation`, IF a segment ran for `presentation` specifically and its span was taken
    /// when the frame was submitted (`telemetry.segment`, from `PresentationState::take_last_segment_span`,
    /// is `Some`) — a presentation whose
    /// segment was skipped entirely this pump (`draw_frame_entered`'s own
    /// gate) has nothing to record.
    ///
    /// `presentation` must be the exact presentation whose segment produced
    /// the outcome being submitted this call — [`Self::render_frame`]
    /// resolves this from `draw_frame_entered`'s own returned producer id,
    /// never `self.presentations.primary()` unconditionally. With more than
    /// one presentation mounted, a pump where the primary's segment is
    /// skipped (nothing dirty) while a secondary's produces must not record
    /// against `primary()`: a stale span from an earlier pump would pass the
    /// guard below and record a `FrameSnapshot` with a duplicate `frame_id`
    /// (the primary's `produced_count` is unchanged) and drain the primary's
    /// pending input epochs into a frame it never produced. The span is read
    /// and cleared per presentation by `take_last_segment_span`, so a
    /// presentation not addressed here never has its span read and a span is
    /// never read twice.
    ///
    /// Called only from the branches of [`Self::render_frame`] that
    /// reached a real submit attempt (never for `Ok(false)`/no-damage, whose
    /// pending input epochs must stay buffered for a later, real submit).
    ///
    /// `epochs` decides whether this presentation's pending input epochs are
    /// drained into the recorded snapshot ([`EpochDisposition::Drain`], the
    /// common case) or merely read from without consuming them
    /// ([`EpochDisposition::Retain`]) — see that type's own doc for why a
    /// submit failure that arms a retry must use `Retain`: draining on the
    /// failed attempt would leave the eventual retry's own real submit with
    /// nothing pending to attribute to the frame that actually reaches the
    /// screen.
    ///
    /// `telemetry` was taken when the frame was handed to its sink: its frame time (the pump's,
    /// recorded as the snapshot's `clock_timestamp` so a late segment start shows against it),
    /// its segment's span, and its cut, so a frame settled after later ones were produced keeps
    /// its own frame id and drains only the input epochs stamped before it was submitted.
    ///
    /// `frame_epoch` is the stamp the sink was handed the frame under, which the frame's GPU
    /// time names it by when it arrives later (ADR-0388).
    pub(super) fn record_submit_telemetry(
        &self,
        telemetry: super::settlement::SubmittedTelemetry,
        presentation: &PresentationState,
        submit_at: Instant,
        present_outcome: PresentOutcome,
        raster: Option<&flui_foundation::RasterCounters>,
        epochs: EpochDisposition,
    ) {
        if let Some((segment_start, segment_end, phases)) = telemetry.segment {
            let times = FrameTimes {
                clock_timestamp: telemetry.frame_time,
                segment_start,
                segment_end,
                submit_at,
                phases,
            };
            let address = flui_foundation::PresentationAddress {
                ui_runtime_id: self.id,
                presentation_id: presentation.id(),
            };
            let snapshot = match epochs {
                EpochDisposition::Drain => presentation.clock().record_frame(
                    telemetry.cut,
                    address,
                    telemetry.epoch,
                    times,
                    present_outcome,
                    raster.copied(),
                ),
                EpochDisposition::Retain => presentation.clock().record_frame_retaining_epochs(
                    telemetry.cut,
                    address,
                    telemetry.epoch,
                    times,
                    present_outcome,
                    raster.copied(),
                ),
            };
            // A GPU time that arrived before this frame was recorded rides on its snapshot. Each
            // event runs contained, so a subscriber that panics on the first still gets the
            // second, which no later answer could send again; the first panic goes on to the
            // caller's containment.
            let mut caught = FirstPanic::new();
            caught.contain(|| Self::emit_frame_telemetry(presentation, &snapshot));
            caught.contain(|| Self::emit_frame_gpu_time(&snapshot));
            caught.resume();
        }
    }

    /// Trace `snapshot` as a `flui.frame` `frame_telemetry` event. Its ids are primitives
    /// (ADR-0242 §7): the runtime and the presentation as their packed `as_u64`, the frame as
    /// its number, so a reader such as `flui-devtools`' capture rebuilds the typed ids from them.
    fn emit_frame_telemetry(presentation: &PresentationState, snapshot: &FrameSnapshot) {
        if !tracing::enabled!(target: "flui.frame", tracing::Level::TRACE) {
            return;
        }

        let outcome = match snapshot.present_outcome {
            PresentOutcome::Presented => "presented",
            PresentOutcome::Errored => "errored",
            _ => "unknown",
        };
        let input_latency_max_us = snapshot
            .latencies()
            .map(|(_, latency)| Self::duration_micros_saturated(latency))
            .max()
            .unwrap_or(0);

        let segment_us = Self::duration_micros_saturated(snapshot.segment_span());
        let build_us = Self::duration_micros_saturated(snapshot.phase_duration(FramePhase::Build));
        let layout_us =
            Self::duration_micros_saturated(snapshot.phase_duration(FramePhase::Layout));
        let paint_us = Self::duration_micros_saturated(snapshot.phase_duration(FramePhase::Paint));
        let composite_us =
            Self::duration_micros_saturated(snapshot.phase_duration(FramePhase::Composite));
        let produce_to_present_us = Self::duration_micros_saturated(
            snapshot
                .submit_at
                .saturating_duration_since(snapshot.clock_timestamp),
        );

        // A frame whose sink reported no raster counters carries none of their fields: tracing
        // records an `Option` field only when it is `Some`.
        let raster = snapshot.raster.as_ref();
        // Each holder's bytes, named `memory_<holder>_bytes` as
        // `MemoryHolderKind::name` spells them.
        let held = |kind: MemoryHolderKind| raster.map(|raster| raster.memory.holder(kind));
        tracing::trace!(
            target: "flui.frame",
            event = "frame_telemetry",
            ui_runtime_id = snapshot.address.ui_runtime_id.as_u64(),
            presentation = snapshot.address.presentation_id.as_u64(),
            frame_id = snapshot.frame_id.get(),
            present_outcome = outcome,
            segment_us,
            build_us,
            layout_us,
            paint_us,
            composite_us,
            produce_to_present_us,
            input_count = snapshot.input_epochs.len(),
            input_latency_max_us,
            input_epochs_overflowed = snapshot.input_epochs.overflowed(),
            produces_deferred = presentation.clock().produces_deferred(),
            frames_dropped = presentation.frames_dropped(),
            nodes_entered = raster.map(|raster| raster.nodes_entered),
            cull_tests = raster.map(|raster| raster.cull_tests),
            chunks_recorded = raster.map(|raster| raster.chunks_recorded),
            region_passes = raster.map(|raster| raster.region_passes),
            recording_cache_hits = raster.map(|raster| raster.recording_cache_hits),
            recording_cache_evictions = raster.map(|raster| raster.recording_cache_evictions),
            memory_pinned_bytes = raster.map(|raster| raster.memory.pinned),
            memory_cache_bytes = raster.map(|raster| raster.memory.cache),
            memory_transient_bytes = raster.map(|raster| raster.memory.transient),
            memory_retained_bytes = raster.map(|raster| raster.memory.retained),
            memory_budget_bytes = raster.map(|raster| raster.memory.budget),
            memory_overrun_bytes = raster.map(|raster| raster.memory.overrun),
            memory_retained_images_bytes = held(MemoryHolderKind::RetainedImages),
            memory_layer_textures_bytes = held(MemoryHolderKind::LayerTextures),
            memory_buffers_bytes = held(MemoryHolderKind::Buffers),
            memory_uniforms_bytes = held(MemoryHolderKind::Uniforms),
            memory_scene_attachments_bytes = held(MemoryHolderKind::SceneAttachments),
            memory_recordings_bytes = held(MemoryHolderKind::Recordings),
            memory_paths_bytes = held(MemoryHolderKind::Paths),
            memory_images_bytes = held(MemoryHolderKind::Images),
            memory_glyphs_bytes = held(MemoryHolderKind::Glyphs),
            memory_color_luts_bytes = held(MemoryHolderKind::ColorLuts),
            memory_scene_meshes_bytes = held(MemoryHolderKind::SceneMeshes),
            memory_scene_environments_bytes = held(MemoryHolderKind::SceneEnvironments),
            memory_offscreen_targets_bytes = held(MemoryHolderKind::OffscreenTargets),
            memory_scene_images_bytes = held(MemoryHolderKind::SceneImages),
            memory_pass_attachments_bytes = held(MemoryHolderKind::PassAttachments),
            memory_line_meshes_bytes = held(MemoryHolderKind::LineMeshes),
            pipeline_builds = raster.map(|raster| u64::from(raster.pipeline_builds)),
            ktx2_levels_decoded = raster.map(|raster| raster.ktx2_levels_decoded),
            ktx2_images_refused = raster.map(|raster| raster.ktx2_images_refused),
            chunks_left_out = raster.map(|raster| raster.chunks_left_out),
            first_left_out_kind = raster
                .and_then(|raster| raster.first_left_out)
                .map(|first| first.kind.name()),
            first_left_out_x = raster
                .and_then(|raster| raster.first_left_out)
                .map(|first| i64::from(first.bounds.left())),
            first_left_out_y = raster
                .and_then(|raster| raster.first_left_out)
                .map(|first| i64::from(first.bounds.top())),
            first_left_out_width = raster
                .and_then(|raster| raster.first_left_out)
                .map(|first| i64::from(first.bounds.width())),
            first_left_out_height = raster
                .and_then(|raster| raster.first_left_out)
                .map(|first| i64::from(first.bounds.height())),
            color_glyphs_unplaced = raster.map(|raster| raster.color_glyphs_unplaced),
            svg_glyphs_drawn_as_fallback =
                raster.map(|raster| raster.svg_glyphs_drawn_as_fallback),
            dashed_strokes_drawn_solid = raster.map(|raster| raster.dashed_strokes_drawn_solid),
            scene3d_viewports_clamped = raster.map(|raster| raster.scene3d_viewports_clamped),
            shader_images_missing = raster.map(|raster| raster.shader_images_missing),
            glyph_atlas_occupancy_permille =
                raster.map(|raster| u64::from(raster.glyph_atlas_occupancy_permille)),
            texture_atlas_occupancy_permille =
                raster.map(|raster| u64::from(raster.texture_atlas_occupancy_permille)),
            inbox_wait_us = raster.map(|raster| raster.inbox_wait_us),
            raster_cpu_us = raster.map(|raster| raster.raster_cpu_us),
            // A step the frame did not run has no field (ADR-0459 §2).
            raster_plan_us = raster.and_then(|raster| raster.phases.plan.micros()),
            raster_record_us = raster.and_then(|raster| raster.phases.record.micros()),
            raster_lower_us = raster.and_then(|raster| raster.phases.lower.micros()),
            raster_replay_us = raster.and_then(|raster| raster.phases.replay.micros()),
            raster_blit_us = raster.and_then(|raster| raster.phases.blit.micros()),
            raster_overlay_us = raster.and_then(|raster| raster.phases.overlay.micros()),
            raster_submit_us = raster.and_then(|raster| raster.phases.submit.micros()),
            raster_present_us = raster.and_then(|raster| raster.phases.present.micros()),
            render_passes = raster.map(|raster| raster.gpu.render_passes),
            pipeline_binds = raster.map(|raster| raster.gpu.pipeline_binds),
            bind_group_binds = raster.map(|raster| raster.gpu.bind_group_binds),
            draws = raster.map(|raster| raster.gpu.draws),
            texture_copies = raster.map(|raster| raster.gpu.texture_copies),
            clip_masks = raster.map(|raster| raster.gpu.clip_masks),
            multisample_passes = raster.map(|raster| raster.gpu.multisample_passes),
            sample_downgrades = raster.map(|raster| raster.gpu.sample_downgrades),
            texture_creations = raster.map(|raster| raster.gpu.texture_creations),
            bind_group_creations = raster.map(|raster| raster.gpu.bind_group_creations),
            uploaded_bytes = raster.map(|raster| raster.gpu.uploaded_bytes),
            copied_bytes = raster.map(|raster| raster.gpu.copied_bytes),
            resolved_bytes = raster.map(|raster| raster.gpu.resolved_bytes),
            "frame telemetry"
        );
    }

    /// Take from `sink` the GPU times of `presentation`'s earlier frames and record each on its
    /// frame's snapshot, tracing a `frame_gpu_time` event for each one that landed (ADR-0388): the
    /// snapshot was recorded, and its `frame_telemetry` event sent, before the time existed. A
    /// time whose frame is not recorded yet waits in the presentation's clock and is traced
    /// with that frame's `frame_telemetry` ([`Self::record_submit_telemetry`]). The sink and the
    /// subscriber run contained: a panic in either is returned for the frame's tail, which
    /// still settles, and a subscriber that panics on one event loses no later time.
    fn record_gpu_times<S: crate::sink::FrameSink + ?Sized>(
        &self,
        presentation: &PresentationState,
        sink: &mut S,
    ) -> FirstPanic {
        let mut caught = FirstPanic::new();
        let mut times = self.gpu_times.take();
        times.clear();
        caught.contain(|| sink.take_gpu_times(&mut times));
        for time in times.drain(..) {
            presentation.tell_agents_of_gpu_time(time.epoch, time.gpu);
            if let Some(snapshot) = presentation.clock().record_gpu_time(time.epoch, time.gpu) {
                caught.contain(|| Self::emit_frame_gpu_time(&snapshot));
            }
        }
        self.gpu_times.set(times);
        // The steps and passes the sink timed, while a perf span holds a time line (ADR-0603 §3).
        // The sink serves this presentation alone, so each set is filed with its own window.
        if presentation.times_frames() {
            let mut timings = Vec::new();
            caught.contain(|| sink.take_frame_timings(&mut timings));
            for timing in timings {
                presentation.tell_time_line(FrameFact::Timed(timing));
            }
        }
        caught
    }

    fn emit_frame_gpu_time(snapshot: &FrameSnapshot) {
        let Some(gpu) = snapshot.gpu_time else {
            return;
        };
        tracing::trace!(
            target: "flui.frame",
            event = "frame_gpu_time",
            ui_runtime_id = snapshot.address.ui_runtime_id.as_u64(),
            presentation = snapshot.address.presentation_id.as_u64(),
            frame_id = snapshot.frame_id.get(),
            epoch = snapshot.epoch.get(),
            gpu_us = Self::duration_micros_saturated(gpu),
            "frame GPU time"
        );
    }

    /// Traces a `frame_shown` event for a frame the platform reported shown after its snapshot
    /// was recorded, with the largest time from an input it carried to the showing: the
    /// snapshot's `frame_telemetry` event went out before the report existed.
    pub(super) fn emit_frame_shown(snapshot: &FrameSnapshot) {
        let Some(shown) = snapshot.shown_at else {
            return;
        };
        let input_max = snapshot
            .shown_latencies()
            .map(|(_, latency)| latency)
            .max()
            .unwrap_or_default();
        tracing::trace!(
            target: "flui.frame",
            event = "frame_shown",
            ui_runtime_id = snapshot.address.ui_runtime_id.as_u64(),
            presentation = snapshot.address.presentation_id.as_u64(),
            frame_id = snapshot.frame_id.get(),
            epoch = snapshot.epoch.get(),
            submit_to_shown_us =
                Self::duration_micros_saturated(shown.saturating_duration_since(snapshot.submit_at)),
            input_count = snapshot.input_epochs.len(),
            input_to_shown_max_us = Self::duration_micros_saturated(input_max),
            "frame shown"
        );
    }

    /// Takes `web_time::Duration` to match the telemetry API it consumes.
    /// That is the same type as `std::time::Duration` on every target —
    /// `web_time` re-exports `std::time::*` and overrides only `Instant` and
    /// `SystemTime` — so this is a readability choice, not a portability one.
    fn duration_micros_saturated(duration: web_time::Duration) -> u64 {
        u64::try_from(duration.as_micros()).unwrap_or(u64::MAX)
    }
}

/// Every presentation's text-store commits, closed for one frame drive.
///
/// Dropping it restores each presentation's effective barrier, retaining a
/// native preparation wait on normal return or unwind. Queued grants run at the
/// anchor after the drive, never from a destructor. A rejected nested drive
/// restores the enclosing transaction instead of reopening its commits.
struct TextCommitsClosed<'a> {
    first: Option<(&'a PresentationState, bool)>,
    remaining: Vec<(&'a PresentationState, bool)>,
}

impl<'a> TextCommitsClosed<'a> {
    fn close(ui_runtime: &'a UiRuntime) -> Self {
        let mut previous = ui_runtime.presentations.iter().map(|presentation| {
            // Admission precedes this guard. A preexisting native wait is not
            // an enclosing frame transaction: completing that wait must reopen
            // commits instead of restoring the old preparation barrier.
            let retained = presentation
                .text_preparation
                .borrow()
                .holds_document_barrier();
            (
                presentation,
                presentation.text_input().is_transaction_open() && !retained,
            )
        });
        let first = previous.next();
        let remaining: Vec<_> = previous.collect();
        for (presentation, _) in first.iter().chain(&remaining) {
            presentation.text_input().set_transaction_open(true);
        }
        Self { first, remaining }
    }
}

impl Drop for TextCommitsClosed<'_> {
    fn drop(&mut self) {
        for (presentation, open) in self.first.iter().chain(&self.remaining) {
            let retained = presentation
                .text_preparation
                .borrow()
                .holds_document_barrier();
            presentation
                .text_input()
                .set_transaction_open(*open || retained);
        }
    }
}

/// Splits one segment's time into build, layout and paint on the
/// presentation's frame clock, recording the split after every stage so a
/// segment that fails part-way still reports what it spent.
struct PhaseStopwatch<'a> {
    presentation: &'a PresentationState,
    last: Instant,
    phases: FramePhaseDurations,
}

impl<'a> PhaseStopwatch<'a> {
    fn start(presentation: &'a PresentationState) -> Self {
        let phases = FramePhaseDurations::default();
        presentation.record_segment_phases(phases);
        Self {
            presentation,
            last: presentation.clock().now(),
            phases,
        }
    }

    /// Charge the time since the previous lap to `phase`.
    fn lap(&mut self, phase: FramePhase) {
        let now = self.presentation.clock().now();
        let spent = now.saturating_duration_since(self.last);
        self.last = now;
        let slot = match phase {
            FramePhase::Build => &mut self.phases.build,
            FramePhase::Layout => &mut self.phases.layout,
            FramePhase::Paint => &mut self.phases.paint,
            _ => return,
        };
        *slot = slot.saturating_add(spent);
        self.presentation.record_segment_phases(self.phases);
    }
}
