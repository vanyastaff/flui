//! Rendering binding, vsync and frame clock; frame wake; first-frame deferral and frame accounting.

use super::UiRuntime;
use crate::presentation::PresentationState;
use crate::renderer_binding::RenderingBinding;
use flui_animation::Vsync;
use flui_foundation::{PresentationAddress, PresentationId};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

impl UiRuntime {
    // ========================================================================
    // Rendering binding, vsync, frame clock
    // ========================================================================

    /// The render tree, layout/paint pipeline coordination, and semantics
    /// fan-out for this UI runtime's single presentation.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "production frame/input paths read self.renderer directly; \
                      this accessor exists for tests and future external callers"
        )
    )]
    pub(crate) fn renderer(&self) -> &RenderingBinding {
        self.presentations.primary().renderer()
    }

    /// A clone of the PRIMARY presentation's own controller registry for
    /// implicit animations.
    ///
    /// `Vsync` shares its owner-local registry through `Rc`. App
    /// code constructs a `VsyncScope` from this clone so every
    /// implicitly-animated widget below registers its controller here. The
    /// production frame driver (`Self::draw_frame_entered`) ticks EVERY
    /// presentation's own registry once per frame (before that
    /// presentation's build phase) and keeps the frame loop alive until the
    /// last running controller, on any presentation, completes.
    ///
    /// Moved from this UI runtime's own `vsync_slot` to per-presentation storage
    /// (each surface paces its own animations independently)
    /// — this forwarder to `self.presentations.primary()` keeps every
    /// existing single-presentation caller and test unchanged; a genuine
    /// multi-presentation caller reads
    /// `self.presentations.get(id).vsync()` directly instead.
    #[must_use]
    pub fn vsync(&self) -> Vsync {
        self.presentations.primary().vsync()
    }

    /// The raw frame time, relative to this UI runtime's `start`, that every
    /// presentation's [`MotionClock`](flui_animation::MotionClock) maps to
    /// its animation tick.
    ///
    /// Checked in order:
    ///
    /// 1. the test override (`set_now_secs_for_test`, compiled only for
    ///    tests and `testing`), for deterministic stepping through a
    ///    bare `draw_frame`/`render_frame`. An override that is not a valid
    ///    duration (NaN, ±∞, negative) reads as raw time zero, which every
    ///    clock past its first frame treats as stale and holds;
    /// 2. the timestamp of the frame [`Self::pump`] is running — the one
    ///    instant its [`FrameClockSource`](crate::pump::FrameClockSource)
    ///    returned, so `Vsync` controllers advance on the frame's clock, as
    ///    every ticker sees the frame's timestamp;
    /// 3. the UI runtime's clock source now, for a frame driven outside a pump
    ///    (the wall clock for a host's `ClockSource::Platform`).
    pub(super) fn raw_frame_time(&self) -> Duration {
        #[cfg(any(test, feature = "testing"))]
        {
            let bits = self.now_secs_override.load(Ordering::Relaxed);
            if bits != 0 {
                return Duration::try_from_secs_f64(f64::from_bits(bits)).unwrap_or_default();
            }
        }
        match self.frame_time.get() {
            Some(frame_time) => frame_time.saturating_duration_since(self.start),
            None => flui_foundation::MonotonicClock::now(&self.clock)
                .saturating_duration_since(self.start),
        }
    }

    /// Inject a deterministic virtual `now_secs` for test frames: overrides
    /// the wall-clock read `raw_frame_time` otherwise takes, so a test can drive
    /// the Vsync tick and frame accounting from values it controls instead
    /// of racing real elapsed time. `0.0` is stored as a sentinel-adjusted
    /// nonzero bit pattern so `raw_frame_time`'s `bits != 0` check (its "no
    /// override installed" test) cannot mistake an explicit zero override
    /// for an absent one.
    #[cfg(any(test, feature = "testing"))]
    pub fn set_now_secs_for_test(&self, secs: f64) {
        let bits = secs.to_bits();
        let stored = if bits == 0 { 1u64 } else { bits };
        self.now_secs_override.store(stored, Ordering::Relaxed);
    }

    /// Clear the test clock override, reverting to wall-clock time.
    #[cfg(test)]
    #[expect(
        dead_code,
        reason = "no test in this file's migrated set needs to revert to \
                  wall-clock mid-test; kept as the counterpart to \
                  set_now_secs_for_test for whichever future test needs to \
                  revert mid-run instead of dropping the whole ui_runtime"
    )]
    pub(crate) fn clear_now_secs_for_test(&self) {
        self.now_secs_override.store(0, Ordering::Relaxed);
    }

    // ========================================================================
    // Frame wake
    // ========================================================================

    /// Request a redraw (flag only — does not poke the platform window).
    /// See [`Self::needs_redraw`]'s field doc for why this and
    /// [`Self::wake_frame`] share one underlying atomic with `AppRuntime`.
    ///
    /// Every current caller (`attach_root_widget*`, and every
    /// [`Self::handle_input_addressed`] arm not yet ported to it) is still a
    /// primary-only operation, so this marks `self.presentations.primary()`'s
    /// own pump wake bit (ADR-0043 §3) specifically — see
    /// `Self::request_redraw_for` for the addressed counterpart
    /// [`Self::handle_input_addressed`] actually uses.
    pub fn request_redraw(&self) {
        self.request_redraw_for(self.presentations.primary());
    }

    /// [`Self::request_redraw_for`] for presentation `id`; nothing when this
    /// UI runtime no longer hosts it (its close was delivered first).
    pub(crate) fn request_redraw_of(&self, id: PresentationId) {
        if let Some(presentation) = self.presentations.get(id) {
            self.request_redraw_for(presentation);
        }
    }

    /// [`Self::request_redraw`] for `presentation` rather than the primary: the wake bit it marks
    /// is that presentation's own, so a sibling with nothing to draw is not woken. The flag of the
    /// whole UI runtime is set either way, since it wakes an idle event loop.
    pub(super) fn request_redraw_for(&self, presentation: &PresentationState) {
        self.mark_redraw_for(presentation);
        // The flags alone are inert while the event loop is parked: nothing
        // converts them into a frame until SOMETHING pokes the platform: an
        // input-driven redraw request (a drag's scroll write) would leave the
        // loop waiting after the pointer event, the flags unread, and a live
        // drag frozen on screen while the position advanced. The wake sets
        // `needs_redraw` (idempotent with the store above) AND requests a
        // platform redraw.
        // Use the ui_runtime's shared owner-turn delivery ledger. If the platform
        // hook unwinds before posting the redraw, the dirty flags above stay
        // durable and the next ingress or completed command-drain boundary
        // retries the unacknowledged wake generation.
        self.sender_prototype.wake_owner();
    }

    /// The flags of [`Self::request_redraw_for`] without its wake: the runner's frame gate reads
    /// the redraw flag, and the presentation's segment runs.
    fn mark_redraw_for(&self, presentation: &PresentationState) {
        // A presentation that cannot be seen asks for no frame: its mark waits for it to be seen
        // (`set_presentation_hidden`) or for the frame it owes a kept surface (ADR-0357).
        if !presentation.clock().is_hidden() {
            self.needs_redraw.store(true, Ordering::Relaxed);
        }
        presentation.mark_redraw_pending();
    }

    /// The frame a platform asks for after it discarded what `presentation`'s window showed
    /// ([`FrameRequest::content_lost`](flui_platform::FrameRequest::content_lost)) draws the
    /// whole window, though nothing in the tree changed: the presentation owes its window the
    /// held scene with full damage (`PresentationState::lose_content`), which a frame that paints
    /// nothing publishes, and the frame's gate opens. Nothing is painted or recorded again: the
    /// raster side replays the retained scene over the whole surface. It asks for no wake, since
    /// the platform's request is the frame. A presentation that cannot be seen asks for no frame,
    /// as a redraw does not; the debt waits for its first frame seen.
    pub(super) fn redraw_lost_content(&self, presentation: &PresentationState) {
        presentation.lose_content();
        self.mark_redraw_for(presentation);
    }

    /// A frame the development agent asks of `presentation` for itself: a held act's next
    /// boundary, a wait that counts frames, a reading an action owes. It drives a frame as
    /// [`Self::request_redraw_for`] does (the redraw flag a runner's frame gate reads, and the
    /// platform's wake), but marks no work of the presentation's: a frame boundary is all the
    /// agent needs, and the list of what keeps the application from being idle carries the
    /// demand as a wake, never a cause ([`Self::unsettled`], ADR-0400 §3). Input an act queued
    /// is the application's work, asked for with [`Self::request_redraw_for`].
    ///
    /// The mark lasts until the next pump begins; an act still held, or a wait still counting,
    /// asks again at that frame's boundary.
    pub(super) fn request_agent_frame_for(&self, presentation: &PresentationState) {
        presentation.agent_frame_asked.set(true);
        // A presentation that cannot be seen asks for no frame, as a redraw does not.
        if !presentation.clock().is_hidden() {
            self.needs_redraw.store(true, Ordering::Relaxed);
        }
        // The platform hook may unwind: the mark above is durable, and the next ingress or
        // drain boundary retries the unacknowledged wake (`Self::request_redraw_for`).
        self.sender_prototype.wake_owner();
    }

    /// Whether a frame the development agent asks of `presentation` is drawn: the runtime runs
    /// frames and the presentation can be seen, so [`Self::request_agent_frame_for`] marks the
    /// redraw a runner's frame gate reads.
    pub(super) fn draws_agent_frames(&self, presentation: &PresentationState) -> bool {
        self.runs_frames() && !presentation.clock().is_hidden()
    }

    /// Whether the development agent asked for a frame of a presentation that can be seen,
    /// since the last pump began ([`Self::request_agent_frame_for`]).
    pub(super) fn agent_frame_asked(&self) -> bool {
        self.presentations.iter().any(|presentation| {
            presentation.agent_frame_asked.get() && !presentation.clock().is_hidden()
        })
    }

    /// [`Self::request_redraw_for`]'s pipeline-dirtying counterpart,
    /// addressed to exactly `presentation` rather than always the primary.
    /// Forces `presentation` to repaint on its next pump segment even
    /// though nothing in its widget tree itself changed — for a
    /// renderer-side reason the build/layout/paint pipeline has no way to
    /// observe on its own. Every caller resolves `presentation` from the
    /// failure or recovery event it alone owns:
    ///
    /// - [`Self::mark_primary_needs_full_repaint`] (below), for the
    ///   pre-frame GPU device path (`flui-app`'s raster host, after
    ///   the raster executor rebuilt a lost device or the window's display
    ///   changed), where the rebuilt device's backing store was invalidated
    ///   by the loss: the executor draws the next frame it is given in full,
    ///   but nothing reaches it at all unless something forces one. A UI
    ///   runtime has content in its primary presentation only, so `primary()`
    ///   is the only presentation that path has to address.
    /// - [`Self::render_frame`]'s own `retry_needed` arm, for a submit that
    ///   failed with `SurfaceLost`, `DeviceLost`,
    ///   or `SurfaceValidation` mid-frame: the frame that just failed had
    ///   already consumed the pipeline's dirty state producing the scene it
    ///   tried to send, so the eventual retry needs its own fresh reason to
    ///   redo the work, same as the pre-frame case above — addressed to
    ///   that call's own `producer`, NEVER `primary()` unconditionally
    ///   (that method's own doc, at the `producer` binding, explains why
    ///   the two can differ).
    /// - The per-presentation unwind boundary, when a panic escapes after a
    ///   successful pipeline in [`SegmentPhase::Tail`](crate::frame_failure::SegmentPhase::Tail) or
    ///   [`SegmentPhase::Scene`](crate::frame_failure::SegmentPhase::Scene). That catch still holds the exact failed
    ///   presentation, so it re-dirties it immediately instead of asking
    ///   pump-wide producer selection to infer attribution later.
    ///
    /// [`Self::request_redraw_for`] ALONE is necessary but not sufficient
    /// for either: it opens `draw_frame_entered`'s per-presentation segment
    /// gate (`PresentationState::mark_redraw_pending`, read by
    /// `take_redraw_pending`), which is REQUIRED for the segment to run at
    /// all — but an otherwise-unchanged tree, even with that gate open,
    /// still produces `FramePaintOutcome::Idle` and never reaches
    /// `render_scene`, because `PipelineOwner` tracks its own dirty state
    /// independently of the clock's demand mechanism (confirmed by a
    /// probe, not assumed: `should_run_segment()` correctly read `true`
    /// with `request_redraw_for` alone, and the pipeline still produced
    /// `Idle`). Marking the root render object dirty is what gives the
    /// pipeline actual work to redo.
    ///
    /// The work is a paint and a publication, not a redraw of every pixel: a
    /// chunk whose paint records the same commands keeps its version (ADR-0304
    /// §2), so the publication's damage can be `Unchanged`. The full redraw is
    /// the raster side's: a slot whose frame failed, panicked or went unshown
    /// owes a full one until it presents (`ExecutorSlot::owe_full` in
    /// `flui-engine`), and `RasterBase::damage_for` draws in full on a changed
    /// surface or a base the slot does not show.
    ///
    /// [`PipelineOwner::mark_needs_paint`](flui_rendering::pipeline::PipelineOwner::mark_needs_paint), deliberately NOT `mark_needs_
    /// layout`: layout has not changed across either caller's failure —
    /// a device loss invalidates only the renderer's backing store, and a
    /// submit failure (`SurfaceLost`/`DeviceLost`/`SurfaceValidation`) is
    /// likewise a renderer/surface-side rejection of an already-correct
    /// scene, never a report that the widget tree's geometry is wrong — so
    /// only the PAINTED OUTPUT needs to be resubmitted in either case.
    /// `mark_needs_paint` is sufficient because paint is already a
    /// full-tree descent every frame in this codebase (see `docs/` notes on
    /// that shape) — marking just the root non-Idle is enough for the
    /// descent to cover everything beneath it; forcing a full RELAYOUT of
    /// the whole tree for a purely renderer-side rejection would be
    /// strictly heavier than either fix needs. Verified, not assumed:
    /// swapping this one call site is what the SurfaceLost retry test's
    /// by-hand stand-in (`ui_runtime/`'s
    /// `surface_lost_retry_preserves_the_original_input_epoch_for_the_presented_frame`)
    /// also uses `mark_needs_layout` for, but that stand-in predates this
    /// method and was never revisited against the lighter mark — the
    /// device-recovery caller was the first real (non-test) one, and it
    /// takes the lighter one.
    ///
    /// Deliberately NOT extended to a structured pipeline error or to a
    /// boundary panic in Build, Finalize, or Pipeline: those paths have not
    /// successfully consumed the whole pipeline into a scene. The
    /// post-pipeline Tail/Scene distinction above is what makes repainting a
    /// correct retry premise rather than an indiscriminate fallback.
    ///
    /// Reached on every target: [`Self::render_frame`]'s `retry_needed` arm
    /// calls it.
    pub(super) fn mark_needs_full_repaint_for(&self, presentation: &PresentationState) {
        Self::mark_root_needs_paint(presentation);
        // The paint demand is in the tree before the platform wake, which is user code and can
        // unwind: a frame the wake still reaches finds the tree to repaint.
        self.request_redraw_for(presentation);
    }

    /// The paint half of [`Self::mark_needs_full_repaint_for`], for a frame
    /// that is already running and asks for no wake.
    pub(super) fn mark_root_needs_paint(presentation: &PresentationState) {
        presentation
            .renderer()
            .root_pipeline_owner()
            .with_mut(|owner| {
                if let Some(root_id) = owner.root_id() {
                    owner.mark_needs_paint(root_id);
                }
            });
    }

    /// Gives `presentation`'s next frame what the retry a verdict armed needs
    /// it to draw (see [`RetryDraw`](super::settlement::RetryDraw)). A
    /// withheld version is owed to the scene before the platform wake, which
    /// is user code and can unwind; a scene a frame still holds cannot take
    /// the debt, and the retry repaints in full instead.
    pub(super) fn owe_retry_draw(
        &self,
        presentation: &PresentationState,
        draw: super::settlement::RetryDraw,
    ) {
        use super::settlement::RetryDraw;
        match draw {
            RetryDraw::Wake => {}
            RetryDraw::Repaint => self.mark_needs_full_repaint_for(presentation),
            RetryDraw::Republish(version) => {
                if presentation.scene.owe(version).is_ok() {
                    self.request_redraw_for(presentation);
                } else {
                    self.mark_needs_full_repaint_for(presentation);
                }
            }
        }
    }

    /// `Self::mark_needs_full_repaint_for`, addressed to
    /// `self.presentations.primary()`. Its callers are `flui-app`'s raster host
    /// (every native window) and the web runner's device recovery. They run
    /// BEFORE `render_frame`, driven by the raster executor's device health,
    /// with no per-pump `producer` of their own to resolve which presentation
    /// owns the lost device.
    ///
    /// The primary is the right address because a UI runtime has content in its
    /// primary presentation only: `flui-app` opens a window beyond the first
    /// through `Windows`, which gives the window its
    /// own UI runtime, so a device is never shared with a content-bearing
    /// non-primary presentation. A shared UI runtime that admits content in
    /// several presentations would have to address the presentation that owns
    /// the recovered device, and these primary-named methods would become
    /// per-presentation.
    pub fn mark_primary_needs_full_repaint(&self) {
        self.mark_needs_full_repaint_for(self.presentations.primary());
    }

    /// Asks for a frame that draws the primary presentation's held scene over
    /// its whole window: the image the window shows lacks something the next
    /// draw of the same scene has, as a glyph that found no room on its page
    /// (ADR-0511 §2). Nothing in the tree is painted again, as after the
    /// platform discarded what the window showed
    /// ([`FrameRequest::content_lost`](flui_platform::FrameRequest::content_lost)).
    /// A window that cannot be seen draws it once it is.
    // Primary-addressed for the same reason as
    // `mark_primary_needs_full_repaint`.
    pub fn redraw_primary_scene(&self) {
        let presentation = self.presentations.primary();
        presentation.lose_content();
        // The debt is held before the platform wake, which is user code and can unwind.
        self.request_redraw_for(presentation);
    }

    /// [`Self::redraw_primary_scene`] for a renderer that is new and holds nothing: a dropped
    /// frame's wait is over too, since the renderer it was dropped by is gone. A host whose clock
    /// stands still while its application is paused has the picture back with it (ADR-0554 §5).
    // Primary-addressed for the same reason as
    // `mark_primary_needs_full_repaint`.
    pub fn redraw_primary_scene_anew(&self) {
        self.presentations.primary().end_failure_wait();
        self.redraw_primary_scene();
    }

    /// Where the rebuild of the primary presentation's lost GPU device
    /// stands; `None` while its device is healthy. The renderer's owner reads
    /// this to learn that the application asked for a new device after a
    /// rebuild was given up ([`Self::retry_render_device`]).
    // Primary-addressed for the same reason as
    // `mark_primary_needs_full_repaint`.
    #[must_use]
    pub fn primary_device_recovery(&self) -> Option<crate::frame_failure::DeviceRecovery> {
        self.presentations.primary().device_recovery()
    }

    /// Record where the rebuild of the primary presentation's lost GPU device
    /// stands, as its renderer's owner learns it (ADR-0267): `None` once the
    /// device is healthy again.
    ///
    /// Giving the rebuild up reports one
    /// [`FrameFailureKind::DeviceLost`](crate::frame_failure::FrameFailureKind::DeviceLost)
    /// with [`DeviceRecovery::Abandoned`](crate::frame_failure::DeviceRecovery::Abandoned)
    /// and holds the presentation's frames: it asks for none and waits out no
    /// retry. Its pointer sequences are cancelled, what it held for a commit is
    /// dropped, and pointer input is dropped until the hold ends: the user aims
    /// at a picture that no longer follows the application (ADR-0602 §4).
    /// Leaving a given-up state marks the whole tree for repaint and
    /// asks for a frame, since nothing was shown meanwhile; a rebuild that
    /// succeeds is repainted by the renderer's owner, which knows whether the
    /// frame it runs next still needs one.
    ///
    /// A renderer found dead reports one with
    /// [`DeviceRecovery::Dead`](crate::frame_failure::DeviceRecovery::Dead), even
    /// over a given-up rebuild, and releases any hold: the frames go on, the
    /// host answers them without drawing, and the first of them, asked for
    /// here with a full repaint, commits the tree a frame dropped before the
    /// death left uncommitted, with the input it held.
    pub fn note_primary_device_recovery(
        &self,
        recovery: Option<crate::frame_failure::DeviceRecovery>,
    ) {
        let presentation = self.presentations.primary();
        let previous = presentation.replace_device_recovery(recovery);
        let was_frozen = presentation.frozen_picture().is_frozen();
        presentation.frozen_picture().follow(recovery);
        let was_abandoned =
            previous.is_some_and(crate::frame_failure::DeviceRecovery::is_abandoned);
        let abandons = recovery.is_some_and(crate::frame_failure::DeviceRecovery::is_abandoned);
        let dies =
            recovery == Some(crate::frame_failure::DeviceRecovery::Dead) && previous != recovery;
        let gives_up = abandons && !was_abandoned;
        let held_down =
            gives_up.then(|| presentation.held_pointer_input().borrow_mut().drop_aimed());
        let mut told = flui_foundation::panic::FirstPanic::new();
        if gives_up || dies {
            presentation.disarm_failure_retry();
            told.contain(|| {
                self.report_frame_failure(
                    presentation,
                    crate::frame_failure::FrameFailureKind::DeviceLost {
                        recovery: recovery.unwrap_or_default(),
                    },
                );
            });
        }
        if gives_up {
            // After the report, whose handler hears of the loss first: a widget
            // mid-drag undoes what the gesture shows.
            told.contain(|| {
                self.enter(|runtime| {
                    runtime.cancel_pointer_sequences_for(presentation.id());
                });
            });
            // Never admitted, so the cancel above refused none of them.
            for contact in held_down.into_iter().flatten() {
                presentation.gestures().refuse_contact(contact);
            }
            // An OS drag over the window is over nothing from here.
            told.contain(|| {
                self.enter(|runtime| runtime.release_committed_held_drags(presentation));
            });
        }
        if was_frozen && recovery.is_none() {
            // A frame dropped while the asked-for device was awaited waits for
            // nothing more, and is drawn now.
            presentation.end_failure_wait();
        }
        if (was_frozen && recovery.is_none()) || (was_abandoned && !abandons) || dies {
            self.mark_needs_full_repaint_for(presentation);
            self.wake_frame();
        }
        told.resume();
    }

    /// Whether the user acted in the primary presentation since this was last
    /// asked, while its device rebuild was given up: the moment its renderer's
    /// owner tries for another device (ADR-0602 §1).
    // Primary-addressed for the same reason as
    // `mark_primary_needs_full_repaint`.
    #[must_use]
    pub fn take_primary_user_act(&self) -> bool {
        self.presentations.primary().frozen_picture().take_act()
    }

    /// Ask for a new device for every lost GPU device whose rebuild was given
    /// up (ADR-0267): each such presentation returns to
    /// [`DeviceRecovery::Pending`](crate::frame_failure::DeviceRecovery::Pending)
    /// and asks for a frame, before which its renderer's owner probes for a
    /// device in fresh instances to replace the given-up one (ADR-0305 §8); a
    /// probe that answers none gives the device up again. Returns whether any
    /// retry was asked for; a healthy device or one still being rebuilt is
    /// left as it is.
    pub fn retry_render_device(&self) -> bool {
        let mut asked = false;
        for presentation in self.presentations.iter() {
            if presentation.device_abandoned() {
                presentation
                    .replace_device_recovery(Some(crate::frame_failure::DeviceRecovery::Pending));
                self.mark_needs_full_repaint_for(presentation);
                asked = true;
            }
        }
        if asked {
            self.wake_frame();
        }
        asked
    }

    pub(crate) fn surface_restored(&self, id: flui_foundation::PresentationId) {
        if let Some(presentation) = self.presentations.get(id) {
            self.mark_needs_full_repaint_for(presentation);
        }
    }

    /// Whether a redraw is needed.
    pub fn needs_redraw(&self) -> bool {
        self.needs_redraw.load(Ordering::Relaxed)
    }

    /// Mark the frame as rendered, clearing the redraw flag.
    pub fn mark_rendered(&self) {
        self.needs_redraw.store(false, Ordering::Relaxed);
    }

    /// Wake the platform event loop so the next frame is rendered — sets
    /// `needs_redraw` AND pokes the installed window.
    ///
    /// The host supplies a `Send + Sync` closure over this runtime's redraw
    /// debt and a weak reference to its own window. Invoking it does not borrow
    /// widget, renderer or interaction state and keeps no native window alive.
    pub fn wake_frame(&self) {
        (self.wake)();
    }

    /// A cloned, `'static` handle to this UI runtime's wake capability — for a
    /// caller that must move a wake past this UI runtime's own borrow (e.g. an
    /// `async move` block spawned from inside a frame callback, which
    /// outlives the synchronous `&UiRuntime` the callback was given).
    /// `wake_frame()` above is for every same-scope caller instead. The web
    /// runner's GPU device-recovery `spawn_local` is its caller.
    #[must_use]
    pub fn wake_handle(&self) -> Arc<dyn Fn() + Send + Sync> {
        Arc::clone(&self.wake)
    }

    // ========================================================================
    // First-frame deferral and frame accounting. The deferral gate lives on the
    // primary presentation's `FrameClock`; `render_frame` checks it at its
    // submit point.
    // ========================================================================

    /// Defer this UI runtime's primary presentation from sending a produced
    /// frame to the engine until a matching [`Self::allow_first_frame`].
    /// Does NOT stop that presentation's segment from running — see
    /// [`FrameClock::defer`](flui_scheduler::FrameClock::defer)'s own doc.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "no production caller: an application's async-init \
                      deferral has no wiring point, since the UI runtime is \
                      internal to its host"
        )
    )]
    pub(crate) fn defer_first_frame(&self) {
        self.presentations.primary().clock().defer();
    }

    /// Undo one [`Self::defer_first_frame`]. See
    /// [`FrameClock::lift`](flui_scheduler::FrameClock::lift).
    ///
    /// A deferred pump's segment already ran and produced a real (withheld)
    /// scene — see `FrameClock`'s module doc — so
    /// `poll` already cleared that demand; there is nothing retained for a
    /// bare `lift()` alone to produce from. The withheld scene was never
    /// shown, so nothing on screen holds it (see
    /// `RenderingBinding::redirty_root_for_represent`'s own doc for
    /// the identical problem that method exists to solve), so this method
    /// re-dirties the root itself whenever it actually lifts an active
    /// deferral — the withheld work does not sit blank until some UNRELATED
    /// input dirties the tree.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "no production caller yet -- see defer_first_frame's doc"
        )
    )]
    pub(crate) fn allow_first_frame(&self) {
        let clock = self.presentations.primary().clock();
        let was_deferred = clock.is_deferred();
        clock.lift();
        if was_deferred {
            crate::renderer_binding::redirty_pipeline_root(
                self.presentations
                    .primary()
                    .renderer()
                    .root_pipeline_owner(),
            );
        }
    }

    /// Records a frame request the platform itself paces (Wayland's
    /// per-surface frame callbacks; see `docs/adr/ADR-0044-driver-loop-hybrid.md`'s
    /// per-platform table for which backends genuinely deliver one)
    /// against the primary presentation's
    /// [`FrameClock`](flui_scheduler::FrameClock). See
    /// [`FrameClock::record_compositor_tick`](flui_scheduler::FrameClock::record_compositor_tick)
    /// for what this feeds — pacing-feedback bookkeeping ONLY; this marks
    /// no demand of its own (see that method's own doc for why that was
    /// tried and reverted). This remains primary-addressed because the
    /// canonical backend frame callback is not presentation-addressed yet;
    /// a UI runtime may already hold N resident presentations, but secondary
    ///
    /// Only the desktop runner's frame callback calls it: Android, iOS and
    /// the web runner keep the wake-channel driver (ADR-0044's per-platform
    /// table).
    pub fn record_compositor_tick(&self, now: web_time::Instant) {
        self.presentations
            .primary()
            .clock()
            .record_compositor_tick(now);
    }

    /// Turn the primary presentation's performance overlay on or off.
    pub fn set_performance_overlay(&self, enabled: bool) {
        self.presentations
            .primary()
            .set_performance_overlay(enabled);
    }

    /// Draw `overlays` over the primary presentation's frames (ADR-0459 §4).
    ///
    /// The raster side draws them, not the scene: the host hands them to the
    /// window's slot before its next frame, which a change asks for here, so
    /// an idle window shows a set overlay and loses a cleared one.
    pub fn set_debug_overlays(&self, overlays: flui_foundation::DebugOverlays) {
        let primary = self.presentations.primary();
        if primary.debug_overlays() != overlays {
            primary.set_debug_overlays(overlays);
            self.request_redraw_for(primary);
        }
    }

    /// The overlays drawn over the primary presentation's frames.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn debug_overlays(&self) -> flui_foundation::DebugOverlays {
        self.presentations.primary().debug_overlays()
    }

    /// The primary presentation's haptics handle, as its widgets acquire it
    /// through `LifecycleContext::haptics` outside any `HapticsMode`.
    ///
    /// An accepted host observation that system haptics are off suppresses
    /// both tiers; an unobserved setting plays them (ADR-0212 §1).
    #[cfg(test)]
    #[must_use]
    pub(crate) fn haptics(&self) -> flui_interaction::haptics::HapticsHandle {
        self.presentations.primary().haptics().handle()
    }

    /// Store presentation `id`'s device pixel ratio in its pipeline owner,
    /// whose store its pipeline cell and its animation registry read
    /// (ADR-0415 §3), and re-project its input regions. The native resize
    /// batch calls it in the step that resizes the surface, before publishing
    /// size, scale and appearance together, so a resize that panics leaves the
    /// old ratio. `false` when no such presentation is hosted. Internal so
    /// external hosts cannot leave the inherited ratio behind the renderer.
    pub(crate) fn set_presentation_device_pixel_ratio(
        &self,
        id: PresentationId,
        device_pixel_ratio: flui_foundation::geometry::DevicePixelRatio,
    ) -> bool {
        let Some(presentation) = self.presentations.get(id) else {
            return false;
        };
        presentation.set_device_pixel_ratio(device_pixel_ratio);
        // The logical regions are unchanged, but their device pixels are not; a scale
        // change need not composite a frame, so the backend re-projects them now
        // (ADR-0217 §5).
        presentation.republish_input_regions();
        true
    }

    /// Check if there is pending work in ANY presentation this UI runtime hosts:
    /// its [tree work](Self::has_pending_tree_work), its
    /// [input work](Self::has_pending_input_work) or its
    /// [due work](Self::has_pending_due_work).
    /// The runner's frame gate keeps itself open on it. A UI runtime can host
    /// several presentations (`assemble_presentation`), though the runners
    /// give each window a runtime of its own, so the union stays
    /// presentation-wide rather than assuming the primary is the UI runtime's
    /// only source of pending work.
    /// This observation applies no invalidation, queries no deadline extension
    /// and invokes no observer or diagnostics. Queued requests, including ones
    /// whose attachment later retired, contribute until the next owner turn.
    pub fn has_pending_work(&self) -> bool {
        // Input work before due work: a gesture deadline that comes due
        // between the two reads is then counted at least once.
        self.has_pending_tree_work() || self.has_pending_input_work() || self.has_pending_due_work()
    }

    /// Whether a presentation's tree waits for a frame: a pending build, a
    /// dirty render node, a completion the next frame takes, a texture
    /// update the held version owes a publication for (ADR-0304 §8), which a
    /// frame fed while the previous one rendered leaves after the redraw mark
    /// was cleared, or a window that lost what it showed and was given no
    /// frame since. A presentation waiting out a dropped frame's backoff, one
    /// whose sink holds as many frames as it may, one whose device rebuild
    /// was given up and one that cannot be seen have none: the backoff's
    /// deadline is [due work](Self::has_pending_due_work), the frame an unseen
    /// window owes its surface comes through its window's served request
    /// ([`Self::owed_frame_served`]), a settlement or a new rebuild asks for
    /// the frame, and a window seen again asks for its own.
    /// A frame that showed nothing and left tree work behind is what a runner
    /// paces (ADR-0353 decision 4).
    pub fn has_pending_tree_work(&self) -> bool {
        self.presentations.iter().any(Self::owes_frame)
    }

    /// Whether presentation `id` still has the work a frame run again for its text sizes is for:
    /// another frame may have drawn it since.
    pub(crate) fn presentation_owes_frame(&self, id: PresentationId) -> bool {
        self.presentations.get(id).is_some_and(|presentation| {
            super::text_preparation::holds_layout(presentation) || Self::owes_frame(presentation)
        })
    }

    fn owes_frame(presentation: &PresentationState) -> bool {
        !presentation.closing_requested.get()
            && !presentation.clock().is_hidden()
            && presentation.failure_retry_at().is_none()
            && !presentation.frames_in_flight().is_saturated()
            && !presentation.device_abandoned()
            && (presentation.has_pending_work_snapshot()
                || presentation.has_eligible_completion()
                || presentation.owes_publication())
    }

    /// Whether a presentation carries input its frames continue: pointer
    /// motion to resample, a released pointer capture waiting for
    /// `Cancel(CaptureLost)`, a committed presentation whose hover unfroze and
    /// owes a refresh, or a gesture deadline (a long press, a double tap's
    /// window) still armed and not yet come. Each frame serves it, but none is
    /// owed before the display's next period (ADR-0353 decision 4).
    pub fn has_pending_input_work(&self) -> bool {
        self.presentations
            .iter()
            .filter(|presentation| !presentation.closing_requested.get())
            .any(|presentation| {
                presentation.gestures().has_pending_motion()
                    || (presentation.frame_commit_state()
                        == crate::epoch::FrameCommitState::Committed
                        && presentation.gestures().has_pending_hover_refresh())
                    || (flui_interaction::__runtime::has_pending_deadlines_snapshot(
                        presentation.gestures(),
                    ) && !Self::gesture_deadline_due(presentation))
            })
    }

    /// Whether work is due now, at an instant of its own: any deadline a turn
    /// serves that has come (`visit_turn_deadlines`, part of the enumeration
    /// [`next_wake`](Self::next_wake) reads, so a wake is never brought by such a
    /// deadline this answer leaves out), a haptic delivery, a dropped frame
    /// whose backoff is over (a seen window's), or a frame-rate hold that ran
    /// out. A runner serves it on the wake its deadline brings, never behind a
    /// pacing deferral (ADR-0353 decision 4). The frame a covered window owes
    /// its surface is none of it: only its own window's served request makes it
    /// due ([`Self::owed_frame_served`], ADR-0389).
    pub fn has_pending_due_work(&self) -> bool {
        let now = flui_foundation::MonotonicClock::now(&self.clock);
        let mut due = false;
        self.visit_turn_deadlines(&mut |_, at| due = due || now >= at);
        due || self
            .presentations
            .iter()
            .filter(|presentation| !presentation.closing_requested.get())
            .any(|presentation| {
                // A sink at its in-flight limit or a given-up device asks for
                // no frame until a settlement or a new rebuild does, and an
                // unseen window retries its dropped frame once it is seen.
                let retry_due = !presentation.frames_in_flight().is_saturated()
                    && !presentation.device_abandoned()
                    && !presentation.clock().is_hidden()
                    && presentation
                        .failure_retry_at()
                        .is_some_and(|at| presentation.clock().now() >= at);
                retry_due
                    || presentation.haptics().has_pending_delivery()
                    || presentation
                        .frame_rate_hold()
                        .is_some_and(|due| presentation.clock().now() >= due)
            })
    }

    /// Whether a wake of this runtime runs a frame rather than a background
    /// turn ([`Self::pump_background`](crate::ui_runtime::UiRuntime::pump_background)):
    /// frames are enabled (some window is seen) and the window system gives the
    /// ones it asks for ([`Self::owner_turn_due`]), or a frame of a covered
    /// window's own window serves the frame it owes its surface
    /// ([`Self::owed_frame_served`]), which runs while no window is seen.
    /// Every runner's wake gate and the headless host ask this, not the
    /// scheduler, so none can leave the owed frame out.
    #[must_use]
    pub fn runs_frames(&self) -> bool {
        self.scheduler.frames_run() || self.owed_frame_served()
    }

    /// Whether the window system withholds the frames of windows that may be
    /// seen, so the owner's turns serve the runtime meanwhile (ADR-0507 §1).
    fn frames_withheld(&self) -> bool {
        self.scheduler.frames_enabled() && !self.scheduler.frames_run()
    }

    /// When a window of this runtime is to be asked for a frame, for the
    /// earliest deadline a frame serves. While the frames asked for do not
    /// come, that is a deadline only a frame serves (a frame to try again
    /// among them), named once after it has passed: the rest are the owner's
    /// turn's ([`Self::owner_turn_due`]).
    #[must_use]
    pub fn frame_due(&self) -> Option<web_time::Instant> {
        if self.runs_frames() {
            return self.next_wake();
        }
        if !self.frames_withheld() {
            return None;
        }
        let now = flui_foundation::MonotonicClock::now(&self.clock);
        self.frame_wait.to_ask_at(now, |visit| {
            self.visit_frame_deadlines(&mut |_, at| visit(at));
        })
    }

    /// When a window of this runtime is to be asked for a frame that serves
    /// `at`, a deadline of the host's own (the surface a window is owed), by
    /// the rule of [`Self::frame_due`]: never while the frames are off, and
    /// once after it has passed while none comes.
    #[must_use]
    pub fn frame_due_for(&self, at: web_time::Instant) -> Option<web_time::Instant> {
        if self.frames_withheld() {
            let now = flui_foundation::MonotonicClock::now(&self.clock);
            return self.frame_wait.to_ask_at(now, |visit| visit(at));
        }
        self.scheduler.frames_enabled().then_some(at)
    }

    /// When a turn of the owner that carries no frame is to serve this runtime
    /// (ADR-0507 §1), if nothing else does first.
    ///
    /// Without frames that is its earliest deadline: what is ready already
    /// asked for a turn as it was queued. With them the frame comes first, and
    /// the turn is due once something has waited for it a tenth of a second:
    /// a deadline, work that is ready, or the frame itself, asked for and not
    /// given. Work queued meanwhile asks for nothing, since the frame is asked
    /// for already, so the wait has to begin with the frame's own.
    #[must_use]
    pub fn owner_turn_due(&self) -> Option<web_time::Instant> {
        if !self.scheduler.frames_enabled() {
            return self.next_wake();
        }
        let due = self.next_turn_deadline();
        if self.frames_withheld() {
            // What is ready asked for a turn as it was queued.
            return due;
        }
        let ready =
            self.has_ready_work() || self.needs_redraw() || self.scheduler.is_frame_scheduled();
        let now = flui_foundation::MonotonicClock::now(&self.clock);
        self.frame_wait.over_at(now, due, ready)
    }

    /// The earliest deadline a turn without a frame serves.
    fn next_turn_deadline(&self) -> Option<web_time::Instant> {
        let mut earliest = self.next_agent_deadline();
        self.visit_turn_deadlines(&mut |_, at| keep_earlier(&mut earliest, at));
        earliest
    }

    /// The owner takes a turn that carries no frame: whether it serves this
    /// runtime. It serves one that runs no frames, and from
    /// [`Self::owner_turn_due`] on one whose frames do not come, until a window
    /// of it is given a frame again.
    pub(crate) fn served_by_owner_turn(&self) -> bool {
        if self.scheduler.frames_run()
            && let Some(due) = self.owner_turn_due()
            && due <= flui_foundation::MonotonicClock::now(&self.clock)
        {
            self.scheduler.withhold_frames();
        }
        !self.runs_frames()
    }

    /// Whether a woken task or a queued command waits for the next turn, a
    /// frame or not.
    fn has_ready_work(&self) -> bool {
        self.owner_frame.ready_task_count() != 0 || self.has_queued_work()
    }

    /// Whether a frame its own window delivered serves the frame a covered
    /// window owes its surface, and no attempt has taken it yet (ADR-0389):
    /// the window's timed request came due and the host served it, so the
    /// frame is due work of this wake, which a runner's dirty gate counts. It
    /// is never due otherwise: neither the frames of other windows nor the
    /// passing of its instant make it so, and the attempt takes the serve
    /// whatever comes of it, so a held frame keeps no loop turning.
    #[must_use]
    pub fn owed_frame_served(&self) -> bool {
        self.presentations
            .iter()
            .any(crate::presentation::PresentationState::serves_owed_frame)
    }

    /// What each presentation's window is to be asked for the frame a covered
    /// window owes its surface, where that changed since the window was last
    /// asked: a frame at the instant it comes due, or the withdrawal of the
    /// instant asked before, once nothing is owed (uncovered, drawn with
    /// nothing left, refused, held by a full sink, closing). The host serves
    /// each for its window alone (ADR-0389).
    ///
    /// Each request asks a window only when delivered, which runs the host's
    /// code: a host takes these at the end of every owner work item, with no
    /// borrow of the runtime held, and delivers them. An instant a window was
    /// asked for is not asked again, so the frames of other windows never
    /// deliver it twice; a delivery that panicked is offered again by the next
    /// call.
    #[must_use]
    pub fn owed_frame_requests(&self) -> Vec<super::OwedFrameRequest> {
        let epoch = flui_foundation::MonotonicClock::epoch(&self.clock);
        let session = self.session.get();
        self.presentations
            .iter()
            .filter_map(|presentation| {
                if presentation.clock().is_hidden() {
                    presentation.follow_sight(session, presentation.clock().now());
                }
                presentation.owed_frame_request(epoch)
            })
            .collect::<Vec<_>>()
    }

    /// Whether `presentation`'s earliest armed gesture deadline (a long
    /// press, a double tap's window) has come.
    fn gesture_deadline_due(presentation: &crate::presentation::PresentationState) -> bool {
        flui_interaction::__runtime::next_deadline_snapshot(presentation.gestures())
            .and_then(|deadline| {
                flui_interaction::__runtime::wake_instant(presentation.gestures(), deadline)
            })
            .is_some_and(|at| presentation.clock().now() >= at)
    }

    /// Fold what every presentation wants of its display's refresh rate at the
    /// end of an owner work item and return the demand each now holds. The
    /// demand is read live: the clock's animation bit is cleared by every
    /// produced frame, so it cannot say whether an animation still runs. A
    /// hidden or closing presentation is released at once.
    pub(crate) fn frame_rate_demands(
        &self,
    ) -> smallvec::SmallVec<[(PresentationId, crate::frame_rate_demand::FrameRateDemand); 2]> {
        let frames_enabled = self.scheduler.frames_enabled();
        self.presentations
            .iter()
            .map(|presentation| {
                let wanted = !presentation.closing_requested.get()
                    && presentation.wants_high_frame_rate(frames_enabled);
                let mut governor = presentation.frame_rate.get();
                governor.observe(wanted, presentation.is_shown(), presentation.clock().now());
                presentation.frame_rate.set(governor);
                (presentation.id(), governor.decided())
            })
            .collect()
    }

    /// The earliest wall-clock instant ANY presentation this UI runtime hosts
    /// needs the platform loop to wake at, if any — the min over every
    /// presentation's own armed gesture-arena
    /// deadline observation (e.g. a long-press hold or a double-tap give-up)
    /// and every dropped frame's retry deadline but that of a presentation at
    /// its in-flight limit, which its settlement wakes (ADR-0305 §5; see
    /// [`FAILURE_RETRY_CAP`](crate::frame_failure::FAILURE_RETRY_CAP)), and the
    /// earliest deadline an owner-local task sleeps until.
    /// This getter runs no extension query or diagnostics and is safe while
    /// the host holds its registry borrow. It is INDEPENDENT of every
    /// presentation's `FrameClock` state: a gated presentation's pending
    /// input-correctness deadline (per this issue's own rule — arena
    /// deadlines are input correctness, not frame production) still needs
    /// the loop to wake and re-drive a pump so `tick_deadlines` can resolve
    /// it, even though that pump will render nothing for the gated
    /// presentation itself.
    ///
    /// A wait an agent parked (`wait.until`) counts through its deadline, so a window
    /// that draws nothing still times it out.
    /// So does an act an agent holds (a gesture waiting for its target).
    ///
    /// A presentation's in-flight floor counts only where the host owes it
    /// ([`RuntimeHostServices::with_floor_owed`](super::RuntimeHostServices::with_floor_owed)),
    /// the rule the runtime's half of what keeps the application from being idle reads too.
    #[must_use]
    pub fn next_wake(&self) -> Option<web_time::Instant> {
        let mut earliest = self.next_agent_deadline();
        self.visit_armed_deadlines(&mut |_, at| keep_earlier(&mut earliest, at));
        earliest
    }

    /// Whether the host owes the in-flight floor of the presentation at `address`: what it said
    /// at construction ([`RuntimeHostServices::with_floor_owed`](super::RuntimeHostServices::with_floor_owed)),
    /// every floor where it said nothing. The floor guards a settlement whose wake may be lost
    /// (ADR-0305 §5); a host whose raster side has settled every frame it holds of a window, and
    /// asked that window for the frame that drains them, owes the window that frame instead,
    /// which the window's own host delivers once it can take one.
    pub(super) fn owes_floor(&self, address: PresentationAddress) -> bool {
        self.floor_owed
            .as_ref()
            .is_none_or(|floor_owed| floor_owed(address))
    }

    /// The earliest deadline the development agent's owner side wakes for: a wait it parked or an
    /// act it holds, on a window that is not closing. Neither keeps the application from being
    /// idle, so [`Self::unsettled`] lists it as a wake alone.
    pub(super) fn next_agent_deadline(&self) -> Option<web_time::Instant> {
        let agent = self.agent_side.get()?;
        [
            agent.next_wait_deadline(self),
            agent.next_act_deadline(self),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Every deadline the runtime wakes for, each with the presentation it belongs to (`None`
    /// for the runtime's own), the in-flight floor of a presentation only where the host owes it
    /// ([`Self::owes_floor`]). The one enumeration of them: [`Self::next_wake`] and the runtime's
    /// half of what keeps it from being idle ([`Self::unsettled`]) both read it, so the two
    /// cannot disagree. The agent's deadlines ([`Self::next_agent_deadline`]) are not here.
    pub(super) fn visit_armed_deadlines(
        &self,
        visit: &mut dyn FnMut(Option<PresentationId>, web_time::Instant),
    ) {
        self.visit_turn_deadlines(visit);
        self.visit_frame_deadlines(visit);
    }

    /// The deadlines a frame alone serves: a turn of the owner that carries none leaves them as
    /// they are.
    fn visit_frame_deadlines(
        &self,
        visit: &mut dyn FnMut(Option<PresentationId>, web_time::Instant),
    ) {
        let ui_runtime_id = self.id();
        for presentation in self
            .presentations
            .iter()
            .filter(|presentation| !presentation.closing_requested.get())
        {
            let deadlines = [
                presentation.frame_rate_hold(),
                // The frame an unseen window owes its surface is not here: the
                // presentation asks its own window for it (`owed_frame_requests`,
                // ADR-0389).
                presentation.retry_served_at(),
                presentation.in_flight_floor().filter(|_| {
                    self.owes_floor(PresentationAddress {
                        ui_runtime_id,
                        presentation_id: presentation.id(),
                    })
                }),
            ];
            for at in deadlines.into_iter().flatten() {
                visit(Some(presentation.id()), at);
            }
        }
    }

    /// The deadlines every turn of the owner serves, a frame or not.
    fn visit_turn_deadlines(
        &self,
        visit: &mut dyn FnMut(Option<PresentationId>, web_time::Instant),
    ) {
        for presentation in self
            .presentations
            .iter()
            .filter(|presentation| !presentation.closing_requested.get())
        {
            let deadlines = [
                flui_interaction::__runtime::next_deadline_snapshot(presentation.gestures())
                    .and_then(|deadline| {
                        flui_interaction::__runtime::wake_instant(presentation.gestures(), deadline)
                    }),
                presentation.gesture_geometry.borrow().next_wake(),
                super::text_preparation::next_wake(presentation),
                presentation.haptics().next_wake(),
            ];
            for at in deadlines.into_iter().flatten() {
                visit(Some(presentation.id()), at);
            }
        }
        // A deadline a task sleeps until (`TimerHandle`).
        if let Some(at) = self.owner_frame.next_deadline() {
            visit(None, at);
        }
        if let Some(deadline) = self.drag.next_deadline()
            && let Some(at) = self.instant_of(deadline)
        {
            // A drag's spring-loading deadline is an event time; wakes are instants.
            // Unrepresentable future deadlines are omitted rather than clamping to `epoch`.
            visit(None, at);
        }
    }

    /// The earliest instant a presentation that dropped a frame tries it
    /// again: until then every frame it asks for waits, so a host that would
    /// run a frame at once sleeps until this instant instead. `None` when no
    /// dropped frame is waiting.
    #[must_use]
    pub fn failure_retry_deadline(&self) -> Option<web_time::Instant> {
        self.presentations
            .iter()
            .filter(|presentation| !presentation.closing_requested.get())
            .filter_map(PresentationState::failure_retry_at)
            .min()
    }
}

#[cfg(test)]
impl UiRuntime {
    /// Bring every presentation's dropped-frame retry deadline to now, as a
    /// host woken at that deadline finds it, for tests on a platform clock
    /// that cannot be advanced. Returns whether any presentation was waiting.
    pub(crate) fn wait_out_failure_retry_for_test(&self) -> bool {
        let mut waited = false;
        for presentation in self.presentations.iter() {
            if presentation.failure_retry_at().is_some() {
                presentation.arm_failure_retry(presentation.clock().now());
                waited = true;
            }
        }
        waited
    }

    /// Read and clear presentation `id`'s redraw bit, for tests of addressed
    /// redraw routing; `None` when this UI runtime does not host `id`.
    pub(crate) fn take_redraw_pending_for_test(&self, id: PresentationId) -> Option<bool> {
        self.presentations
            .get(id)
            .map(PresentationState::take_redraw_pending)
    }
}

/// The earlier of the instant `kept` and `at`, in `kept`.
fn keep_earlier(kept: &mut Option<web_time::Instant>, at: web_time::Instant) {
    *kept = Some(kept.map_or(at, |known| known.min(at)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use flui_platform::HapticFeedback;
    use flui_platform::haptics::{HapticOutcome, HapticRequest, HapticTiming};

    #[test]
    fn has_pending_due_work_ignores_closing_presentations_with_pending_haptics() {
        let ui_runtime = UiRuntime::for_test();
        let handle = ui_runtime.haptics();
        let _obs = handle.observe(|_, _| {});
        let outcome = handle.perform(
            HapticFeedback::LightImpact,
            HapticRequest::new(HapticTiming::FramePresented),
        );
        assert!(matches!(outcome, HapticOutcome::Queued(_)));
        let presentation = ui_runtime.presentations.primary();
        let cut = presentation.haptics().frame_cut();
        presentation.haptics().frame_presented(cut);
        assert!(
            presentation.haptics().has_pending_delivery(),
            "setup: outcome waits in mailbox for observer"
        );
        ui_runtime.redraw_primary_scene();
        assert!(
            ui_runtime.has_pending_due_work(),
            "while open, pending haptic delivery is due work"
        );
        assert!(
            ui_runtime.has_pending_tree_work(),
            "while open, redraw_primary_scene arms pending tree work"
        );
        assert!(
            presentation.has_frame_work_for_next_frame(),
            "while open, redraw_primary_scene arms frame work for the next frame"
        );

        presentation.closing_requested.set(true);
        assert!(
            !ui_runtime.has_pending_due_work(),
            "closing presentations are skipped by sampling and must not report due work"
        );
        assert!(
            !ui_runtime.has_pending_tree_work(),
            "closing presentations must not report pending tree work"
        );
        assert!(
            !ui_runtime.has_pending_input_work(),
            "closing presentations must not report pending input work"
        );
        assert!(
            !presentation.has_frame_work_for_next_frame(),
            "closing presentations must not report frame work for the next frame"
        );
    }

    #[test]
    fn has_pending_input_work_and_unsettled_motion_ignore_closing_presentations() {
        use flui_foundation::geometry::Point;
        use flui_interaction::events::{
            PointerButton, PointerButtons, PointerEvent, PointerKind, PointerMove, PointerPosition,
            PointerPress, PointerSample, PointerSource,
        };
        use flui_interaction::ids::InputSurface;
        use flui_interaction::pointer::HitTestResult;

        let ui_runtime = UiRuntime::for_test();
        let presentation = ui_runtime.presentations.primary();
        let info = PointerSource::new(
            flui_interaction::ids::PointerId::try_from(1).expect("pointer"),
            PointerKind::Touch,
        );
        let buttons = PointerButtons::NONE.with(PointerButton::PRIMARY);
        let down = PointerEvent::Down(PointerPress::new(
            info,
            PointerButton::PRIMARY,
            buttons,
            PointerSample::new(
                flui_platform::EventTime::from_nanos(1_000_000),
                PointerPosition::try_new(Point::new(10.0, 10.0)).expect("position"),
            ),
        ));
        let moved = PointerEvent::Move(PointerMove::new(
            info,
            buttons,
            PointerSample::new(
                flui_platform::EventTime::from_nanos(2_000_000),
                PointerPosition::try_new(Point::new(20.0, 20.0)).expect("position"),
            ),
        ));
        let _ = presentation
            .gestures()
            .dispatch_pointer_on(InputSurface::Window, &down, |_| HitTestResult::new());
        let _ = presentation
            .gestures()
            .dispatch_pointer_on(InputSurface::Window, &moved, |_| HitTestResult::new());

        assert!(
            presentation.gestures().has_pending_motion(),
            "setup: queued Move arms pending pointer motion"
        );
        assert!(
            !ui_runtime.has_pending_due_work(),
            "setup: no due work, isolating the input/motion predicates"
        );
        assert!(
            !ui_runtime.has_pending_tree_work(),
            "setup: no tree work, isolating the input/motion predicates"
        );
        assert!(
            ui_runtime.has_pending_input_work(),
            "while open, queued motion must report pending input work"
        );

        let now = flui_foundation::MonotonicClock::now(&ui_runtime.clock);
        let mut before = crate::settledness::Unsettled::new(now);
        ui_runtime.unsettled(&mut before);
        assert!(
            before
                .causes()
                .any(|c| c.reason == flui_protocol::wait::UnsettledReason::PendingWork),
            "while open, queued motion must list PendingWork in unsettled"
        );

        presentation.closing_requested.set(true);
        assert!(
            !ui_runtime.has_pending_input_work(),
            "closing presentations must not report pending input work"
        );
        let mut after = crate::settledness::Unsettled::new(now);
        ui_runtime.unsettled(&mut after);
        assert!(
            after.is_empty(),
            "closing presentations must not list motion in unsettled: {after:?}"
        );
    }

    #[test]
    fn pointer_capture_release_schedules_frame_and_reports_pending_input_work() {
        use std::cell::{Cell, RefCell};
        use std::rc::Rc;

        use flui_foundation::geometry::Point;
        use flui_interaction::events::{
            PointerButton, PointerButtons, PointerEvent, PointerKind, PointerPosition,
            PointerPress, PointerSample, PointerSource,
        };
        use flui_interaction::ids::InputSurface;
        use flui_interaction::pointer::{HitTestEntry, HitTestResult, PointerCapture};

        let mut ui_runtime = UiRuntime::for_test();
        ui_runtime
            .attach_root_widget(&flui_widgets::SizedBox::square(100.0))
            .expect("attach root");
        let mut sink = crate::testing::ScriptedSink::always_presents();
        let now = flui_foundation::MonotonicClock::now(&ui_runtime.clock);
        let _ = ui_runtime.pump(&mut crate::pump::SampledClock(now), &mut sink);
        assert!(!ui_runtime.needs_redraw(), "setup: quiesced frame");
        assert!(!ui_runtime.has_pending_work(), "setup: no pending work");

        let capture: Rc<RefCell<Option<PointerCapture>>> = Rc::new(RefCell::new(None));
        let cancelled = Rc::new(Cell::new(0_usize));
        let capture_cb = Rc::clone(&capture);
        let cancelled_cb = Rc::clone(&cancelled);
        let target = ui_runtime.enter(|ui_runtime| {
            ui_runtime
                .interaction_lane
                .dispatch_handle()
                .register_pointer(move |dispatch| match dispatch.global {
                    PointerEvent::Down(_) => {
                        *capture_cb.borrow_mut() =
                            Some(dispatch.capture().expect("down captures pointer"));
                    }
                    PointerEvent::Cancel(_) => {
                        cancelled_cb.set(cancelled_cb.get() + 1);
                    }
                    _ => {}
                })
                .expect("register handler")
        });

        let info = PointerSource::new(
            flui_interaction::ids::PointerId::try_from(1).expect("pointer"),
            PointerKind::Mouse,
        );
        let buttons = PointerButtons::NONE.with(PointerButton::PRIMARY);
        let down = PointerEvent::Down(PointerPress::new(
            info,
            PointerButton::PRIMARY,
            buttons,
            PointerSample::new(
                flui_platform::EventTime::from_nanos(1_000_000),
                PointerPosition::try_new(Point::new(10.0, 10.0)).expect("position"),
            ),
        ));
        ui_runtime.enter(|ui_runtime| {
            let _ = ui_runtime
                .presentations
                .primary()
                .gestures()
                .dispatch_pointer_on(InputSurface::Window, &down, |_| {
                    let mut result = HitTestResult::new();
                    result.add(
                        HitTestEntry::new(flui_foundation::RenderId::new(1))
                            .pointer_target(target.clone()),
                    );
                    result
                });
        });
        assert!(capture.borrow().is_some(), "setup: capture claimed");
        assert!(!ui_runtime.needs_redraw(), "setup: still window");
        assert!(
            !ui_runtime.has_pending_input_work(),
            "setup: no pending input before release"
        );

        // Releasing PointerCapture must arm the scheduler and report pending input work so
        // runners do not return WakeAction::Skip on a still window.
        drop(capture.borrow_mut().take());
        assert!(
            ui_runtime.needs_redraw(),
            "PointerCapture release must schedule a frame on the runtime scheduler"
        );
        assert!(
            ui_runtime.has_pending_input_work(),
            "PointerCapture release must report pending input work"
        );
        assert!(
            ui_runtime.has_pending_work(),
            "PointerCapture release must report pending work"
        );

        let now = flui_foundation::MonotonicClock::now(&ui_runtime.clock);
        let _ = ui_runtime.pump(&mut crate::pump::SampledClock(now), &mut sink);
        assert_eq!(
            cancelled.get(),
            1,
            "next frame must deliver Cancel(CaptureLost)"
        );
        assert!(
            !ui_runtime.has_pending_input_work(),
            "pending input work clears after capture loss is delivered"
        );
    }

    #[test]
    fn hover_unfreeze_schedules_frame_and_reports_pending_input_work() {
        use std::rc::Rc;

        use flui_foundation::geometry::Point;
        use flui_interaction::events::{
            PointerButton, PointerButtons, PointerEvent, PointerKind, PointerMove, PointerPosition,
            PointerPress, PointerRelease, PointerSample, PointerSource,
        };
        use flui_interaction::gesture::{DragAxis, DragGestureRecognizer, GestureRecognizer as _};
        use flui_interaction::ids::InputSurface;
        use flui_interaction::pointer::{HitTestEntry, HitTestResult};

        let mut ui_runtime = UiRuntime::for_test();
        ui_runtime
            .attach_root_widget(&flui_widgets::SizedBox::square(100.0))
            .expect("attach root");
        let mut sink = crate::testing::ScriptedSink::always_presents();
        ui_runtime.enter(|ui_runtime| {
            assert!(ui_runtime.render_frame(&mut sink));
        });

        let drag = DragGestureRecognizer::builder(
            ui_runtime
                .presentations
                .primary()
                .gestures()
                .arena()
                .clone(),
            DragAxis::Horizontal,
        )
        .build();
        let drag_cb = Rc::clone(&drag);
        let target = ui_runtime.enter(|ui_runtime| {
            ui_runtime
                .interaction_lane
                .dispatch_handle()
                .register_pointer(move |dispatch| match dispatch.global {
                    PointerEvent::Down(_) => drag_cb.add_pointer(dispatch),
                    _ => drag_cb.handle_event(dispatch),
                })
                .expect("register drag handler")
        });
        let mut path = HitTestResult::new();
        path.add(HitTestEntry::new(flui_foundation::RenderId::new(1)).pointer_target(target));

        let pointer_id = flui_interaction::ids::PointerId::try_from(2).expect("pointer");
        let info = PointerSource::new(pointer_id, PointerKind::Mouse);
        let buttons = PointerButtons::NONE.with(PointerButton::PRIMARY);
        let down = PointerEvent::Down(PointerPress::new(
            info,
            PointerButton::PRIMARY,
            buttons,
            PointerSample::new(
                flui_platform::EventTime::from_nanos(1_000_000),
                PointerPosition::try_new(Point::new(10.0, 10.0)).expect("position"),
            ),
        ));
        let moved = PointerEvent::Move(PointerMove::new(
            info,
            buttons,
            PointerSample::new(
                flui_platform::EventTime::from_nanos(2_000_000),
                PointerPosition::try_new(Point::new(60.0, 10.0)).expect("position"),
            ),
        ));
        ui_runtime.enter(|ui_runtime| {
            let gestures = ui_runtime.presentations.primary().gestures();
            let _ = gestures.dispatch_pointer_on(InputSurface::Window, &down, |_| path.clone());
            let _ = gestures.dispatch_pointer_on(InputSurface::Window, &moved, |_| path.clone());
            gestures.flush_pending_moves();
            assert!(
                gestures.is_hover_frozen(),
                "setup: hover is frozen by pan drag"
            );
        });
        let now = flui_foundation::MonotonicClock::now(&ui_runtime.clock);
        let _ = ui_runtime.pump(&mut crate::pump::SampledClock(now), &mut sink);
        assert!(!ui_runtime.needs_redraw(), "setup: still window");
        assert!(
            !ui_runtime.has_pending_input_work(),
            "setup: no pending input while frozen"
        );

        let up = PointerEvent::Up(PointerRelease::new(
            info,
            PointerButton::PRIMARY,
            PointerButtons::NONE,
            PointerSample::new(
                flui_platform::EventTime::from_nanos(3_000_000),
                PointerPosition::try_new(Point::new(60.0, 10.0)).expect("position"),
            ),
        ));
        ui_runtime.enter(|ui_runtime| {
            let gestures = ui_runtime.presentations.primary().gestures();
            let _ = gestures.dispatch_pointer_on(InputSurface::Window, &up, |_| path.clone());
            assert!(!gestures.is_hover_frozen(), "setup: hover unfroze on Up");
        });
        assert!(
            ui_runtime.needs_redraw(),
            "hover unfreeze must schedule a frame on the runtime scheduler"
        );
        assert!(
            ui_runtime.has_pending_input_work(),
            "hover unfreeze must report pending input work until refreshed"
        );

        let _ = ui_runtime.pump(
            &mut crate::pump::SampledClock(now + std::time::Duration::from_millis(16)),
            &mut sink,
        );
        assert!(
            !ui_runtime.has_pending_input_work(),
            "pending hover refresh clears once the frame refreshes hover"
        );
        assert!(
            !ui_runtime.needs_redraw(),
            "hover refresh frame must not leave an extra redraw pending"
        );
    }
}
