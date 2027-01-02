//! The development agent's owner side, as the UI runtime's drain, frames and closes reach it
//! (ADR-0402).
//!
//! Every path a UI runtime runs whether or not an agent serves it (the command drain, a frame's
//! end, an owner turn, platform input, a scene's settlement, a presentation's close and the
//! runtime's own drop) reaches the agent through [`AgentSide`], a reference the runtime holds
//! only once [`UiRuntime::dev_agent_window`] has vended a window. That method is the one place
//! that names [`AGENT_OWNER_SIDE`], so a binary that never vends a window (a release build with no
//! hook installed) links none of the agent's owner side: its window methods, the protocol's
//! answers, the semantics reads and the recordings' wire forms. Agent state exists only after a
//! window was vended, so a runtime without the reference has nothing of the agent's to serve or
//! abandon; what such a binary keeps is the drop glue of the agent's state fields.
//!
//! Until a presentation's first window is vended no frame reports to its agent, and once
//! collection stops its tree may be a new owner's: a vend that starts collection with no subscriber
//! listening brings its event hub up to the frames and the tree already shown, so a subscriber
//! hears only what comes after it.

use web_time::Instant;

use flui_foundation::PresentationId;
use flui_foundation::panic::FirstPanic;
use flui_interaction::ids::InputSurface;
use flui_platform::PlatformInput;
use flui_protocol::session::ClientRole;
use flui_protocol::wait::SettleScope;
use flui_scheduler::FrameSnapshot;
use flui_view::__runtime::{LeaseId, Reply, WindowCall};
use flui_view::dev_agent::WindowLease;

use super::agent_events::{FrameCut, ReaderWakes, SettledFrame};
use super::agent_held::{Frameless, Pass};
use super::agent_inspect::StagedLayerRead;
use super::agent_perf::{FrameFact, WindowTimeLine};
use super::{DrainReport, UiRuntime};
use crate::frame_failure::{FrameFailureDetail, FrameFailureReport};
use crate::presentation::PresentationState;
use crate::settledness::UnsettledCauses;

/// What the UI runtime asks of the development agent at each point its own paths reach it.
///
/// One implementation, [`AGENT_OWNER_SIDE`]; the trait is the seam that keeps it out of a binary
/// that never vends a window, not a point of extension.
pub(crate) trait AgentSide {
    /// Admit a lease an agent asked of `presentation` and deliver it; one nobody takes is taken
    /// out again (ADR-0421 §2).
    fn open_lease(
        &self,
        ui_runtime: &UiRuntime,
        presentation: PresentationId,
        role: ClientRole,
        reply: Reply<WindowLease>,
    ) -> FirstPanic;

    /// Run one window method an agent sent through `lease`. A handler's panic is answered and
    /// continues, after the owner is woken for what is queued behind it.
    fn serve_lease_call(
        &self,
        ui_runtime: &UiRuntime,
        presentation: PresentationId,
        lease: LeaseId,
        call: WindowCall,
        report: &mut DrainReport,
    );

    /// End `lease`: release everything it holds, in this owner turn.
    fn end_lease(
        &self,
        ui_runtime: &UiRuntime,
        presentation: PresentationId,
        lease: LeaseId,
    ) -> FirstPanic;

    /// `presentation` closes: every lease in it ends, before the jobs parked on it are answered.
    fn end_leases_of(&self, presentation: &PresentationState) -> FirstPanic;

    /// A frame has passed: the readings agents' actions owe, the tree the frame published and
    /// the waits agents parked, counted for that frame, those that hold without reading
    /// settledness evaluated.
    ///
    /// A running perf span takes the frames presented since its last pull.
    fn after_frame(&self, ui_runtime: &UiRuntime);

    /// A window closes, and its dialog with it: that is told while the window still has readers.
    fn dialogs_changed(&self, ui_runtime: &UiRuntime);

    /// How far the input of `producer` and the application's code have come as its frame is
    /// captured: what ran up to there led to it.
    fn frame_cut(&self, producer: &PresentationState) -> FrameCut;

    /// `presentation` counted a frame it presented, or one it skipped: its subscribers and waits
    /// are told of it, and of what the frame came to where `settled` says it. Only readers' wakers
    /// run, contained.
    fn frame_counted(
        &self,
        presentation: &PresentationState,
        presented: bool,
        settled: Option<&SettledFrame>,
    );

    /// Frame `number` of `presentation`, which was told as presented, was lost: that is told in
    /// its place. Only readers' wakers run, contained.
    fn frame_lost(&self, presentation: &PresentationState, number: u64);

    /// The GPU answered how long the frame `presentation` handed over under `epoch` ran on it: the
    /// time is kept for the event of the frame that follows. Runs no code the runtime does not own.
    fn frame_timed_on_gpu(
        &self,
        presentation: &PresentationState,
        epoch: flui_foundation::FrameEpoch,
        took: web_time::Duration,
    );

    /// Whether a perf span of `presentation` holds a time line (ADR-0603): its sink then keeps
    /// the timings of each frame's raster steps and GPU passes.
    fn times_frames(&self, presentation: &PresentationState) -> bool;

    /// The frame path learned `fact` about a frame of `presentation`: the window's time line,
    /// where a span holds one, writes it. Runs no code the runtime does not own.
    fn frame_fact(&self, presentation: &PresentationState, fact: FrameFact);

    /// A frame settled, or was found faulty, after its turn: the waits agents parked that hold
    /// without reading settledness see what it told.
    fn after_settlement(&self, ui_runtime: &UiRuntime);

    /// The platform reported a frame of `presentation` shown after its snapshot was recorded
    /// (ADR-0347): a running perf span that took the frame before the report counts its inputs'
    /// latency now.
    fn frame_shown(
        &self,
        ui_runtime: &UiRuntime,
        presentation: PresentationId,
        frame: &FrameSnapshot,
    );

    /// An owner turn ended without a frame: the acts, their queued input and the readings they owe
    /// whose deadline passed are answered in the windows `turn` answers ([`Frameless`]), and the
    /// waits agents parked that hold without reading settledness see the window as it is.
    fn after_turn(&self, ui_runtime: &UiRuntime, turn: Frameless);

    /// The frame boundary: input agents injected goes on, one tick.
    fn advance_input(&self, ui_runtime: &UiRuntime, now: Instant);

    /// The frame boundary, before injected input goes on: the acts agents hold are attempted
    /// against the frame just committed, and one whose target passed queues its input.
    fn advance_held_acts(&self, ui_runtime: &UiRuntime, now: Instant);

    /// The earliest deadline of an act an agent holds, of the input an act queued, or of the
    /// reading an act owes, on a window that is not closing.
    fn next_act_deadline(&self, ui_runtime: &UiRuntime) -> Option<Instant>;

    /// The earliest deadline of a wait an agent parked on a window that is not closing.
    fn next_wait_deadline(&self, ui_runtime: &UiRuntime) -> Option<Instant>;

    /// The host's list after its turn, counting `scope`'s halves: the waits agents parked whose
    /// answer reads settledness are answered from it (ADR-0400 §3).
    fn answer_settled(
        &self,
        ui_runtime: &UiRuntime,
        unsettled_causes: &UnsettledCauses,
        scope: SettleScope,
    );

    /// Whether a wait an agent parked is still unanswered, on any window.
    fn awaits_settled_answer(&self, ui_runtime: &UiRuntime) -> bool;

    /// A host that composes no half: the waits agents parked whose answer reads settledness are
    /// answered from the runtime's half at `now` alone (`SettleScope::RuntimeOnly`).
    fn answer_from_runtime_half(&self, ui_runtime: &UiRuntime, now: Instant);

    /// Platform input reached `presentation`: its agent's journal records it. Answers how far
    /// the journal had come before, and the panic of a render object it asked, for the caller to
    /// resume once the input is routed.
    fn journal_input(
        &self,
        ui_runtime: &UiRuntime,
        presentation: &PresentationState,
        surface: InputSurface,
        input: &PlatformInput,
        injected: bool,
    ) -> (u64, FirstPanic);

    /// The runtime reports a failure `presentation` contained: its agent's log journal
    /// records it, with the text `detail` keeps. The readers it queued an event for are
    /// returned unwoken, for the caller to wake where a reader's code may run.
    fn journal_failure(
        &self,
        presentation: &PresentationState,
        report: &FrameFailureReport,
        detail: FrameFailureDetail,
    ) -> Option<ReaderWakes>;

    /// A frame of `producer` is captured for `scene`: the layer reads parked for it are read.
    fn stage_layer_reads(
        &self,
        producer: &PresentationState,
        scene: &flui_layer::SceneVersion,
    ) -> Vec<StagedLayerRead>;

    /// A captured frame was never shown: its layer reads wait for the next scene.
    fn restore_layer_reads(&self, producer: &PresentationState, staged: Vec<StagedLayerRead>);

    /// A captured frame's verdict is known: its layer reads are answered with the number of the
    /// frame that `shown` its scene, and parked again if none did.
    fn settle_layer_reads(
        &self,
        producer: &PresentationState,
        staged: Vec<StagedLayerRead>,
        shown: Option<u64>,
    ) -> FirstPanic;

    /// `presentation` closes: its window handles stop admitting calls.
    fn withdraw_window(&self, presentation: &PresentationState);

    /// `presentation` closes: every job an agent parked on it is answered, each delivery
    /// contained; the first panic of one is returned for the close to hold.
    fn abandon_jobs(&self, presentation: &PresentationState) -> FirstPanic;
}

/// The development agent's owner side; named only by [`UiRuntime::dev_agent_window`].
pub(super) static AGENT_OWNER_SIDE: AgentOwnerSide = AgentOwnerSide;

/// See [`AgentSide`].
pub(super) struct AgentOwnerSide;

impl AgentSide for AgentOwnerSide {
    fn open_lease(
        &self,
        ui_runtime: &UiRuntime,
        presentation: PresentationId,
        role: ClientRole,
        reply: Reply<WindowLease>,
    ) -> FirstPanic {
        ui_runtime.open_lease(presentation, role, reply)
    }

    fn serve_lease_call(
        &self,
        ui_runtime: &UiRuntime,
        presentation: PresentationId,
        lease: LeaseId,
        call: WindowCall,
        report: &mut DrainReport,
    ) {
        ui_runtime.serve_lease_call(presentation, lease, call, report);
    }

    fn end_lease(
        &self,
        ui_runtime: &UiRuntime,
        presentation: PresentationId,
        lease: LeaseId,
    ) -> FirstPanic {
        ui_runtime.end_lease(presentation, lease)
    }

    fn end_leases_of(&self, presentation: &PresentationState) -> FirstPanic {
        UiRuntime::end_leases_of(presentation)
    }

    fn after_frame(&self, ui_runtime: &UiRuntime) {
        // No user code runs in sampling: it goes before the replies below, whose wakers do.
        ui_runtime.sample_agent_perf();
        for presentation in ui_runtime.presentations.iter() {
            UiRuntime::complete_agent_reads(presentation);
        }
        ui_runtime.publish_tree_revisions();
        ui_runtime.tell_dialogs();
        ui_runtime.evaluate_agent_waits(true);
    }

    fn dialogs_changed(&self, ui_runtime: &UiRuntime) {
        ui_runtime.tell_dialogs();
    }

    fn frame_cut(&self, producer: &PresentationState) -> FrameCut {
        producer.frame_cut()
    }

    fn frame_counted(
        &self,
        presentation: &PresentationState,
        presented: bool,
        settled: Option<&SettledFrame>,
    ) {
        presentation.emit_frame_event(presented, settled);
    }

    fn frame_lost(&self, presentation: &PresentationState, number: u64) {
        presentation.emit_lost_frame(number);
    }

    fn frame_timed_on_gpu(
        &self,
        presentation: &PresentationState,
        epoch: flui_foundation::FrameEpoch,
        took: web_time::Duration,
    ) {
        presentation.note_gpu_time(epoch, took);
        UiRuntime::sample_agent_gpu_time(presentation, epoch, took);
    }

    fn times_frames(&self, presentation: &PresentationState) -> bool {
        WindowTimeLine::of(presentation).is_some()
    }

    fn frame_fact(&self, presentation: &PresentationState, fact: FrameFact) {
        if let Some(time_line) = WindowTimeLine::of(presentation) {
            time_line.learn(fact);
        }
    }

    fn after_settlement(&self, ui_runtime: &UiRuntime) {
        ui_runtime.evaluate_agent_waits(false);
    }

    fn frame_shown(
        &self,
        ui_runtime: &UiRuntime,
        presentation: PresentationId,
        frame: &FrameSnapshot,
    ) {
        // No user code runs in sampling.
        ui_runtime.sample_agent_shown(presentation, frame);
    }

    fn after_turn(&self, ui_runtime: &UiRuntime, turn: Frameless) {
        // A held act whose deadline passed is answered on a turn without a frame too, and so are
        // the input an act queued that no frame started by its deadline and the reading an act
        // owes that no frame came for, in a window no frame of this wake serves. The waits are
        // evaluated whichever panics, and the first panic continues after all five.
        let pass = Pass::Expired(turn);
        let mut first = FirstPanic::new();
        first.contain(|| ui_runtime.tell_dialogs());
        first.contain(|| ui_runtime.advance_held_acts(pass));
        first.contain(|| ui_runtime.expire_act_input(pass));
        first.contain(|| ui_runtime.expire_act_reads(turn));
        first.contain(|| ui_runtime.evaluate_agent_waits(false));
        first.resume();
    }

    fn advance_input(&self, ui_runtime: &UiRuntime, now: Instant) {
        ui_runtime.advance_agent_input(now);
    }

    fn advance_held_acts(&self, ui_runtime: &UiRuntime, now: Instant) {
        ui_runtime.advance_held_acts(Pass::Boundary(now));
    }

    fn next_act_deadline(&self, ui_runtime: &UiRuntime) -> Option<Instant> {
        ui_runtime.next_held_act_deadline()
    }

    fn next_wait_deadline(&self, ui_runtime: &UiRuntime) -> Option<Instant> {
        ui_runtime.next_agent_wait_deadline()
    }

    fn answer_settled(
        &self,
        ui_runtime: &UiRuntime,
        unsettled_causes: &UnsettledCauses,
        scope: SettleScope,
    ) {
        ui_runtime.answer_settled_agent_waits(unsettled_causes, scope);
    }

    fn awaits_settled_answer(&self, ui_runtime: &UiRuntime) -> bool {
        ui_runtime
            .presentations
            .iter()
            .any(|presentation| !presentation.agent_waits.borrow().is_empty())
    }

    fn answer_from_runtime_half(&self, ui_runtime: &UiRuntime, now: Instant) {
        ui_runtime.answer_settled_agent_waits_from_own_half(now);
    }

    fn journal_input(
        &self,
        ui_runtime: &UiRuntime,
        presentation: &PresentationState,
        surface: InputSurface,
        input: &PlatformInput,
        injected: bool,
    ) -> (u64, FirstPanic) {
        ui_runtime.journal_input(presentation, surface, input, injected)
    }

    fn journal_failure(
        &self,
        presentation: &PresentationState,
        report: &FrameFailureReport,
        detail: FrameFailureDetail,
    ) -> Option<ReaderWakes> {
        super::agent_log::journal(presentation, report, detail)
    }

    fn stage_layer_reads(
        &self,
        producer: &PresentationState,
        scene: &flui_layer::SceneVersion,
    ) -> Vec<StagedLayerRead> {
        producer.stage_agent_layer_reads(scene)
    }

    fn restore_layer_reads(&self, producer: &PresentationState, staged: Vec<StagedLayerRead>) {
        producer.restore_staged_agent_layer_reads(staged);
    }

    fn settle_layer_reads(
        &self,
        producer: &PresentationState,
        staged: Vec<StagedLayerRead>,
        shown: Option<u64>,
    ) -> FirstPanic {
        producer.settle_agent_layer_reads(staged, shown)
    }

    fn withdraw_window(&self, presentation: &PresentationState) {
        if let Some(slot) = &*presentation.dev_agent.borrow() {
            slot.withdraw();
        }
    }

    fn abandon_jobs(&self, presentation: &PresentationState) -> FirstPanic {
        presentation.abandon_agent_jobs()
    }
}
