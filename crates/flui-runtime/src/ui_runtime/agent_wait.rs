//! An agent's waits (ADR-0238 §7, ADR-0400 §3): conditions the owner holds out for, evaluated
//! after frames and never polled.
//!
//! A wait is parked on its presentation. One whose condition holds without reading settledness
//! is evaluated when it arrives (a condition that already holds answers at once) and after each
//! frame and owner turn. Everything that reads what keeps the application from being idle is
//! answered from the host's list after its turn ([`UiRuntime::answer_settled`]): a condition
//! containing `Settled`, every wait's timeout and the idle end. The deadline is on the
//! presentation's own clock, so a manual clock expires it deterministically, and it is a wake of
//! the list ([`UnsettledCauses::wake_at`]) so a window that draws nothing still times out. A
//! timeout is an answer (`unsatisfied`, with the last observation and why the window had not
//! settled), not an error.

use std::time::Duration;

use flui_foundation::geometry::DevicePixelRatio;
use flui_foundation::panic::FirstPanic;
use flui_protocol::{
    tree::WindowId, wait::ClearedBy, wait::Condition, wait::SettleScope, wait::UnsettledCause,
    wait::WaitEnd, wait::WaitOutcome, wait::WaitParams,
};
use flui_semantics::{EventSet, Placement, WaitFacts, Watch, awaits_input, counts_frames};
use web_time::Instant;

use flui_view::__runtime::LeaseId;

use super::UiRuntime;
use super::agent::{AgentError, ReplySender, send_reply};
use super::agent_serve::PanicAnswer;
use crate::presentation::PresentationState;
use crate::settledness::{TURNS_AT_ONE_INSTANT, UnsettledCauses};

/// The most waits one presentation holds at once. A wait past it is refused with
/// [`AgentError::TooManyWaits`], never dropped silently or in place of an older one.
pub(crate) const MAX_PARKED_WAITS: usize = 256;

/// A wait, parked on its presentation until its condition holds or its deadline passes.
/// Owner thread only.
pub(crate) struct PendingWait {
    watch: Watch,
    /// Whether the answer reads settledness: the condition contains `Settled`.
    reads_settled: bool,
    /// Frames the owner presented since the wait began.
    frames: u64,
    /// The kinds of event the window emitted since the wait began.
    events: EventSet,
    /// On the presentation's clock.
    deadline: Instant,
    /// The instant of the last answer pass that saw this wait, and how many passes saw it at that
    /// instant.
    turns: Option<(Instant, u32)>,
    reply: ReplySender<WaitOutcome>,
    /// The lease it was asked through: its end answers the wait `gone`.
    lease: LeaseId,
}

impl PendingWait {
    /// The window emitted an event of `kind`; the wait sees it at its next evaluation.
    pub(crate) fn note_event(&mut self, kind: flui_protocol::events::EventName) {
        self.events.insert(kind);
    }

    /// Whether anyone can still take the outcome.
    fn is_awaited(&self) -> bool {
        self.reply.is_awaited()
    }

    /// The window of `state` closed before the wait ended: satisfied where the last the window
    /// said and took makes the condition hold (its `window.closed`, the input that closed it), and
    /// `gone` where it does not. The tree is not read again: what a condition names is gone with it.
    pub(crate) fn abandon(mut self, state: &PresentationState) {
        let window = super::agent::window_of(state.id());
        let facts = WaitFacts {
            frames: self.frames,
            settled: false,
            events: self.events,
            input: super::agent_journal::counts(state),
            // Its dialog ended ahead of the window.
            dialog: false,
        };
        let placement = Placement::new(DevicePixelRatio::ONE, window);
        let answer = if self.watch.holds(None, facts, placement) {
            let mut outcome = WaitOutcome::default();
            outcome.end = WaitEnd::Satisfied;
            outcome.frames = self.frames;
            Ok(outcome)
        } else {
            Err(AgentError::PresentationGone)
        };
        send_reply(&self.reply, None, answer);
    }

    /// The lease it was asked through ended before the wait did.
    pub(crate) fn lease_ended(self) {
        send_reply(&self.reply, None, Err(AgentError::LeaseEnded));
    }

    /// When the wait gives up, on the presentation's clock.
    pub(crate) fn deadline(&self) -> Instant {
        self.deadline
    }

    /// Counts an answer pass at `now`; whether the wait has now been seen
    /// [`TURNS_AT_ONE_INSTANT`] times at one instant.
    fn count_turn(&mut self, now: Instant) -> bool {
        let seen = match self.turns {
            Some((at, seen)) if at == now => seen.saturating_add(1),
            _ => 1,
        };
        self.turns = Some((now, seen));
        seen >= TURNS_AT_ONE_INSTANT
    }
}

/// What an evaluation of a parked wait may answer.
#[derive(Clone, Copy)]
enum Answering<'a> {
    /// A frame's or a turn's end: only a condition that holds without reading settledness ends
    /// the wait, and only by holding.
    Holds,
    /// The host's list after its turn: any wait may end, by holding, idle, by its deadline or by
    /// the turn bound.
    Settled {
        unsettled_causes: &'a UnsettledCauses,
        scope: SettleScope,
        /// Every cause listed, in any window, is one only the test discharges, and the host's
        /// half is counted.
        idle: bool,
    },
}

impl UiRuntime {
    /// The owner half of `wait.until`, `wait.settled` and `wait.frames`: evaluates a condition
    /// that does not read settledness against what the window has committed, and parks the wait
    /// when it does not hold yet. A condition that reads settledness is parked for the host's list.
    ///
    /// The frames a wait counts are asked for before it is parked: the wake reaches the platform,
    /// user code, and one that panics has parked nothing, so the serving turn answers `if_panics`
    /// and nothing answers the wait again.
    pub(super) fn park_agent_wait(
        &self,
        state: &PresentationState,
        params: WaitParams,
        lease: LeaseId,
        reply: ReplySender<WaitOutcome>,
        if_panics: &PanicAnswer,
    ) {
        let timeout = Duration::from_millis(params.effective_timeout_ms());
        let now = state.clock().now();
        let reads_settled = reads_settled(&params.condition);
        let pending = PendingWait {
            watch: Watch::new(params.condition),
            reads_settled,
            frames: 0,
            events: EventSet::EMPTY,
            deadline: now.checked_add(timeout).unwrap_or(now),
            turns: None,
            reply,
            lease,
        };
        // A condition that holds already answers here.
        let Some(pending) = self.settle_wait(state, pending, now, Answering::Holds) else {
            return;
        };
        // Waits nobody takes any more hold no place against the limit.
        state
            .agent_waits
            .borrow_mut()
            .retain(PendingWait::is_awaited);
        let parked = state.agent_waits.borrow().len();
        if parked >= MAX_PARKED_WAITS {
            send_reply(&pending.reply, None, Err(AgentError::TooManyWaits));
            return;
        }
        if counts_frames(pending.watch.condition()) {
            if_panics.set(AgentError::Panicked);
            self.request_agent_frame_for(state);
        }
        state.agent_waits.borrow_mut().push(pending);
    }

    /// Evaluates every parked wait whose condition holds without reading settledness: after the
    /// owner presented a frame (`frame`, which also counts that frame for every wait), at each
    /// owner wake that ran none, and after a frame settled or was corrected outside its turn. A
    /// condition that is pure code and panics answers its own wait
    /// `platform`, and the panic continues once the rest are put back.
    pub(crate) fn evaluate_agent_waits(&self, frame: bool) {
        self.evaluate_parked_waits(frame, Answering::Holds);
    }

    /// Answers every parked wait from the host's list (ADR-0400 §3), each at its presentation's
    /// clock reading: see [`UiRuntime::answer_settled`].
    pub(crate) fn answer_settled_agent_waits(
        &self,
        unsettled_causes: &UnsettledCauses,
        scope: SettleScope,
    ) {
        let idle = scope == SettleScope::Complete
            && unsettled_causes
                .causes()
                .all(|cause| cause.cleared_by == ClearedBy::Test);
        self.evaluate_parked_waits(
            false,
            Answering::Settled {
                unsettled_causes,
                scope,
                idle,
            },
        );
    }

    fn evaluate_parked_waits(&self, frame: bool, answering: Answering<'_>) {
        let mut first_panic = FirstPanic::new();
        for state in self.presentations.iter() {
            if state.agent_waits.borrow().is_empty() {
                continue;
            }
            let now = state.clock().now();
            let waits = std::mem::take(&mut *state.agent_waits.borrow_mut());
            let mut keep = Vec::with_capacity(waits.len());
            let mut waits = waits.into_iter();
            while let Some(mut wait) = waits.next() {
                // Nobody takes this outcome any more: let the wait go unanswered.
                if !wait.is_awaited() {
                    continue;
                }
                if frame {
                    wait.frames += 1;
                }
                let reply = wait.reply.clone();
                // A wait's settle runs contained so the reply is still sent; its
                // panic joins `first_panic` after that.
                let mut settle_failure = FirstPanic::new();
                match settle_failure.contain(|| self.settle_wait(state, wait, now, answering)) {
                    Some(Some(wait)) => keep.push(wait),
                    Some(None) => {}
                    None => {
                        // The evaluation consumed the wait; the sender kept apart still
                        // answers it, behind the evaluation's panic, and the panic continues
                        // once the rest are put back.
                        first_panic.absorb(settle_failure);
                        first_panic
                            .contain(|| send_reply(&reply, None, Err(AgentError::Malformed)));
                        keep.extend(waits);
                        break;
                    }
                }
            }
            // Waits parked while this ran (none can, on the owner) stay behind the old ones.
            let mut parked = state.agent_waits.borrow_mut();
            keep.append(&mut parked);
            *parked = keep;
            let keeps_frames_coming = parked
                .iter()
                .any(|wait| counts_frames(wait.watch.condition()));
            drop(parked);
            // The wake is the platform's, user code: contained, so a wake that panics for one
            // window leaves the next windows' waits answered and the first panic first.
            if keeps_frames_coming {
                first_panic.contain(|| self.request_agent_frame_for(state));
            }
        }
        first_panic.resume();
    }

    /// Evaluates `wait` as `answering` allows and answers it when it ends (its condition holds,
    /// the application is idle, its deadline has passed, or the turn bound is reached); hands it back
    /// to stay parked otherwise. A tree that cannot be read keeps it parked for the frame that mends
    /// it; one that still cannot at the end answers `platform` in place of "not yet".
    fn settle_wait(
        &self,
        state: &PresentationState,
        mut wait: PendingWait,
        now: Instant,
        answering: Answering<'_>,
    ) -> Option<PendingWait> {
        if wait.reads_settled && matches!(answering, Answering::Holds) {
            return Some(wait);
        }
        let window = WindowId::from_u64(state.id().as_u64())
            .expect("BUG: a presentation id packs a non-zero generation");
        let in_window = |cause: &&UnsettledCause| cause.window.is_none_or(|named| named == window);
        let settled = match answering {
            Answering::Holds => false,
            Answering::Settled {
                unsettled_causes, ..
            } => !unsettled_causes.causes().any(|c| in_window(&c)),
        };
        let facts = WaitFacts {
            frames: wait.frames,
            settled,
            events: wait.events,
            input: super::agent_journal::counts(state),
            dialog: self.dialog_over(state).is_some(),
        };
        let holds = state.pipeline().with(|pipeline| {
            let placement = Placement::new(pipeline.device_pixel_ratio(), window);
            wait.watch
                .holds(pipeline.semantics_owner(), facts, placement)
        });
        let mut outcome = WaitOutcome::default();
        outcome.frames = wait.frames;
        if holds {
            outcome.end = WaitEnd::Satisfied;
            outcome.scope = match answering {
                Answering::Holds => self.settle_scope(),
                Answering::Settled { scope, .. } => scope,
            };
        } else {
            let Answering::Settled {
                unsettled_causes,
                scope,
                idle,
            } = answering
            else {
                return Some(wait);
            };
            let stalled = wait.count_turn(now);
            let (end, causes): (WaitEnd, Vec<UnsettledCause>) = if stalled {
                (
                    WaitEnd::Unsatisfied,
                    unsettled_causes
                        .due_by(now)
                        .filter(in_window)
                        .cloned()
                        .collect(),
                )
            // A wait that counts frames is changed by the frames the agent asks for it, which
            // keep nothing else unsettled, and one for input by what another program sends: neither
            // is ever idle.
            } else if idle
                && !counts_frames(wait.watch.condition())
                && !awaits_input(wait.watch.condition())
            {
                (
                    WaitEnd::Idle,
                    unsettled_causes
                        .causes()
                        .filter(in_window)
                        .cloned()
                        .collect(),
                )
            } else if now >= wait.deadline {
                (
                    WaitEnd::Unsatisfied,
                    unsettled_causes
                        .causes()
                        .filter(in_window)
                        .cloned()
                        .collect(),
                )
            } else {
                return Some(wait);
            };
            // Nothing the condition names could be looked for, which is no "not yet".
            if wait.watch.is_malformed() {
                send_reply(&wait.reply, None, Err(AgentError::Malformed));
                return None;
            }
            outcome.end = end;
            outcome.unsettled = causes;
            outcome.scope = scope;
        }
        outcome.observation = wait.watch.observed();
        send_reply(&wait.reply, None, Ok(outcome));
        None
    }

    /// The earliest deadline among the parked waits, on the presentations' clocks.
    pub(crate) fn next_agent_wait_deadline(&self) -> Option<Instant> {
        self.presentations
            .iter()
            .filter(|presentation| !presentation.closing_requested.get())
            .filter_map(|presentation| {
                presentation
                    .agent_waits
                    .borrow()
                    .iter()
                    .map(PendingWait::deadline)
                    .min()
            })
            .min()
    }
}

/// The waits asked through `lease`, taken off `state`'s list, to be answered `gone`.
pub(super) fn take_waits_of(state: &PresentationState, lease: LeaseId) -> Vec<PendingWait> {
    let mut waits = state.agent_waits.borrow_mut();
    let (taken, kept) = std::mem::take(&mut *waits)
        .into_iter()
        .partition(|wait: &PendingWait| wait.lease == lease);
    *waits = kept;
    taken
}

/// Whether `condition` reads settledness anywhere in it.
fn reads_settled(condition: &Condition) -> bool {
    match condition {
        Condition::Settled => true,
        Condition::All(parts) | Condition::Any(parts) => parts.iter().any(reads_settled),
        _ => false,
    }
}
