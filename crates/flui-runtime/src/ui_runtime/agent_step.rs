//! One step of an act that sends input more than once (ADR-0400 §2): the input it queues and
//! waits for before it looks at the window again. A scroll's search turns the wheel a step at a
//! time ([`agent_scroll`](super::agent_scroll)); an act that types taps its field first
//! ([`agent_typing`](super::agent_typing)).

use flui_protocol::{act::ActOutcome, error::ErrorObject, snapshot::Snapshot, tree::ElementRef};
use flui_view::dev_agent::AgentAnswer;

use super::agent::{self, AgentError, ReplySender};
use super::agent_held::AttemptContext;
use super::agent_input::{Injecting, InjectionId};
use super::agent_lease::InputThrough;
use crate::input_lowering::Script;

/// The input under way, and its answer.
pub(super) struct Step {
    /// `None` when the window's queue refused it, which its answer says.
    injection: Option<InjectionId>,
    answer: AgentAnswer<ActOutcome>,
}

/// Where a step stands at an attempt of its act.
pub(super) enum StepProgress {
    /// Its input is under way, or the frame that shows it has not passed: the act holds on.
    Waiting,
    /// A frame has passed since its last input.
    Played(Box<ActOutcome>),
    /// Its input failed with this answer.
    Failed(ErrorObject),
    /// The act's deadline came first, and nothing more of the step goes out: `sent` says whether
    /// any of it had, and what it had pressed was let go.
    Stopped { sent: bool },
}

impl Step {
    /// Queue `script`, aimed at `element`, through `through`.
    pub(super) fn queue(
        ctx: &AttemptContext<'_>,
        through: InputThrough,
        script: Script,
        element: Option<ElementRef>,
    ) -> Self {
        let (reply, answer) = flui_view::__runtime::reply_pair::<ActOutcome>();
        // A step's answer reports no element handle: the act's own answer does.
        let reply = ReplySender::new(reply, ctx.window, agent::issued_of(ctx.state), |_, _| {});
        let injecting = Injecting {
            through,
            script,
            element,
            snapshot: Snapshot::None,
            before: None,
            trail: None,
            deadline: Some(ctx.deadline),
            follows: None,
            value_of: None,
        };
        // Past here only the platform's wake runs, before anything is queued.
        ctx.if_panics.set(AgentError::Panicked);
        let injection = ctx.runtime.queue_injection(ctx.state, injecting, reply);
        Self { injection, answer }
    }

    /// Where it stands now. At the act's last attempt a step without its answer is stopped, so
    /// that nothing goes out after the act answers.
    pub(super) fn poll(&mut self, ctx: &mut AttemptContext<'_>) -> StepProgress {
        match self.answer.try_take() {
            Some(Ok(outcome)) => StepProgress::Played(Box::new(outcome)),
            Some(Err(failed)) => StepProgress::Failed(failed),
            None if !ctx.last => StepProgress::Waiting,
            None => StepProgress::Stopped {
                sent: self.injection.is_some_and(|injection| {
                    ctx.runtime.stop_injection(ctx.state, injection, ctx.caught)
                }),
            },
        }
    }
}
