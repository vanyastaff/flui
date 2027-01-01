//! What a frame handed to a sink owes once it settles, and the settlement that pays it: a frame a
//! sink answers inline settles at once, a frame it queues settles later by its stamp
//! (ADR-0305 §4).

use std::rc::Rc;

use crate::overlay_style::OverlayStyles;
use flui_foundation::FrameEpoch;
use flui_foundation::panic::FirstPanic;
use flui_interaction::haptics::HapticCut;
use flui_layer::SceneVersionId;
use flui_platform::input::regions::InputRegion;
use flui_scheduler::{FramePhaseDurations, FrameTelemetryCut, Instant, PresentOutcome};

use super::{
    EpochDisposition, FrameCut, MAX_NOT_SHOWN_RETRIES, SettledFrame, StagedLayerRead, UiRuntime,
};
use crate::epoch::{FrameCommitState, TreeRevision};
use crate::frame_failure::FrameFailureKind;
use crate::presentation::PresentationState;
use crate::sink::{FrameSettlement, SettleOutcome, SubmitVerdict};

/// The most frames one presentation keeps pending. A record leaves when a settlement names it, a
/// later frame's settlement folds it, or the sink reports that a later frame replaced it in its
/// inbox ([`SubmitVerdict::QueuedReplacing`]), which folds it by its stamp (ADR-0305 §4). So a
/// sink's own depth bounds the ring: the engine's raster executor holds at most its depth of
/// frames rendering or settled and not yet delivered, and one in its inbox. A sink that answers
/// `Queued` past this bound broke that contract; the newest record, the frame it most likely
/// replaced, folds so the ring stays bounded.
pub(super) const MAX_PENDING_FRAMES: usize = 8;

/// How long the owner sleeps at most while a presentation has frames pending, so a settlement
/// whose wake was lost is drained within this interval instead of never (ADR-0305 §5).
pub(crate) const IN_FLIGHT_FLOOR: std::time::Duration = std::time::Duration::from_millis(50);

/// What a frame commits once its sink's verdict is known, captured when the frame is handed to
/// the sink, so a settlement that arrives later commits the frame it names and not the tree as it
/// is by then.
pub(crate) struct PendingFrame {
    /// The stamp the frame's settlement names.
    epoch: FrameEpoch,
    /// When the frame was handed to its sink, on its presentation's clock: what the in-flight
    /// floor counts from.
    submitted_at: Instant,
    /// What the frame's telemetry is recorded from.
    telemetry: SubmittedTelemetry,
    /// The scene version the sink was handed, acknowledged once it is shown.
    shown: SceneVersionId,
    /// The tree revision the frame was painted from.
    tree_revision: TreeRevision,
    /// The input regions of the frame, which the window gets once the frame is shown.
    input_regions: Rc<[InputRegion]>,
    /// How far the window's input and the application's code had come, for the agents that are told
    /// of the frame.
    cut: FrameCut,
    /// The layer reads parked for the frame's scene, read from it.
    layer_reads: Vec<StagedLayerRead>,
    /// The frame-aligned haptic requests the frame confirms.
    haptics: HapticCut,
    /// The system-bar style the frame's scene asks for, delivered once the frame is shown.
    overlay_styles: Option<OverlayStyles>,
    /// The frame was drawn while its window could not be seen: it is the frame the window owed
    /// its surface, which a refusal of this frame, and of no other, ends (ADR-0357).
    drawn_unseen: bool,
}

impl PendingFrame {
    /// The frame, given the stamp `epoch` the sink was handed it under.
    pub(super) fn stamped(mut self, epoch: FrameEpoch) -> Self {
        self.epoch = epoch;
        self.telemetry.epoch = epoch;
        self
    }

    /// When the frame was handed to its sink.
    pub(crate) fn submitted_at(&self) -> Instant {
        self.submitted_at
    }

    /// How many layer reads the frame holds.
    pub(crate) fn staged_layer_reads(&self) -> usize {
        self.layer_reads.len()
    }

    /// The layer reads the frame holds that were asked through `lease`, taken out of it.
    pub(crate) fn take_layer_reads_of(
        &mut self,
        lease: flui_view::__runtime::LeaseId,
    ) -> Vec<StagedLayerRead> {
        let (taken, kept) = std::mem::take(&mut self.layer_reads)
            .into_iter()
            .partition(|staged: &StagedLayerRead| staged.lease() == lease);
        self.layer_reads = kept;
        taken
    }

    /// The layer reads the frame holds, which still owe a reply.
    pub(crate) fn into_layer_reads(self) -> Vec<StagedLayerRead> {
        self.layer_reads
    }
}

/// What a frame's telemetry is recorded from, taken when the frame was handed to its sink: the
/// frame time of the pump that painted it, its segment's span and phases, and its cut of the
/// presentation's frame ids and input epochs.
#[derive(Debug, Clone, Copy)]
pub(super) struct SubmittedTelemetry {
    pub(super) epoch: FrameEpoch,
    pub(super) frame_time: Instant,
    pub(super) segment: Option<(Instant, Instant, FramePhaseDurations)>,
    pub(super) cut: FrameTelemetryCut,
}

/// What the retry a verdict arms needs the next frame to draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RetryDraw {
    /// The wake alone: whatever is dirty draws.
    Wake,
    /// The submit consumed the paint work: the tree repaints in full.
    Repaint,
    /// The surface withheld this version, which the next frame publishes again as it is,
    /// unless its target changed or a newer version was applied (ADR-0304 §7).
    Republish(SceneVersionId),
}

/// What a frame's verdict leaves for the rest of the frame's tail, and the first panic held on
/// the way.
pub(super) struct VerdictTail {
    pub(super) presented: bool,
    pub(super) retry_needed: bool,
    pub(super) retry_draw: RetryDraw,
    pub(super) replay_committed_input: bool,
    pub(super) overlay_styles: Option<OverlayStyles>,
    pub(super) held: FirstPanic,
}

impl VerdictTail {
    fn new(held: FirstPanic) -> Self {
        Self {
            presented: false,
            retry_needed: false,
            retry_draw: RetryDraw::Wake,
            replay_committed_input: false,
            overlay_styles: None,
            held,
        }
    }
}

impl UiRuntime {
    /// Captures what `producer`'s frame of `shown` owes once its verdict is known, before the
    /// frame is handed to its sink: the layer reads parked for the scene are read from it here.
    pub(super) fn capture_pending_frame(
        producer: &PresentationState,
        frame_time: Instant,
        scene: &flui_layer::SceneVersion,
    ) -> PendingFrame {
        let agent = producer.agent_side.get();
        let cut = agent.map_or_default(|agent| agent.frame_cut(producer));
        let layer_reads = agent.map_or_default(|agent| agent.stage_layer_reads(producer, scene));
        PendingFrame {
            epoch: FrameEpoch::ZERO,
            submitted_at: producer.clock().now(),
            telemetry: SubmittedTelemetry {
                epoch: FrameEpoch::ZERO,
                frame_time,
                segment: producer.take_last_segment_span(),
                cut: producer.clock().telemetry_cut(),
            },
            shown: scene.id(),
            tree_revision: producer.tree_revision(),
            input_regions: producer.staged_input_regions(),
            cut,
            layer_reads,
            haptics: producer.haptics().frame_cut(),
            overlay_styles: producer.overlay_style.take_staged(),
            drawn_unseen: producer.clock().is_hidden(),
        }
    }

    /// The sink never answered (it panicked, or a subscriber stopped the submit before it was
    /// reached): the layer reads the frame holds wait for the next scene.
    pub(super) fn abandon_pending_frame(producer: &PresentationState, frame: PendingFrame) {
        let reads = frame.layer_reads.len();
        if let Some(agent) = producer.agent_side.get() {
            agent.restore_layer_reads(producer, frame.layer_reads);
        }
        tracing::trace!(
            target: "flui.frame",
            epoch = frame.epoch.get(),
            reads,
            "a frame was abandoned before it was shown; its layer reads wait for the next scene"
        );
    }

    /// What a frame whose verdict commits it owes: the input held for its commit replays, where it
    /// waits for no later tree ([`PresentationState::held_input_is_due`]). A frame painted before a
    /// later one commits an older tree; when no pending frame was painted from the current tree
    /// (the later one was answered without a commit), the frame asks for a repaint so the current
    /// tree is shown, input held or not.
    fn owe_current_tree(
        producer: &PresentationState,
        shows_current_tree: bool,
        tail: &mut VerdictTail,
    ) {
        tail.replay_committed_input = true;
        if !shows_current_tree {
            let current = producer.tree_revision();
            let shown_by_later = producer
                .pending_frames
                .borrow()
                .iter()
                .any(|pending| pending.tree_revision >= current);
            if !shown_by_later && !producer.device_abandoned() {
                tail.retry_needed = true;
                tail.retry_draw = RetryDraw::Repaint;
            }
        }
    }

    /// The sink queued `frame`, under its stamp: its record waits for the settlement that names
    /// it. A frame queued in place of the frame stamped `replaces` folds that frame's record,
    /// found by its stamp, so the reads it holds wait for a later scene; a stamp no record has
    /// (an inline verdict or a failure folded it first) folds nothing. Into a presentation that
    /// still holds [`MAX_PENDING_FRAMES`], the sink broke its bound and the newest record folds.
    /// Returns the first panic of a fold, for the caller to resume after the frame's tail.
    pub(super) fn queue_pending_frame(
        producer: &PresentationState,
        frame: PendingFrame,
        replaces: Option<FrameEpoch>,
    ) -> FirstPanic {
        let (replaced, overflow) = {
            let mut pending = producer.pending_frames.borrow_mut();
            let replaced = replaces
                .and_then(|replaced| pending.iter().rposition(|record| record.epoch == replaced))
                .and_then(|index| pending.remove(index));
            let overflow = (pending.len() >= MAX_PENDING_FRAMES)
                .then(|| pending.pop_back())
                .flatten();
            pending.push_back(frame);
            (replaced, overflow)
        };
        // The reads wait again before a subscriber hears of it, and each step runs contained.
        let mut held = FirstPanic::new();
        if let Some(replaced) = replaced {
            held.contain(|| Self::abandon_pending_frame(producer, replaced));
        }
        if let Some(overflow) = overflow {
            let epoch = overflow.epoch.get();
            held.contain(|| Self::abandon_pending_frame(producer, overflow));
            held.contain(|| {
                tracing::error!(
                    target: "flui.frame",
                    epoch,
                    limit = MAX_PENDING_FRAMES,
                    "a presentation holds more frames pending than its sink keeps unsettled; \
                     the newest record folds"
                );
            });
        }
        held
    }

    /// Settles one frame a sink queued (ADR-0305 §4): the frame whose record `settlement`'s
    /// address and epoch name commits what it captured when it was submitted, by the same rules
    /// an inline verdict follows. The raster side settles a slot's frames in order, so frames of
    /// the same presentation queued before it and still pending get no settlement of their own,
    /// and their records fold into this one; an executor that dies settles a frame queued behind a
    /// render it still holds only after that render, so even then a later settlement never folds
    /// a frame the raster side may still show. A frame its host skipped
    /// ([`SubmitVerdict::Skipped`]) leaves alone, since one queued before it may still be drawn. A
    /// settlement no pending record matches (another
    /// runtime's, an earlier life's, one already settled or folded, or a queued verdict, which no
    /// settlement carries) is [`SettleOutcome::Stale`], traced and ignored.
    ///
    /// The host calls it on the owner thread, with no borrow of its own held: the settlement
    /// runs code the runtime does not own (layer read replies, the window's input regions, a
    /// haptic actuator, a `tracing` subscriber). The first panic of that code resumes after the
    /// settlement's own obligations (the retry, the hover refresh) have run.
    pub fn settle_frame(&mut self, settlement: FrameSettlement) -> SettleOutcome {
        self.enter(|ui_runtime| ui_runtime.settle_frame_entered(&settlement))
    }

    fn settle_frame_entered(&self, settlement: &FrameSettlement) -> SettleOutcome {
        let FrameSettlement {
            address,
            epoch,
            verdict,
            ref counters,
            fault,
        } = *settlement;
        let stale = |why: &'static str| {
            tracing::trace!(
                target: "flui.frame",
                epoch = epoch.get(),
                why,
                "stale frame settlement ignored"
            );
            SettleOutcome::Stale
        };
        if matches!(
            verdict,
            SubmitVerdict::Queued | SubmitVerdict::QueuedReplacing(_)
        ) {
            return stale("a settlement never carries a queued verdict");
        }
        if address.ui_runtime_id != self.id {
            return stale("another runtime's frame");
        }
        let Some(producer) = self.presentations.get(address.presentation_id) else {
            return stale("its presentation is gone");
        };
        let found = {
            let mut pending = producer.pending_frames.borrow_mut();
            pending
                .iter()
                .position(|frame| frame.epoch == epoch)
                .map(|index| {
                    // A skipped frame is never drawn, and one queued before it still may be: it
                    // leaves alone. Any other verdict comes from a side that settles in order.
                    let superseded = if verdict == SubmitVerdict::Skipped {
                        Vec::new()
                    } else {
                        pending.drain(..index).collect::<Vec<PendingFrame>>()
                    };
                    let frame = pending
                        .remove(index - superseded.len())
                        .expect("BUG: the matching record was just found");
                    (superseded, frame)
                })
        };
        let Some((superseded, frame)) = found else {
            return stale("no pending frame has its epoch");
        };
        // A superseded frame's scene never reaches the screen: what it read waits for the next.
        // Each runs contained, so a visual-update callback that panics while one of them asks for
        // a repaint still lets the settled frame commit; the first failure resumes after.
        let mut held = FirstPanic::new();
        for superseded in superseded {
            held.contain(|| Self::abandon_pending_frame(producer, superseded));
        }
        let tail =
            self.settle_pending_frame(producer, frame, verdict, counters.as_ref(), fault, held);
        // The settlement discharged the frame in flight, and no owner turn follows it: a wait
        // for its event is answered here, and one that reads settledness is too on a host that
        // composes no half of its own, behind the settlement's own tail and its failure.
        let mut first = FirstPanic::new();
        first.contain(|| self.finish_settlement(producer, tail));
        first.contain(|| self.answer_waits_after_settlement());
        first.resume();
        SettleOutcome::Applied
    }

    /// Answers the waits agents parked that what a settlement did lets hold.
    pub(super) fn answer_waits_after_settlement(&self) {
        let mut first = FirstPanic::new();
        if let Some(agent) = self.agent_side.get() {
            first.contain(|| agent.after_settlement(self));
        }
        first.contain(|| self.answer_settled_from_own_half());
        first.resume();
    }

    /// The tail of a frame settled after its pump: the retry its verdict arms, the hover refresh
    /// over the tree it committed, the input held for that commit, and the system bars' style.
    fn finish_settlement(&self, producer: &PresentationState, tail: VerdictTail) {
        let VerdictTail {
            retry_needed,
            retry_draw,
            replay_committed_input,
            overlay_styles,
            mut held,
            ..
        } = tail;
        if producer.frame_commit_state() == FrameCommitState::Committed {
            held.absorb(producer.follow_popups());
            if !producer.gestures().is_hover_frozen() {
                held.absorb(Self::refresh_hover_of(producer));
            }
        }
        held.contain(|| {
            if retry_needed {
                self.owe_retry_draw(producer, retry_draw);
                // An unseen presentation retries once it is seen, which wakes it.
                if !producer.clock().is_hidden() {
                    self.wake_frame();
                }
            } else if !producer.failure_backoff_holds(producer.clock().now())
                && !producer.device_abandoned()
                && !producer.frames_in_flight().is_saturated()
                && producer.has_frame_work()
            {
                // Work the in-flight gate kept while the sink held as many frames as it may:
                // this settlement freed a place, and nothing else wakes the loop for it
                // (ADR-0305 §5).
                self.wake_frame();
            }
        });
        // Held input replays once the retry is in place, before the first panic resumes: a panic
        // that came first does not strand the input the commit released. Whether the commit is the
        // one the input waits for is asked there.
        if replay_committed_input {
            held.contain(|| self.replay_committed_held_input(producer));
        }
        if let Some(styles) = overlay_styles {
            held.contain(|| {
                producer.with_window(|window| producer.overlay_style.deliver(window, styles));
            });
        }
        held.resume();
    }

    /// Applies `verdict` to `frame`, the frame `producer` handed its sink: the commit, the
    /// replies, the telemetry and the retry each verdict owes. `held` carries a panic held
    /// before the verdict was known (a subscriber that failed as the `submit` span closed); the
    /// first panic of the work after the commit joins it in the returned tail, for the caller to
    /// resume once the retry the verdict armed is in place.
    pub(super) fn settle_pending_frame(
        &self,
        producer: &PresentationState,
        frame: PendingFrame,
        render_verdict: SubmitVerdict,
        raster_counters: Option<&flui_foundation::RasterCounters>,
        gpu_fault: Option<flui_foundation::GpuFault>,
        mut held: FirstPanic,
    ) -> VerdictTail {
        let PendingFrame {
            epoch,
            submitted_at: _,
            telemetry,
            shown,
            tree_revision,
            input_regions,
            cut,
            layer_reads,
            haptics,
            overlay_styles,
            drawn_unseen,
        } = frame;
        // Input held for a commit replays against the tree this frame shows only if no later
        // frame was painted since; a settlement of an older frame leaves it for the newer one.
        let shows_current_tree = tree_revision >= producer.tree_revision();
        // The frame this scene becomes once presented.
        let frame_number = producer.frames_rendered() + 1;
        let shown_on_screen = matches!(
            render_verdict,
            SubmitVerdict::Presented | SubmitVerdict::NoPresent
        );
        // The owed frame of a covered window that its surface did not take ends the owing; a
        // frame drawn while the window was seen and settled after the covering does not, and
        // neither does one its host skipped, which no surface refused.
        if drawn_unseen && !shown_on_screen && render_verdict != SubmitVerdict::Skipped {
            producer.refuse_occluded_frame();
        }
        // A window that lost what it showed is repaired once a frame submitted since is shown;
        // one that was not shown leaves the next publication drawing the whole window.
        if shown_on_screen {
            producer.lost_content_shown(epoch);
            producer.debug_overlays_shown(epoch);
        } else {
            producer.debug_overlays_unshown(epoch);
        }
        // A shown version is the raster side's new base: the log before it is let go.
        // What the log held drops at the end of this function, after the replies and the
        // commit, with no borrow held: an annotation's `Drop` is user code.
        let released = shown_on_screen
            // A scene lent to a frame still producing it takes this acknowledgement when the
            // frame gives it back (`SceneSlot::completed`).
            .then(|| producer.scene.completed(shown));
        // Before anything else that can panic: the frame's layer reads are answered if the
        // window showed the scene, and parked again if it did not.
        if let Some(agent) = producer.agent_side.get() {
            // A presented frame is counted below; one that changed nothing shows the last one's
            // scene and is not.
            let is_counted = matches!(render_verdict, SubmitVerdict::Presented);
            let shown =
                shown_on_screen.then(|| producer.last_frame_number() + u64::from(is_counted));
            if render_verdict == SubmitVerdict::Skipped && !shows_current_tree {
                // The frame that shows the current tree was submitted without these reads: they
                // wait for a scene this asks for. The mark's visual update is not ours.
                held.contain(|| agent.restore_layer_reads(producer, layer_reads));
            } else {
                held.absorb(agent.settle_layer_reads(producer, layer_reads, shown));
            }
        }
        let mut tail = VerdictTail::new(FirstPanic::new());
        // The first panic of the work that follows the submit is kept beside a layer read's
        // reply panic (`held`), so neither replaces the other.
        let mut post_submit = FirstPanic::new();
        let streak_before = producer.frame_failure_streak();
        post_submit.contain(|| {
            // Telemetry: sampled AFTER the submit returns, never before
            // it -- a `Presented` verdict means the backend called
            // `output.present()`, and whatever pacing block that call carries
            // happens inside it rather than after it (a `Fifo` present waits for
            // the next vsync while its swap chain is full, which a host that
            // waits for room before the frame spares it, ADR-0495; the native
            // AppKit backend returns from the present in ~42 µs, ADR-0353. On the inline
            // executor its turn runs synchronously inside `submit`, so the
            // call's own duration lands here either way). Sampling before the
            // call (as an
            // earlier version of this method did) understates every
            // "input-to-present"/"produce-to-present" latency by up to a
            // full frame interval -- it would measure submit, not present,
            // while `flui_scheduler::frame_histogram`'s
            // `input_to_present_histogram`/`produce_to_present_histogram`
            // names (and `FrameSnapshot::submit_at`'s own doc) already
            // claim the present-inclusive meaning. Sampling once, here,
            // after the call returns -- for EVERY verdict, not just
            // `Presented` -- keeps that claim true uniformly: a failure
            // arm's `submit_at` is likewise "whenever the backend finished
            // attempting this submit", including whatever work (partial
            // blocking, driver validation) it did before failing. Never
            // recorded for `NoPresent`/`NotShown` (no damage, or surface
            // unavailable -- either way the frame never reached the
            // screen): those branches' pending input
            // epochs stay buffered on the clock for whichever later pump
            // does submit, per `FrameClock::record_frame`'s own doc.
            let submit_at = producer.clock().now();
            let settled = SettledFrame {
                segment: telemetry.segment,
                submit_at,
                cut,
                raster: raster_counters.copied(),
            };
            // A frame that commits the current tree is through: the next dropped frame starts a
            // fresh streak. An older frame's commit leaves the streak and the paced retry a newer
            // failed frame armed, which still owes the current tree.
            if shown_on_screen {
                let is_counted = matches!(render_verdict, SubmitVerdict::Presented);
                let number = is_counted.then(|| producer.last_frame_number() + 1);
                producer.record_shown_frame(epoch, number, streak_before);
                if let Some(number) = number {
                    producer.tell_time_line(super::FrameFact::Settled(epoch, number));
                }
            }
            if shows_current_tree
                && matches!(
                    render_verdict,
                    SubmitVerdict::Presented | SubmitVerdict::NoPresent
                )
            {
                producer.reset_frame_failure_streak();
            }
            match render_verdict {
                SubmitVerdict::Presented => {
                    held.absorb(self.commit_painted_frame(producer, tree_revision, &input_regions));
                    // What the tail owes is recorded before the code below that the runtime does
                    // not own (a haptic backend, telemetry, a subscriber) can panic.
                    tail.overlay_styles = overlay_styles;
                    tail.presented = true;
                    Self::owe_current_tree(producer, shows_current_tree, &mut tail);
                    producer.record_frame_rendered(&settled);
                    // The surface is demonstrably available: any withheld
                    // streak ends here, so a later withdrawal gets the full
                    // retry budget again.
                    producer.clear_not_shown_streak();
                    // The frame reached `present()`: frame-aligned haptics
                    // play with it (ADR-0210 §4). Only this arm plays them;
                    // the others leave the queue to its deadline.
                    producer.haptics().frame_presented(haptics);
                    self.record_submit_telemetry(
                        telemetry,
                        producer,
                        submit_at,
                        PresentOutcome::Presented,
                        raster_counters,
                        EpochDisposition::Drain,
                    );
                    tracing::trace!(
                        frame = frame_number,
                        total = producer.frames_rendered(),
                        "Frame rendered successfully"
                    );
                }
                SubmitVerdict::NoPresent => {
                    held.absorb(self.commit_painted_frame(producer, tree_revision, &input_regions));
                    // No frame-aligned haptics: the backend found no damage,
                    // so the screen kept the previous frame and the change a
                    // queued request confirms never showed. A request queued
                    // before that previous frame already resolved with it; the
                    // rest resolve `Suppressed` at their deadline.
                    tail.overlay_styles = overlay_styles;
                    Self::owe_current_tree(producer, shows_current_tree, &mut tail);
                    // Nothing was owed and nothing was lost — the surface was
                    // never asked to show anything, so a withheld streak is
                    // over just as it is on a present.
                    producer.clear_not_shown_streak();
                    tracing::trace!(
                        frame = frame_number,
                        "Frame skipped: no damage (no present)"
                    );
                }
                // The backend had content in hand and could not put it on screen (ADR-0335). The
                // frame commits nothing: the tree revision stays uncommitted, the input regions of
                // the last presented frame stay in force, and pointer input waits for the frame
                // that shows the tree (ADR-0305 §4). The retry publishes the withheld version again
                // as it is (ADR-0304 §7): the scene owes it, so the next frame, finding nothing to
                // paint, republishes it with its damage still counted from the acknowledged base,
                // and the raster side draws it in full, replaying its chunks from the recording
                // cache. A frame that finds another target, a newer version, or a painter the
                // host reports let go repaints in full instead; the settlement of a frame older
                // than the current tree owes no version and repaints.
                //
                // The first `MAX_NOT_SHOWN_RETRIES` consecutive attempts retry on the next display
                // period, which rides out a drawable that is withdrawn for a few frames (AppKit's
                // cold start withholds about 12 while `occlusionState` reports the window visible,
                // so the lifecycle gate does not engage). Past that budget the withdrawal is not
                // a transient (a window on an inactive Space, a display asleep): each further
                // attempt waits out the dropped-frame backoff, which doubles to one second, so
                // the presentation shows its tree within a second of the surface's return and
                // costs at most one paint per second until then. A key or button press ends the
                // wait early, as for any dropped frame.
                SubmitVerdict::NotShown => {
                    // The frame never reached the screen, so frame-aligned
                    // haptics wait: a retry that presents before their
                    // deadline plays them, otherwise they resolve `Suppressed`.
                    producer.record_frame_dropped(&settled);
                    let streak = producer.record_frame_withheld();
                    if streak <= MAX_NOT_SHOWN_RETRIES {
                        // Armed before the trace: a subscriber's panic there keeps the retry.
                        tail.retry_needed = true;
                        // Only a frame of the current tree leaves its version owed: an older
                        // frame's version is not what the screen should show, and the retry
                        // repaints, as a frame painted since owes the current tree.
                        tail.retry_draw = if shows_current_tree {
                            RetryDraw::Republish(shown)
                        } else {
                            RetryDraw::Repaint
                        };
                        tracing::debug!(
                            frame = frame_number,
                            streak,
                            "Frame rendered but never shown (surface unavailable); \
                         retaining it — retry armed via wake_frame()"
                        );
                    } else {
                        // The streak stays above the budget until a frame presents or finds no
                        // damage, or the window is shown again after it was hidden (a new
                        // withdrawal), so the next attempt waits out the backoff too instead of
                        // opening another burst. A settlement of an older tree and a given-up
                        // device (ADR-0267) arm nothing: the current tree is owed by its own frame,
                        // and a given-up device holds its frames. A frame that shows the current
                        // tree has no pending frame painted from it or a later one, since each
                        // painted segment advances the tree revision (ADR-0048), so the failed
                        // frame's guard for one has nothing to guard here.
                        let mut held = FirstPanic::new();
                        if shows_current_tree && !producer.device_abandoned() {
                            producer.note_frame_failure();
                            Self::arm_failure_retry(producer);
                            // The debt's platform wake is user code and can unwind: the wait is
                            // armed first, and the panic is held until the trace below ran.
                            held.contain(|| {
                                self.owe_retry_draw(producer, RetryDraw::Republish(shown));
                            });
                        }
                        let first_report = producer.first_withdrawal_past_budget();
                        held.contain(|| {
                            // Whether the window's host tells a covering: one that cannot leaves
                            // a covered window reading seen, so its frames run into a surface
                            // that refuses them, and the report says which case it is. Read
                            // inside the containment: the window is not ours. `None` once the
                            // window is gone.
                            if first_report {
                                let host_reports_occlusion: Option<bool> =
                                    producer.with_window(|window| {
                                        window
                                            .state()
                                            .capabilities
                                            .reports_occlusion()
                                            .is_available()
                                    });
                                tracing::warn!(
                                    target: "flui.pace",
                                    event = "surface_withholds_frames",
                                    frame = frame_number,
                                    streak,
                                    host_reports_occlusion = ?host_reports_occlusion,
                                    "the window's surface withheld {} frames in a row; \
                                     retrying after the dropped-frame backoff. With \
                                     `host_reports_occlusion` false the window is likely covered \
                                     by another window its host cannot tell of; with it true the \
                                     host reads the window seen while its surface shows nothing",
                                    MAX_NOT_SHOWN_RETRIES
                                );
                            } else {
                                tracing::debug!(
                                    frame = frame_number,
                                    streak,
                                    "Frame withheld by the surface past {} consecutive attempts; \
                                     retrying after the dropped-frame backoff",
                                    MAX_NOT_SHOWN_RETRIES
                                );
                            }
                        });
                        held.resume();
                    }
                }
                // The host dropped the frame undrawn by its own choice (ADR-0554 §4). It commits
                // nothing, as a withheld frame, and the version it held is owed again at once:
                // nothing failed, so no streak counts it and no backoff paces it. An older tree's
                // frame owes no version: a pending frame of the current tree, or the retry the
                // newer frame's verdict armed, shows that tree. With neither, as after a segment
                // that failed and left nothing dirty, the current tree is painted again.
                SubmitVerdict::Skipped => {
                    producer.record_frame_dropped(&settled);
                    if shows_current_tree {
                        tail.retry_needed = true;
                        tail.retry_draw = RetryDraw::Republish(shown);
                    } else if !producer.has_frame_work() && producer.failure_retry_at().is_none() {
                        Self::owe_current_tree(producer, false, &mut tail);
                    }
                    tracing::trace!(frame = frame_number, "Frame dropped undrawn by its host");
                }
                SubmitVerdict::Retry | SubmitVerdict::SurfaceStale => {
                    producer.record_frame_dropped(&settled);
                    // The failed submit consumed painting work. A wake alone
                    // cannot repaint a clean static tree, so retain its epochs
                    // and dirty the producer for the ordinary paced retry,
                    // armed before the telemetry's subscriber can panic.
                    tail.retry_needed = true;
                    tail.retry_draw = RetryDraw::Repaint;
                    self.record_submit_telemetry(
                        telemetry,
                        producer,
                        submit_at,
                        PresentOutcome::Errored,
                        raster_counters,
                        EpochDisposition::Retain,
                    );
                    tracing::debug!(
                        ?render_verdict,
                        "Transient render failure; paced retry armed"
                    );
                }
                SubmitVerdict::DeviceLost => {
                    producer.record_frame_dropped(&settled);
                    // Paced like any dropped frame (ADR-0267): a frame asked
                    // for at once would run again before the renderer's owner
                    // next rebuilds the device, and fail the same way. A
                    // given-up rebuild was reported when it was given up and
                    // holds the frames until another device came.
                    // The report counts the failure into the streak the retry
                    // is paced by, and the retry is armed before the failure
                    // handler or the telemetry's subscriber, code the runtime
                    // does not own, can panic.
                    let report = (!producer.device_abandoned()).then(|| {
                        let recovery = producer.device_recovery().unwrap_or_default();
                        let report = self.frame_failure_report(
                            producer,
                            FrameFailureKind::DeviceLost { recovery },
                        );
                        Self::arm_failure_retry(producer);
                        report
                    });
                    // `Retain`, not `Drain`: the frame is tried again, and the
                    // eventual real submit must still find the epochs that
                    // arrived before this failure — see
                    // `record_submit_telemetry`'s own doc. A subscriber's panic
                    // there is held until the failure is reported.
                    let mut reported = FirstPanic::new();
                    // The submit consumed the paint demand, so the frame the
                    // rebuilt device shows needs a full repaint whenever it
                    // comes. Marked after the retry is armed, since its
                    // platform wake can unwind, and held like the telemetry's.
                    reported.contain(|| self.mark_needs_full_repaint_for(producer));
                    reported.contain(|| {
                        self.record_submit_telemetry(
                            telemetry,
                            producer,
                            submit_at,
                            PresentOutcome::Errored,
                            raster_counters,
                            EpochDisposition::Retain,
                        );
                    });
                    if let Some(report) = report {
                        reported.contain(|| self.deliver_failure_report(report));
                    }
                    reported.resume();
                }
                SubmitVerdict::Failed | SubmitVerdict::Refused => {
                    producer.record_frame_dropped(&settled);
                    // No retry fixes this frame, but its tree is still not shown and nothing else
                    // may ask for a frame: unless a pending frame painted from this tree or a
                    // later one will settle, the frame is tried again after the dropped-frame
                    // backoff (a key or button press ends the wait early), with a full repaint
                    // since the submit consumed the paint demand. The streak and the wait are armed
                    // before the mark, whose platform wake is user code and can unwind; that panic
                    // is held until the telemetry is drained. A given-up device holds the frames
                    // (ADR-0267). A refused frame waits for its window's next change, which asks
                    // for a frame.
                    let shown_by_later = producer
                        .pending_frames
                        .borrow()
                        .iter()
                        .any(|pending| pending.tree_revision >= tree_revision);
                    // A refused window costs no texture frame: the version it refused is not
                    // published again for one until a frame applies a version (ADR-0334 §4).
                    if render_verdict == SubmitVerdict::Refused {
                        producer.scene.refuse(shown);
                        producer.tracks_refused(epoch);
                    }
                    let mut held = FirstPanic::new();
                    if render_verdict == SubmitVerdict::Failed
                        && !shown_by_later
                        && !producer.device_abandoned()
                    {
                        producer.note_frame_failure();
                        Self::arm_failure_retry(producer);
                        held.contain(|| self.mark_needs_full_repaint_for(producer));
                    }
                    // A failed frame takes the inputs stamped since the frames still waiting for
                    // their settlement were cut: the earlier ones are theirs to report.
                    let mut telemetry = telemetry;
                    telemetry.cut = producer
                        .pending_frames
                        .borrow()
                        .iter()
                        .fold(telemetry.cut, |cut, pending| {
                            cut.after(pending.telemetry.cut)
                        });
                    held.contain(|| {
                        self.record_submit_telemetry(
                            telemetry,
                            producer,
                            submit_at,
                            PresentOutcome::Errored,
                            raster_counters,
                            EpochDisposition::Drain,
                        );
                        // The sink already logged the backend-specific error at
                        // classification time; this records the transaction-
                        // level consequence.
                        tracing::error!("Render error (non-recoverable this frame)");
                    });
                    held.resume();
                }
                SubmitVerdict::Queued | SubmitVerdict::QueuedReplacing(_) => {
                    unreachable!("BUG: a queued frame is applied only by its settlement")
                }
            }
        });
        // Before the hover and the input that follow this settlement read where the tracks stand.
        if shown_on_screen {
            post_submit.contain(|| self.tracks_drawn_with(producer, telemetry.frame_time));
        }
        // The GPU refused the frame's work (ADR-0460 §2): reported for every settlement that
        // carries a fault, after the verdict's retry is armed, since the handler is user code.
        // A dropped frame its verdict did not count (a retry, a frame a later one shows) is
        // counted by the report, so the report carries it.
        if let Some(fault) = gpu_fault {
            let uncounted = !shown_on_screen && producer.frame_failure_streak() == streak_before;
            post_submit.contain(|| {
                self.deliver_failure_report(self.gpu_fault_report(producer, fault, uncounted));
            });
        }
        // What the log held drops here, after the replies and the commit, with no borrow
        // held, beside the first panic of the work above; what nobody else holds goes back
        // to the scene's owner.
        if let Some(released) = released {
            post_submit.contain(|| producer.scene.restock(released));
        }
        // A panic of the work after the commit is held behind the first one, a layer read's reply
        // included: the caller resumes it once the retry the verdict armed is in place.
        held.absorb(post_submit);
        tail.held = held;
        tail
    }
}
