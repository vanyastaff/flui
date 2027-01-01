//! The acts that type (ADR-0400 §2): `element.type_text` and `element.press_keys` with a target.
//!
//! A key and a text go to whatever holds the window's keyboard focus, not to where the act aimed,
//! so an act that types first gives its target the focus and sends nothing until the committed
//! tree says it has it:
//!
//! 1. **The target** is held out for as every gesture's is
//!    ([`agent_gesture`](super::agent_gesture)).
//! 2. **The focus** is left where it is when it is already on the target or under it, so the caret
//!    an earlier call placed stays. Otherwise a text's field is tapped, as a person does, and a
//!    key's target takes its own focus action, whatever path the call names: a tap would press what
//!    the key is about to press. The semantic path focuses by the action both times. An element is
//!    held out for until it offers the action and is never tapped in its place; a point is tapped.
//!    One act of a window moves the focus at a time, and by the action or at a point only once the
//!    input queued before it has played, so acts asked for together each type into their own target;
//!    one kept waiting until its timeout answers that another act had the focus. An act that found
//!    the focus on its target and has not typed yet asks again at each attempt, so a key played
//!    ahead of it that moves the focus on has it focus the target after all.
//! 3. **The check** holds the act until the focus is on one line with the target: on it, under it,
//!    or on the field or control it is part of (the text a field shows is no node that takes keys).
//!    A point has the focus its own tap gave it: the node the focus moved to when nothing but the
//!    tap came to the window since the act read where the focus was, no other input and no
//!    semantics action, or the node a pointer at the point reaches; a move after that is not the
//!    act's. A move the app makes by itself while the tap plays is not told from its answer to the
//!    tap. The tree is asked only while it shows the focus the window has: a move no frame has
//!    drawn yet, by another act of the same boundary or by the app, holds the act for the next
//!    frame. A target that never takes the focus answers `not_actionable` with `focused`, and a text
//!    needs a field that takes it (`editable`). `force` skips neither: the input would go to another
//!    element, or be lost.
//! 4. **The input** goes out in the attempt that passed the check, at a frame boundary with nothing
//!    of the window queued ahead of it, so nothing moves the focus in between. It is that boundary's
//!    one tick: a key it presses is up in a later frame. A text that replaces has the field select
//!    all it holds first, as its own menu does.
//! 5. **The answer** names the target, the journal's entries from the tap on, and what the node
//!    that had the focus then holds.
//!
//! An act that fails after it moved the focus, or ended a field's composition, says so: its effect
//! is `incidental`.

use std::time::Duration;

use flui_platform::text::store::EditCommand;
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::{STEP, gestures};
use flui_protocol::method::{self, Method};
use flui_protocol::snapshot::TreeSnapshot;
use flui_protocol::{
    act::ActOutcome, act::ActionabilityCheck, act::ActionabilityParams, act::FocusPlace,
    act::JournalSpan, input::GestureOptions, input::InputPath, input::PressKeysParams,
    input::TypeMode, input::TypeTextParams, locator::Target, snapshot::Snapshot, tree::ElementId,
    tree::ElementRef,
};

use super::agent::{self, AgentError, IssuedHandles, ReplySender, record_issued_outcome};
use super::agent_gesture::{
    Checks, Forms, GestureTarget, Readiness, answer, deadline_of, focus_by_action, focusing_tap,
    no_point, readiness, takes_semantic_path,
};
use super::agent_held::{Attempt, AttemptContext, HeldAct, Holding};
use super::agent_input::{self, Injecting};
use super::agent_journal;
use super::agent_lease::{InputThrough, hold};
use super::agent_serve::{Answer, Serve, ServeContext};
use super::agent_step::{Step, StepProgress};
use super::agent_trail::ActTrail;
use crate::input_lowering::Script;
use crate::presentation::PresentationState;

/// How long past its deadline an act that has just moved the focus waits to see it there: the
/// frame that shows the tap or ran the action, and the next, whose boundary the check is at.
const FOCUS_SHOWS: u32 = 2;

/// `element.type_text`, or `element.press_keys` with a target, held until its input goes out.
pub(super) struct TypingAct {
    target: GestureTarget,
    checks: Checks,
    /// Whose held input it types through.
    through: InputThrough,
    by: FocusBy,
    entry: Entry,
    /// Taken as the input goes out, once.
    script: Option<Script>,
    snapshot: Snapshot,
    /// The tree before the act did anything, for a delta reading.
    before: Option<TreeSnapshot>,
    /// Set once the target was ready and the focus was moved to it, or found there: found there, the
    /// next attempt asks again.
    focusing: Option<Focusing>,
    /// The act was given the frame whose boundary its input goes out at, which it is given once.
    waited: bool,
}

/// How the act gives its target the focus.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FocusBy {
    /// A tap.
    Tap,
    /// The target's focus action, which it is held out for; a point, which offers none, is
    /// tapped.
    Action,
}

/// What the act types.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Entry {
    Text(TypeMode),
    Keys,
}

/// The act once its target was ready.
struct Focusing {
    /// The target.
    on: FocusOn,
    /// The tap that moves the focus, until it has played.
    tap: Option<Step>,
    /// The act has done something in the window: a tap that has begun or the action moved the
    /// focus, or the field was asked to end its composition.
    acted: bool,
    /// Where the act began in the application's trail: what the focus it moves runs is its own.
    trail: Option<ActTrail>,
    /// The journal's entries of the tap.
    observed: Option<JournalSpan>,
}

/// What the act gives the focus to, once its target was ready.
#[derive(Clone, Copy)]
enum FocusOn {
    Element(ElementRef),
    /// A point, which names no element.
    Point {
        at: LogicalPoint,
        /// The node that held the focus before the tap.
        before: Option<ElementId>,
        /// What had come to the window then.
        since: Movers,
        /// The node the tap left the focus on, once a frame showed it: a move of the focus after
        /// that, by a key or by the app, is not the act's.
        landed: Option<ElementId>,
    },
}

/// How much of what may move the focus, besides an act's own tap, had come to a window.
#[derive(Clone, Copy)]
struct Movers {
    /// The journal's last entry.
    input: u64,
    /// The semantics actions, an agent's or an assistive technology's.
    actions: u64,
}

impl Movers {
    fn of(state: &PresentationState) -> Self {
        Self {
            input: agent_journal::last_seq(state),
            actions: state.semantics_actions.get(),
        }
    }

    /// Whether anything has come since but the entries `tap` of the act's own.
    fn came_since(self, state: &PresentationState, tap: Option<JournalSpan>) -> bool {
        state.semantics_actions.get() != self.actions
            || agent_journal::may_have_moved_focus_since(state, self.input, tap)
    }
}

impl FocusOn {
    const fn element(self) -> Option<ElementRef> {
        match self {
            Self::Element(element) => Some(element),
            Self::Point { .. } => None,
        }
    }
}

impl TypingAct {
    /// Whether the act has begun to give its target the focus.
    pub(super) fn moves_focus(&self) -> bool {
        self.focusing.is_some()
    }

    /// One attempt: move the focus once the target is ready, and type once the focus is there.
    pub(super) fn attempt(
        &mut self,
        ctx: &mut AttemptContext<'_>,
        reply: &ReplySender<ActOutcome>,
    ) -> Attempt {
        // Input played since may have moved a focus the act only found.
        let mut focusing = match self.focusing.take().filter(Focusing::has_asked) {
            Some(focusing) => focusing,
            None => match self.focus(ctx) {
                Ok(focusing) => focusing,
                Err(NotFocused::Yet(why)) if ctx.last => return answer(reply, Err(why)),
                Err(NotFocused::Yet(_)) => return Attempt::Hold,
                Err(NotFocused::Never(why)) => return answer(reply, Err(why)),
            },
        };
        focusing.arm(ctx);
        let typed = self.type_into(ctx, reply, &mut focusing);
        match typed {
            Ok(()) => Attempt::Done,
            Err(NotFocused::Yet(_)) if !ctx.last => {
                self.focusing = Some(focusing);
                Attempt::Hold
            }
            Err(NotFocused::Yet(why) | NotFocused::Never(why)) => {
                answer(reply, Err(focusing.failed(why)))
            }
        }
    }

    /// Give the target the focus once it is ready, or leave the focus where it is when the target
    /// has it.
    fn focus(&mut self, ctx: &mut AttemptContext<'_>) -> Result<Focusing, NotFocused> {
        let (element, aim) = match readiness(ctx, &self.target, self.checks) {
            Readiness::Ready(element, aim) => (element, aim),
            Readiness::NotYet(why) => return Err(NotFocused::Yet(why)),
            Readiness::Failed(why) => return Err(NotFocused::Never(why)),
        };
        if ctx.focus_taken {
            return Err(NotFocused::Yet(AgentError::FocusTaken));
        }
        if !agent::focus_is_drawn(ctx.state) {
            // Where the focus is, and whether to move it, is not known yet.
            return Err(NotFocused::Yet(AgentError::InputTimedOut));
        }
        let stands = element
            .map(|element| agent::focus_against(ctx.state, element.element))
            .transpose()
            .map_err(NotFocused::Never)?;
        let on = match (element, &self.target) {
            (Some(element), _) => FocusOn::Element(element),
            (None, GestureTarget::Point(at)) => {
                if agent_input::is_busy(ctx.state) {
                    // What plays before the tap may move the focus, and the tap did not.
                    return Err(NotFocused::Yet(AgentError::InputTimedOut));
                }
                FocusOn::Point {
                    at: *at,
                    before: agent::focused_element(ctx.state).map_err(NotFocused::Never)?,
                    since: Movers::of(ctx.state),
                    landed: None,
                }
            }
            (None, _) => unreachable!("BUG: only a point is ready without an element"),
        };
        self.before =
            agent::tree_before(ctx.state, ctx.window, self.snapshot).map_err(NotFocused::Never)?;
        let mut focusing = Focusing {
            on,
            tap: None,
            trail: ActTrail::begin(ctx.state),
            acted: false,
            observed: None,
        };
        let found = stands.is_some_and(|stands| stands.place == FocusPlace::Within);
        match (element, stands) {
            _ if found => {}
            (Some(element), Some(stands)) if self.by == FocusBy::Action => {
                let taken = if stands.offers_focus {
                    if agent_input::is_busy(ctx.state) {
                        // The keys queued before this act go to what has the focus now.
                        return Err(NotFocused::Yet(AgentError::InputTimedOut));
                    }
                    // Nothing was done where it refuses: it is asked again on the next attempt.
                    focus_by_action(ctx, element).map_err(NotFocused::Never)?
                } else {
                    false
                };
                if taken {
                    extend(ctx, STEP * FOCUS_SHOWS);
                    focusing.acted = true;
                } else if stands.on_line().is_none() {
                    return Err(NotFocused::Yet(unmet(ActionabilityCheck::Focused)));
                }
            }
            _ => {
                let aim = aim.ok_or_else(|| NotFocused::Yet(no_point()))?;
                let tap = focusing_tap(ctx, aim).map_err(NotFocused::Never)?;
                extend(ctx, tap.plays_within().saturating_add(STEP * FOCUS_SHOWS));
                focusing.tap = Some(Step::queue(ctx, self.through, tap, element));
            }
        }
        if !focusing.has_asked() && !std::mem::replace(&mut self.waited, true) {
            extend(ctx, STEP * FOCUS_SHOWS);
        }
        Ok(focusing)
    }

    /// Send the input once the focus is on the target.
    fn type_into(
        &mut self,
        ctx: &mut AttemptContext<'_>,
        reply: &ReplySender<ActOutcome>,
        focusing: &mut Focusing,
    ) -> Result<(), NotFocused> {
        focusing.poll_tap(ctx)?;
        let focused = focusing.focused(ctx)?;
        let text_input = ctx.state.text_input();
        if matches!(self.entry, Entry::Text(_)) && !text_input.has_client() {
            return Err(NotFocused::Yet(unmet(ActionabilityCheck::Editable)));
        }
        let Some(frame) = ctx.boundary.filter(|_| !agent_input::is_busy(ctx.state)) else {
            // The input would go out later than this, when the focus may be elsewhere.
            return Err(NotFocused::Yet(AgentError::InputTimedOut));
        };
        if self.entry == Entry::Text(TypeMode::Replace) {
            if text_input.is_transaction_open() {
                // The field composes on until the platform's own edit is over.
                return Err(NotFocused::Yet(AgentError::InputTimedOut));
            }
            focusing.acted = true;
            // The field's listeners are app code.
            focusing.arm(ctx);
            // A field composes until its input method ends it, and selects nothing meanwhile.
            text_input.complete_composition();
            if !text_input.perform_edit_command(EditCommand::SelectAll) {
                return Err(NotFocused::Never(AgentError::NotSupported {
                    capability: method::ElementTypeText::NAME,
                    reason: "the field does not select all it holds, so its text cannot be \
                             replaced: ask for `insert`",
                }));
            }
            // One of them may have moved the focus.
            focusing.focused(ctx)?;
        }
        let injecting = Injecting {
            through: self.through,
            script: self.script.take().expect("BUG: an act types once"),
            element: focusing.on.element(),
            snapshot: self.snapshot,
            before: self.before.take(),
            trail: focusing.trail.take(),
            deadline: Some(ctx.deadline),
            follows: focusing.observed,
            value_of: Some(focused),
        };
        ctx.runtime
            .play_injection(ctx.state, injecting, reply.clone(), frame, ctx.caught);
        Ok(())
    }
}

impl Focusing {
    /// Whether the act asked for the focus, by a tap or the action: one that only found it there
    /// has done nothing in the window.
    fn has_asked(&self) -> bool {
        self.acted || self.tap.is_some()
    }

    /// A panic from here on answers what the act has done so far.
    fn arm(&self, ctx: &AttemptContext<'_>) {
        ctx.if_panics.set(self.failed(AgentError::Panicked));
    }

    /// The answer of the act `why` ends now, before its input went out.
    fn failed(&self, why: AgentError) -> AgentError {
        if self.acted {
            AgentError::AfterFocus(Box::new(why))
        } else {
            why
        }
    }

    /// Wait for the tap that moves the focus, if there is one, to play.
    fn poll_tap(&mut self, ctx: &mut AttemptContext<'_>) -> Result<(), NotFocused> {
        let Some(tap) = &mut self.tap else {
            return Ok(());
        };
        match tap.poll(ctx) {
            StepProgress::Waiting => Err(NotFocused::Yet(AgentError::InputTimedOut)),
            StepProgress::Stopped { sent } => {
                self.acted = sent;
                Err(NotFocused::Never(AgentError::InputTimedOut))
            }
            StepProgress::Failed(failed) => {
                // An effect on it says part of the tap went out.
                self.acted = failed.effect.is_some();
                Err(NotFocused::Never(AgentError::InputFailed(failed)))
            }
            StepProgress::Played(tapped) => {
                self.tap = None;
                self.acted = true;
                self.observed = tapped.observed;
                self.arm(ctx);
                Ok(())
            }
        }
    }

    /// The node that holds the focus, once it is on the target.
    fn focused(&mut self, ctx: &mut AttemptContext<'_>) -> Result<ElementId, NotFocused> {
        let unfocused = || NotFocused::Yet(unmet(ActionabilityCheck::Focused));
        if !agent::focus_is_drawn(ctx.state) {
            return Err(unfocused());
        }
        match &mut self.on {
            FocusOn::Element(element) => match agent::focus_against(ctx.state, element.element) {
                Ok(stands) => stands.on_line().ok_or_else(unfocused),
                // The focus changed what the target shows, and its node with it.
                Err(AgentError::NodeNotFound { .. }) => Err(unfocused()),
                Err(error) => Err(NotFocused::Never(error)),
            },
            FocusOn::Point {
                at,
                before,
                since,
                landed,
            } => {
                let focused = agent::focused_element(ctx.state)
                    .map_err(NotFocused::Never)?
                    .ok_or_else(unfocused)?;
                let holds = match *landed {
                    Some(landed) => landed == focused,
                    // What came beside the tap may be what moved the focus.
                    None => {
                        (*before != Some(focused) && !since.came_since(ctx.state, self.observed))
                            || reaches(ctx, focused, *at)?
                    }
                };
                if !holds {
                    return Err(unfocused());
                }
                *landed = Some(focused);
                Ok(focused)
            }
        }
    }
}

/// Whether a pointer at `at` reaches `element`, by the check every gesture's target passes: what
/// covers the element there takes the tap, and the element none of it.
fn reaches(
    ctx: &mut AttemptContext<'_>,
    element: ElementId,
    at: LogicalPoint,
) -> Result<bool, NotFocused> {
    let mut params = ActionabilityParams::new(ElementRef::new(ctx.window, element));
    params.point = Some(at);
    agent::actionability(ctx.state, ctx.window, &params, ctx.caught)
        .map(|read| read.reading.facts.receives)
        .map_err(|error| match error {
            AgentError::RenderTreeBusy | AgentError::TreeBusy(_) => NotFocused::Yet(error),
            error => NotFocused::Never(error),
        })
}

/// Why the act does not type now.
enum NotFocused {
    /// Not yet: the act holds on, and answers this at its last attempt.
    Yet(AgentError),
    /// Never: the answer.
    Never(AgentError),
}

fn unmet(failed: ActionabilityCheck) -> AgentError {
    AgentError::NotActionable {
        failed,
        covered_by: None,
    }
}

/// Keep the act at least `more` from now, which its focus takes to show: an act whose target turned
/// ready at its last attempt still types, and input under way plays past the deadline.
fn extend(ctx: &mut AttemptContext<'_>, more: Duration) {
    let until = ctx.now.checked_add(more).unwrap_or(ctx.now);
    ctx.deadline = ctx.deadline.max(until);
    ctx.last = ctx.now >= ctx.deadline;
}

/// Hold `entry`'s act until `target` has the focus, then send `script`.
fn hold_typing(
    ctx: &mut ServeContext<'_, ActOutcome, hold::Input>,
    target: &Target,
    options: &GestureOptions,
    entry: Entry,
    script: Script,
) -> Answer<ActOutcome> {
    let via = options.via.unwrap_or_default();
    if via.require && via.prefer == InputPath::Semantic {
        return Answer::Now(Err(AgentError::NotSupported {
            capability: "semantic_input",
            reason: "text and keys have no semantics action that does the same",
        }));
    }
    let semantic = match takes_semantic_path(options, Forms::Both) {
        Ok(semantic) => semantic,
        Err(error) => return Answer::Now(Err(error)),
    };
    // A person focuses a field by a tap on it, and a tap on what keys go to would press it.
    let by = match entry {
        _ if semantic => FocusBy::Action,
        Entry::Keys => FocusBy::Action,
        Entry::Text(_) => FocusBy::Tap,
    };
    let target = match GestureTarget::try_new(target, ctx.window) {
        Ok(target) => target,
        Err(error) => return Answer::Now(Err(error)),
    };
    let act = TypingAct {
        target,
        through: ctx.held.through(),
        checks: if options.force {
            Checks::Attached
        } else {
            Checks::All
        },
        by,
        entry,
        script: Some(script),
        snapshot: options.snapshot,
        before: None,
        focusing: None,
        waited: false,
    };
    let deadline = deadline_of(ctx.state.clock().now(), options);
    let held = HeldAct::new(deadline, ctx.lease, Holding::Typing(act), ctx.park());
    ctx.runtime
        .hold_act(ctx.state, held, &ctx.if_panics, &mut ctx.caught);
    Answer::Later
}

impl Serve for method::ElementTypeText {
    type Hold = hold::Input;

    fn record(outcome: &ActOutcome, issued: &mut IssuedHandles) {
        record_issued_outcome(outcome, issued);
    }

    fn serve(
        ctx: &mut ServeContext<'_, ActOutcome, hold::Input>,
        params: TypeTextParams,
    ) -> Answer<ActOutcome> {
        let text = match agent_input::lower(&gestures::text(&params.text)) {
            Ok(text) => text,
            Err(error) => return Answer::Now(Err(error)),
        };
        let entry = Entry::Text(params.mode);
        hold_typing(ctx, &params.target, &params.options, entry, text)
    }
}

impl Serve for method::ElementPressKeys {
    type Hold = hold::Input;

    fn record(outcome: &ActOutcome, issued: &mut IssuedHandles) {
        record_issued_outcome(outcome, issued);
    }

    /// Focuses the target when there is one, then presses each chord; with none, the keys go to
    /// whatever holds the window's focus, at once.
    fn serve(
        ctx: &mut ServeContext<'_, ActOutcome, hold::Input>,
        params: PressKeysParams,
    ) -> Answer<ActOutcome> {
        let keys = gestures::chords(&params.keys)
            .map_err(|error| AgentError::UnplayableInput(error.to_string()))
            .and_then(|sequence| agent_input::lower(&sequence));
        let keys = match keys {
            Ok(keys) => keys,
            Err(error) => return Answer::Now(Err(error)),
        };
        if let Some(target) = &params.target {
            return hold_typing(ctx, target, &params.options, Entry::Keys, keys);
        }
        if let Err(error) = takes_semantic_path(&params.options, Forms::Synthetic) {
            return Answer::Now(Err(error));
        }
        let through = ctx.held.through();
        let before = match agent::tree_before(ctx.state, ctx.window, params.options.snapshot) {
            Ok(before) => before,
            Err(error) => return Answer::Now(Err(error)),
        };
        let injecting = Injecting {
            through,
            script: keys,
            element: None,
            snapshot: params.options.snapshot,
            before,
            trail: None,
            deadline: Some(deadline_of(ctx.state.clock().now(), &params.options)),
            follows: None,
            value_of: None,
        };
        ctx.runtime
            .queue_injection(ctx.state, injecting, ctx.park());
        Answer::Later
    }
}
