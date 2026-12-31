//! The acts an agent asked a window for that hold out at its frame boundaries (ADR-0400 §2): a
//! gesture waiting for its target to turn actionable, an act that types waiting for the focus, a
//! scroll searching for an element.
//!
//! A presentation's [`HeldActs`] is the one owner of every act it holds. An act is attempted when
//! it arrives, then at each frame boundary ([`UiRuntime::advance_held_acts`], which the frame path
//! reaches through `AgentSide`), and, in a window that draws no frame, at an owner turn without a
//! frame once its deadline has passed, so such a window still answers it; a window that draws
//! leaves its overdue acts to its next frame ([`Frameless`]). While any act is held the window asks
//! for frames: stability is a fact about two frames.
//!
//! The deadline is the act's own timeout, on the presentation's clock, moved on once by an act that
//! types for the time its focus takes to show, and it wakes the owner
//! ([`UiRuntime::next_held_act_deadline`]). An attempt at or past it is the last: it performs the
//! act if the target passed on that frame, and otherwise answers why it never did. The act is
//! dropped as it is answered, so nothing it would have sent goes out after its answer. The input
//! it queues carries the deadline, so the act is answered by it whether or not a frame plays the
//! input ([`UiRuntime::expire_act_input`]), and so does the reading the act owes once its input
//! played; the reading a semantics action owes has a deadline of its own, counted from when it ran
//! ([`UiRuntime::expire_act_reads`]). Their deadlines wake the owner too.
//!
//! Every exit answers once and leaves nothing held: performed (the act hands its reply to what
//! answers it: the injection, or the reading a semantics action owes), refused, timed out, the
//! presentation closing (`gone`), the lease it was asked through let go (`gone`), and a panic in
//! app code an attempt reached (the reply is sent before the panic continues). An act nobody awaits
//! any more is dropped unanswered, as a wait is. A presentation holds at most [`MAX_HELD_ACTS`].

use flui_foundation::panic::FirstPanic;
use flui_protocol::{act::ActOutcome, dialog::DialogId, tree::WindowId};
use flui_view::__runtime::LeaseId;
use web_time::Instant;

use super::UiRuntime;
use super::agent::{AgentError, ReplySender, send_reply, window_of};
use super::agent_gesture::GestureAct;
use super::agent_scroll::ScrollSearch;
use super::agent_serve::PanicAnswer;
use super::agent_typing::TypingAct;
use crate::presentation::PresentationState;

/// The most acts one presentation holds at once. An act past it is refused with
/// [`AgentError::TooManyActs`], never dropped silently or in place of an older one.
pub(crate) const MAX_HELD_ACTS: usize = 64;

/// The acts one presentation holds. Owner thread only.
#[derive(Default)]
pub(crate) struct HeldActs {
    acts: Vec<HeldAct>,
}

/// One held act: what it holds out for, until when, and where its answer goes.
pub(crate) struct HeldAct {
    /// On the presentation's clock.
    deadline: Instant,
    /// The driver lease it was asked through: the lease's end
    /// answers it `gone`, whether or not it injects.
    lease: LeaseId,
    reply: ReplySender<ActOutcome>,
    holding: Holding,
}

/// What a held act holds out for.
pub(super) enum Holding {
    /// A gesture, for its target to turn actionable.
    Gesture(GestureAct),
    /// `element.type_text`, or `element.press_keys` with a target, for the focus to be on it.
    Typing(TypingAct),
    /// `element.scroll_until_visible`, for its element to show under the scrollable.
    Scroll(Box<ScrollSearch>),
}

/// What one attempt at a held act came to.
pub(super) enum Attempt {
    /// Not yet: the act holds on to the next attempt.
    Hold,
    /// Answered, or handed to what answers it.
    Done,
}

/// What an attempt works with: the window, its clock, and where a panic's answer and a caught
/// panic go.
pub(super) struct AttemptContext<'a> {
    pub(super) runtime: &'a UiRuntime,
    pub(super) state: &'a PresentationState,
    pub(super) window: WindowId,
    /// The presentation's clock, now.
    pub(super) now: Instant,
    /// The act's deadline, which the input it queues carries. An act may move it on.
    pub(super) deadline: Instant,
    /// The time of the frame whose boundary the attempt is at, which input sent at it starts at;
    /// `None` between frames.
    pub(super) boundary: Option<Instant>,
    /// Another held act is giving its own target the keyboard focus, or waits to see it there.
    pub(super) focus_taken: bool,
    /// The deadline has passed: the attempt is the last.
    pub(super) last: bool,
    /// The driver lease the act was asked through, whose end answers a reading it parks.
    pub(super) lease: LeaseId,
    /// What a panic answers, as far as the attempt has got.
    pub(super) if_panics: &'a PanicAnswer,
    /// A panic a step caught and handed back instead of unwinding (the hit-test's): resumed once
    /// the act is answered.
    pub(super) caught: &'a mut FirstPanic,
}

impl HeldAct {
    /// An act holding out for `holding` until `deadline`, asked through `lease`, answered at
    /// `reply`.
    pub(super) fn new(
        deadline: Instant,
        lease: LeaseId,
        holding: Holding,
        reply: ReplySender<ActOutcome>,
    ) -> Self {
        Self {
            deadline,
            lease,
            reply,
            holding,
        }
    }

    /// Whether the act has begun to give its target the keyboard focus, which one act has at a
    /// time: two that type at once would take it from each other.
    fn moves_focus(&self) -> bool {
        matches!(&self.holding, Holding::Typing(act) if act.moves_focus())
    }

    /// Whether anyone can still take the answer.
    fn is_awaited(&self) -> bool {
        self.reply.is_awaited()
    }

    /// The window closed before the act ended.
    pub(crate) fn abandon(self) {
        send_reply(&self.reply, None, Err(AgentError::PresentationGone));
    }

    /// The window opened a dialog before the act ended.
    pub(super) fn under_a_dialog(self, dialog: DialogId) {
        let under = AgentError::UnderADialog { dialog };
        let refused = if self.moves_focus() {
            AgentError::AfterFocus(Box::new(under))
        } else {
            under
        };
        send_reply(&self.reply, None, Err(refused));
    }

    /// The lease the act was asked through was let go before the act ended.
    pub(crate) fn lease_ended(self) {
        send_reply(&self.reply, None, Err(AgentError::LeaseEnded));
    }

    /// One attempt in `ctx`'s window: the act back while it holds on.
    fn attempt(mut self, ctx: &mut AttemptContext<'_>) -> Option<Self> {
        ctx.deadline = self.deadline;
        ctx.last = ctx.now >= self.deadline;
        let attempt = match &mut self.holding {
            Holding::Gesture(gesture) => gesture.attempt(ctx, &self.reply),
            Holding::Typing(typing) => typing.attempt(ctx, &self.reply),
            Holding::Scroll(search) => search.attempt(ctx, &self.reply),
        };
        self.deadline = ctx.deadline;
        match attempt {
            Attempt::Hold => Some(self),
            Attempt::Done => None,
        }
    }
}

impl HeldActs {
    /// Every act, to be answered that the window is gone.
    pub(crate) fn abandon(&mut self) -> Vec<HeldAct> {
        std::mem::take(&mut self.acts)
    }

    /// The acts asked through one of `leases`, which were let go, to be answered so.
    pub(super) fn forget(&mut self, leases: &[LeaseId]) -> Vec<HeldAct> {
        let (dropped, kept) = std::mem::take(&mut self.acts)
            .into_iter()
            .partition(|act| leases.contains(&act.lease));
        self.acts = kept;
        dropped
    }

    /// Whether an act asked through `lease` is held, whether or not anyone awaits it.
    pub(super) fn holds_for(&self, lease: LeaseId) -> bool {
        self.acts.iter().any(|act| act.lease == lease)
    }

    /// The earliest deadline that wakes the owner: every act's, a scroll's whose step is under
    /// way included, since the pass at the deadline answers it whether or not a frame comes.
    fn next_deadline(&self) -> Option<Instant> {
        self.acts.iter().map(|act| act.deadline).min()
    }
}

/// Which held acts an attempt pass reaches, and whose overdue obligations it answers.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Pass {
    /// The boundary of the frame drawn at this time: every act, in every window.
    Boundary(Instant),
    /// An owner turn without a frame: the acts whose deadline has passed, in the windows the
    /// turn answers ([`Frameless::answers`]).
    Expired(Frameless),
}

impl Pass {
    /// Whether this pass answers the obligations of `state`'s acts whose deadline passed.
    pub(super) fn answers(self, runtime: &UiRuntime, state: &PresentationState) -> bool {
        match self {
            Self::Boundary(_) => true,
            Self::Expired(turn) => turn.answers(runtime, state),
        }
    }
}

/// What an owner turn without a frame comes before, which decides the windows whose overdue
/// obligations (a held act, the input it queued, the reading it owes) it answers.
///
/// An obligation of a window that draws is answered by that window's next frame, at or past its
/// deadline: the boundary makes a held act's last attempt and starts the input it queues, input due
/// to end is cut after the boundary's input went on, and the frame's end takes the reading owed.
/// A host's wake drains its inbox before it decides whether to frame
/// ([`UiRuntime::drain_owner_inbox`]), and a window that draws has asked for that frame, so the
/// drain leaves the window's obligations to it, as the headless host's frames, which run no
/// drain, do. A window that draws no frame (hidden or covered, or the runtime runs none) has its
/// obligations answered by the turn at their deadline, which wakes the owner.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Frameless {
    /// The drain that opens a host's wake, which the wake's frame follows in a window that draws.
    BeforeFrame,
    /// A turn that runs no frame ([`UiRuntime::pump_background`]): every window.
    NoFrame,
}

impl Frameless {
    /// Whether this turn answers the overdue obligations of `state`'s acts.
    pub(super) fn answers(self, runtime: &UiRuntime, state: &PresentationState) -> bool {
        match self {
            Self::BeforeFrame => !runtime.draws_agent_frames(state),
            Self::NoFrame => true,
        }
    }
}

impl UiRuntime {
    /// Hold `act` in `state`'s window: refused when the window holds [`MAX_HELD_ACTS`] already,
    /// before anything of it runs; otherwise attempted at once, in the serving turn, and held
    /// when it holds on. A panic in the attempt continues into the serving turn's containment,
    /// which answers `if_panics`; one the hit-test caught is left in `caught`.
    ///
    /// The frames a held act asks for are asked for before the attempt: the wake reaches the
    /// platform, user code, and one that panics has held and queued nothing, so the serving
    /// turn's answer to it is true. Nothing that runs code this module does not own comes after
    /// the act is held.
    pub(super) fn hold_act(
        &self,
        state: &PresentationState,
        act: HeldAct,
        if_panics: &PanicAnswer,
        caught: &mut FirstPanic,
    ) {
        // Acts nobody takes any more hold no place against the limit.
        let (held, focus_taken) = {
            let mut acts = state.agent_acts.borrow_mut();
            acts.acts.retain(HeldAct::is_awaited);
            (acts.acts.len(), acts.acts.iter().any(HeldAct::moves_focus))
        };
        if held >= MAX_HELD_ACTS {
            send_reply(&act.reply, None, Err(AgentError::TooManyActs));
            return;
        }
        if_panics.set(AgentError::Panicked);
        self.request_agent_frame_for(state);
        let now = state.clock().now();
        let mut ctx = AttemptContext {
            runtime: self,
            state,
            window: window_of(state.id()),
            now,
            deadline: now,
            last: false,
            boundary: None,
            focus_taken,
            lease: act.lease,
            if_panics,
            caught,
        };
        if let Some(act) = act.attempt(&mut ctx) {
            state.agent_acts.borrow_mut().acts.push(act);
        }
    }

    /// Attempt the held acts `pass` reaches in every window. An attempt that panics in app code
    /// answers its own act; the answer and each window's wake run contained, and the first panic
    /// of any of them continues once every window's acts are put back.
    pub(super) fn advance_held_acts(&self, pass: Pass) {
        let mut first = FirstPanic::new();
        for state in self.presentations.iter() {
            if state.agent_acts.borrow().acts.is_empty() || !pass.answers(self, state) {
                continue;
            }
            let now = state.clock().now();
            let acts = std::mem::take(&mut state.agent_acts.borrow_mut().acts);
            let mut keep = Vec::with_capacity(acts.len());
            let mut acts = acts.into_iter();
            while let Some(act) = acts.next() {
                // Nobody takes this answer any more: the act goes, and nothing of it is sent.
                if !act.is_awaited() {
                    continue;
                }
                if matches!(pass, Pass::Expired(_)) && now < act.deadline {
                    keep.push(act);
                    continue;
                }
                // An act before it in this pass may have opened a dialog.
                if let Some(dialog) = self.dialog_over(state) {
                    first.contain(|| act.under_a_dialog(dialog));
                    continue;
                }
                let focus_taken = keep.iter().chain(acts.as_slice()).any(HeldAct::moves_focus);
                let reply = act.reply.clone();
                let if_panics = PanicAnswer::new(AgentError::Panicked);
                let mut caught = FirstPanic::new();
                let mut attempted = FirstPanic::new();
                let kept = attempted.contain(|| {
                    let mut ctx = AttemptContext {
                        runtime: self,
                        state,
                        window: window_of(state.id()),
                        now,
                        deadline: now,
                        last: false,
                        boundary: match pass {
                            Pass::Boundary(at) => Some(at),
                            Pass::Expired(_) => None,
                        },
                        focus_taken,
                        lease: act.lease,
                        if_panics: &if_panics,
                        caught: &mut caught,
                    };
                    act.attempt(&mut ctx)
                });
                first.absorb(caught);
                first.absorb(attempted);
                match kept {
                    Some(Some(act)) => keep.push(act),
                    Some(None) => {}
                    // The attempt consumed the act; the reply kept apart answers it, behind the
                    // attempt's panic.
                    None => {
                        let failure = if_panics.into_failure();
                        first.contain(|| send_reply(&reply, None, Err(failure)));
                    }
                }
            }
            // Acts held while this ran (none can be, on the owner) stay behind the old ones.
            let holding = {
                let mut held = state.agent_acts.borrow_mut();
                keep.append(&mut held.acts);
                held.acts = keep;
                !held.acts.is_empty()
            };
            if holding {
                first.contain(|| self.request_agent_frame_for(state));
            }
        }
        first.resume();
    }

    /// The earliest deadline of an act on a window that is not closing, on the presentations'
    /// clocks: a held act's, that of the input an act queued that has not played yet
    /// ([`UiRuntime::expire_act_input`]), and that of the reading an act owes once its input
    /// played ([`UiRuntime::expire_act_reads`]), so an act is answered by it whether or not its
    /// window draws.
    pub(super) fn next_held_act_deadline(&self) -> Option<Instant> {
        self.presentations
            .iter()
            .filter(|presentation| !presentation.closing_requested.get())
            .filter_map(|presentation| {
                let held = presentation.agent_acts.borrow().next_deadline();
                let queued = Self::next_act_input_deadline(presentation);
                let read = Self::next_act_read_deadline(presentation);
                held.into_iter().chain(queued).chain(read).min()
            })
            .min()
    }
}
