//! The owner's side of the development agent (ADR-0095 §3, ADR-0239): the port a presentation's
//! [`AgentWindow`] calls through, and the owner's halves of what it asks.
//!
//! [`UiRuntime::dev_agent_window`] vends a presentation's [`AgentWindow`]. Its port never
//! touches a tree: it enqueues one command on the UI runtime's bounded inbox, and the owner
//! answers at its next drain, a frame boundary ([`agent_serve`](super::agent_serve)). A read
//! reflects the last committed frame's semantics; an action reaches the same handler an
//! assistive technology's does, through `PresentationState::dispatch_semantics_action`.
//!
//! While any clone of the window is alive the presentation collects semantics (one
//! [`SemanticsHandle`] they share), so the tree an agent reads is the tree assistive technology
//! is published. Dropping the last clone lets collection stop on the next frame; a request still
//! unanswered does not keep it on.

use flui_foundation::ShortSort as _;
use rustc_hash::FxHashMap;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Weak};

use crate::input_lowering::LoweringError;
use crate::renderer_binding::ViewHitTest;
use flui_foundation::geometry::{AxisDirection, Point, Rect};
use flui_foundation::panic::FirstPanic;
use flui_foundation::sync::CrossThreadMutex;
use flui_foundation::trail::{Trail, WindowTrail};
use flui_foundation::{PresentationId, RenderId};
use flui_protocol::input::STEP;
use flui_protocol::method::{self, Method as _};
use flui_protocol::{
    act::ActOutcome, act::ActionRequest, act::ActionabilityCheck, act::ActionabilityParams,
    act::Effect, act::EffectKind, act::EffectUnit, arguments::WrongArguments, dialog::DialogId,
    error::ErrorCode, error::ErrorObject, error::HandleKind, error::Retry, geometry::LogicalPoint,
    geometry::LogicalRect, input::Direction, input::InputPath, inspect::InspectHandle,
    locator::Ambiguity, locator::DerivedLocator, locator::LocateParams, locator::Locator,
    locator::Matches, locator::Pick, locator::STRICT_CANDIDATES, locator::resolve_strict,
    session::ClientRole, snapshot::DELTA_NODES, snapshot::SNAPSHOT_NODES, snapshot::Snapshot,
    snapshot::SnapshotReading, snapshot::TreeSnapshot, tree::ElementId, tree::ElementRef,
    tree::ReadQuery, tree::Tree, tree::WindowId, wait::WaitOutcome, wire::ActionName,
};
use flui_rendering::constraints::GrowthDirection;
use flui_rendering::pipeline::PipelineOwner;
use flui_semantics::{
    ActionOutcome, FocusReading, Placement, SemanticsActionError, SemanticsOwner, WireActionError,
    WireLocateError, WireReadError,
};
use flui_view::__runtime::{AgentPort, LeaseId, Reply, WindowCall};
use flui_view::dev_agent::{AgentWindow, WindowLease};
use web_time::Instant;

use super::UiRuntime;
use super::agent_serve::PanicAnswer;
use super::agent_trail::ActTrail;
use super::commands::{CommandSendError, UiCommand, UiCommandSender};
use crate::presentation::PresentationState;
use crate::semantics_host::SemanticsHandle;

/// Why an agent's request failed, on the owner. Each variant has its ADR-0080 code and retry
/// advice, and becomes the protocol's error object with [`Self::into_error`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum AgentError {
    /// The UI runtime's inbox is full; retry soon.
    #[error("the ui_runtime's command inbox is full")]
    InboxFull,
    /// The UI runtime is gone, or dropped the command without answering it.
    #[error("the ui_runtime has shut down")]
    RuntimeGone,
    /// No semantics frame has been committed since the agent was vended; one
    /// has been requested.
    #[error("no semantics tree has been committed yet")]
    NoTreeYet,
    /// The presentation the agent addresses has closed.
    #[error("the window has closed")]
    PresentationGone,
    /// The element is not in the tree.
    #[error("element {element} is not in the tree")]
    NodeNotFound {
        /// The element addressed.
        element: ElementId,
        /// Whether this agent's reads ever reported the element: if so it is
        /// gone, if not the handle was never issued to this agent. Exact but
        /// for one bound: once a render slot has shown an agent more than
        /// `IssuedHandles::MAX_RUNS` separate runs of generations, the oldest
        /// gaps between them count as reported.
        issued: bool,
    },
    /// The element does not advertise the action now.
    #[error("element {element} does not offer {action}")]
    ActionUnsupported {
        /// The element addressed.
        element: ElementId,
        /// The action it does not offer.
        action: ActionName,
    },
    /// The element offers no command of the label asked for now.
    #[error("element {element} offers no command of that label; its `commands` are what it offers")]
    CommandUnsupported {
        /// The element addressed.
        element: ElementId,
    },
    /// The element offers several commands of the label asked for, which nothing on the wire tells apart.
    #[error("element {element} offers several commands of that label")]
    CommandAmbiguous {
        /// The element addressed.
        element: ElementId,
    },
    /// The element refuses interaction.
    #[error("element {element} is disabled")]
    Disabled {
        /// The element addressed.
        element: ElementId,
    },
    /// The request is malformed (`set_value` without a value).
    #[error("{reason}")]
    InvalidArgument {
        /// What is wrong with it.
        reason: &'static str,
    },
    /// The operation does not take values the call gives it. No action ran.
    #[error(transparent)]
    WrongArguments(WrongArguments),
    /// The published semantics tree breaks AccessKit's contract.
    #[error("the published semantics tree is malformed")]
    Malformed,
    /// Application code run for the action panicked while the owner served it: a tap region's
    /// callback that heard the activation, or the element's handler. Either may have run in
    /// part, and after a region's panic the handler still ran (ADR-0424 §6); the first panic
    /// continues on the owner thread. Only a handler that runs when invoked reports this: a
    /// widget that defers the work to a later frame (a `GestureDetector`) has answered `Ok` by
    /// then, and a panic there is the frame's.
    #[error("the handler of element {element} panicked")]
    HandlerPanicked {
        /// The element addressed.
        element: ElementId,
    },
    /// The owner panicked while resolving the action, before any handler was
    /// invoked; the panic continues on the owner thread.
    #[error("resolving the action on element {element} panicked")]
    ResolvePanicked {
        /// The element addressed.
        element: ElementId,
    },
    /// A render object panicked in the hit-test at the element's action
    /// point; the panic continues on the owner thread. Nothing reached the
    /// app: a hit-test only reads.
    #[error("the hit-test at element {element} panicked")]
    HitTestPanicked {
        /// The element addressed.
        element: ElementId,
    },
    /// A render object or view panicked while its tree was being read; the panic continues on
    /// the owner thread. A read changes nothing.
    #[error("reading the tree panicked")]
    InspectPanicked,
    /// The presentation already holds as many waits as it admits; one ends before another is
    /// taken.
    #[error("the window already holds as many waits as it admits")]
    TooManyWaits,
    /// The window, or the lease asked through, already holds as many subscriptions as it
    /// admits; one ends (`events.unsubscribe`, or its lease's end) before another is taken.
    #[error("the window already has as many event subscriptions as it admits")]
    TooManySubscriptions,
    /// The UI runtime already holds as many recordings as it admits; one ends (its reader is
    /// dropped, or stops it) before another is taken.
    #[error("the window's runtime already holds as many recordings as it admits")]
    TooManyRecordings,
    /// The runtime cannot start a recording: `reason` says why.
    #[error("{reason}")]
    RecordingRefused {
        /// Why, for people.
        reason: &'static str,
    },
    /// Input is recorded, or a window is emulated, and the call asks for the other: a recording
    /// tells no emulation, so its replay would lay the window out differently (ADR-0605). It
    /// succeeds once the one that stands ends.
    #[error("{reason}")]
    RecordingAndEmulation {
        /// Which one stands, for people.
        reason: &'static str,
    },
    /// The render tree was busy (a layout was in progress) when the hit-test
    /// asked for it; the same call can succeed after the frame.
    #[error("the render tree was busy")]
    RenderTreeBusy,
    /// A tree was in the middle of something when an inspection asked for it (named in the
    /// message, such as a frame having the render tree checked out); the same call can succeed
    /// after it.
    #[error("the tree is busy {0}")]
    TreeBusy(&'static str),
    /// An inspection's root is not in its tree: it was removed, or its slot holds a newer node.
    #[error("{node} is gone")]
    NodeGone {
        /// The root asked for.
        node: InspectHandle,
    },
    /// A locator matches no element now.
    #[error("the locator matches no element now")]
    NoMatch,
    /// A strict locator matches several elements.
    #[error("the locator matches {matched} elements")]
    Ambiguous {
        /// How many it matched, those past the candidates included.
        matched: usize,
        /// An outline of each match, for the caller to tell them apart.
        candidates: Vec<String>,
    },
    /// The window does not answer this request; `capability` names what does, or the method
    /// this build's windows do not answer yet.
    #[error("{reason}")]
    NotSupported {
        /// The method or capability that does, or that is not answered.
        capability: &'static str,
        /// Why, for people.
        reason: &'static str,
    },
    /// A window snapshot was refused because no retained image or GPU device
    /// is available (ADR-0472 §4).
    #[error("{reason}")]
    SnapshotGone {
        /// Why the snapshot could not be taken.
        reason: &'static str,
    },
    /// A window snapshot's staging buffer map timed out (ADR-0472 §4).
    #[error("the window snapshot timed out")]
    SnapshotTimedOut,
    /// Four snapshots are already pending for the window or the lifecycle
    /// queue is full (ADR-0472 §4).
    #[error("the window has too many pending snapshots")]
    SnapshotBusy,
    /// Serving the request panicked outside the steps that name their own failure; the panic
    /// continues on the owner thread.
    #[error("the window panicked while answering")]
    Panicked,
    /// The window already has as much injected input queued as it keeps; one injection ends
    /// before another is taken.
    #[error("the window already has as much injected input queued as it keeps")]
    InputQueueFull,
    /// The lease the call was asked through ended before the call ran, or its window closed and
    /// ended it.
    #[error("the lease it was asked through ended before it ran")]
    LeaseEnded,
    /// The window's driver's seat is taken: one driver lease is held, and another is admitted
    /// once it ends (ADR-0421 §2).
    #[error("the window's driver lease is held by another client")]
    DriverSeatTaken,
    /// The window holds as many observers' leases as it admits, or its runtime as many
    /// observers' leases over all its windows (ADR-0421 §1).
    #[error("the window or its runtime holds as many observers' leases as it admits")]
    TooManyLeases,
    /// The runtime keeps an end place for as many leases as it admits over all its windows,
    /// [`MAX_RUNTIME_LEASES`](super::agent_lease::MAX_RUNTIME_LEASES); one is admitted once
    /// another lease of the runtime ends (ADR-0421 §1).
    #[error("the runtime holds as many leases as it admits over all its windows")]
    RuntimeLeasesFull,
    /// The window has given every number of `kind` it gives in its life (a lease id, a
    /// recording's or a subscription's number): no later request of that kind is admitted there.
    #[error("the window has given every {kind} number it has")]
    NumbersSpent {
        /// What the numbers name.
        kind: &'static str,
    },
    /// The call's lease holds no recording or subscription of that number in this window: never
    /// given there, given to another lease, or ended already.
    #[error("this lease holds no {} {number} in this window", kind.name())]
    UnknownHold {
        /// What the number names: [`HandleKind::Recording`] or [`HandleKind::Subscription`].
        kind: HandleKind,
        /// The number the call named.
        number: u32,
    },
    /// A lease that observes asked a row that changes the app: only the driver's lease acts.
    #[error("{method} changes the app, and this lease observes: only the window's driver acts")]
    NotDriver {
        /// The row asked.
        method: &'static str,
    },
    /// An injection stopped part of the way through: `played` of its `total` ticks went out
    /// before `failure` stopped it.
    #[error("{failure} (after {played} of {total} ticks)")]
    InputPartial {
        /// What stopped it.
        failure: Box<AgentError>,
        /// The ticks that went out in full.
        played: u32,
        /// The ticks it had.
        total: u32,
    },
    /// The input asked for makes no sequence the window plays: the plan's refusal (a bound, a
    /// range, a shared name) or a gesture's (a stroke that goes nowhere), in its own words.
    #[error("{0}")]
    UnplayableInput(String),
    /// A held act's target never passed `failed` before the act's timeout; nothing was sent.
    #[error("the element was not {} within the act's timeout", failed.name())]
    NotActionable {
        /// The first check that failed at the last attempt.
        failed: ActionabilityCheck,
        /// What the hit-test reached instead, as its outline line.
        covered_by: Option<String>,
    },
    /// The last frame does not show the element: it is offstage, at no opacity, left out by a
    /// list, or waits for its layout.
    #[error("the last frame does not show element {element}")]
    NotShown {
        /// The element addressed.
        element: ElementId,
    },
    /// The presentation already holds as many acts as it admits; one ends before another is
    /// taken.
    #[error("the window already holds as many acts as it admits")]
    TooManyActs,
    /// A search scrolled its content to the end without the locator resolving under it, or all of the
    /// scrollable shows.
    #[error("the content of the scrollable ended before the locator resolved under it")]
    ScrollEnded,
    /// Input a held act queued failed with this answer.
    #[error("{}", .0.message)]
    InputFailed(ErrorObject),
    /// An act that types stopped for this reason after it had moved the focus, or sent part of the
    /// tap that moves it: no text and no key went out, and the window may show what the focus did.
    #[error("{0}")]
    AfterFocus(Box<AgentError>),
    /// The input an act queued did not play within the act's timeout: no frame started it by the
    /// deadline, or the window stopped drawing before it played out. An act that types answers it
    /// too where the input queued ahead of its own, or an edit of the platform's, was not over.
    #[error(
        "no frame played the act's input within its timeout: the window drew none, or other input \
         was ahead of it"
    )]
    InputTimedOut,
    /// The window asks a person something in a dialog, and takes no other act until it is answered
    /// (ADR-0558 §3).
    #[error(
        "the window has a dialog open and takes no other act until it is answered: window.dialog says \
         what it asks, dialog.answer answers it"
    )]
    UnderADialog {
        /// The dialog.
        dialog: DialogId,
    },
    /// The window has no open dialog of that name any more: it was answered, left or never asked.
    #[error("the dialog named is not open in this window any more")]
    DialogEnded {
        /// The dialog named.
        dialog: DialogId,
    },
    /// The open dialog cannot have that answer, in the words of the rule it breaks.
    #[error("{0}")]
    WrongAnswer(String),
    /// The paths of an answer could not be looked at yet: too much work runs off the owner thread.
    #[error("the application has no place free to look at the paths of an answer")]
    DialogBusy,
    /// Another act of the window was giving its own target the keyboard focus, which one act has at
    /// a time, until this one's timeout ran out.
    #[error("another act was giving its target the keyboard focus until this act's timeout")]
    FocusTaken,
}

impl AgentError {
    /// The ADR-0080 code an agent branches on.
    #[must_use]
    pub(crate) fn code(&self) -> ErrorCode {
        match self {
            Self::InboxFull
            | Self::NoTreeYet
            | Self::RenderTreeBusy
            | Self::TooManyWaits
            | Self::TooManySubscriptions
            | Self::TooManyRecordings
            | Self::InputQueueFull
            | Self::TooManyActs
            | Self::TooManyLeases
            | Self::RuntimeLeasesFull
            | Self::NumbersSpent { .. }
            | Self::TreeBusy(_)
            | Self::DialogBusy
            | Self::RecordingAndEmulation { .. }
            | Self::SnapshotBusy => ErrorCode::Busy,
            Self::InputPartial { failure, .. } | Self::AfterFocus(failure) => failure.code(),
            Self::InputFailed(answer) => answer.code,
            Self::NotActionable { .. } | Self::NotShown { .. } | Self::UnderADialog { .. } => {
                ErrorCode::NotActionable
            }
            Self::InputTimedOut | Self::FocusTaken | Self::SnapshotTimedOut => ErrorCode::Timeout,
            Self::RuntimeGone => ErrorCode::ShuttingDown,
            Self::DriverSeatTaken | Self::NotDriver { .. } => ErrorCode::NotDriver,
            Self::PresentationGone
            | Self::LeaseEnded
            | Self::NodeNotFound { issued: true, .. }
            | Self::NodeGone { .. }
            | Self::SnapshotGone { .. }
            | Self::DialogEnded { .. } => ErrorCode::Gone,
            Self::NodeNotFound { issued: false, .. } | Self::UnknownHold { .. } => {
                ErrorCode::UnknownHandle
            }
            Self::ActionUnsupported { .. } | Self::CommandUnsupported { .. } => {
                ErrorCode::ActionUnsupported
            }
            Self::Disabled { .. } => ErrorCode::Disabled,
            Self::InvalidArgument { .. }
            | Self::WrongArguments(_)
            | Self::WrongAnswer(_)
            | Self::UnplayableInput(_) => ErrorCode::InvalidArgument,
            Self::NoMatch | Self::ScrollEnded => ErrorCode::NotFound,
            Self::Ambiguous { .. } | Self::CommandAmbiguous { .. } => ErrorCode::Ambiguous,
            Self::NotSupported { .. } => ErrorCode::NotSupported,
            Self::Malformed
            | Self::HandlerPanicked { .. }
            | Self::ResolvePanicked { .. }
            | Self::HitTestPanicked { .. }
            | Self::InspectPanicked
            | Self::Panicked
            | Self::RecordingRefused { .. } => ErrorCode::Platform,
        }
    }

    /// Whether the same call can succeed later.
    #[must_use]
    pub(crate) fn retry(&self) -> Retry {
        match self {
            Self::InboxFull
            | Self::NoTreeYet
            | Self::RenderTreeBusy
            | Self::TooManyWaits
            | Self::TooManySubscriptions
            | Self::TooManyRecordings
            | Self::InputQueueFull
            | Self::TooManyActs
            | Self::InputTimedOut
            | Self::FocusTaken
            | Self::TooManyLeases
            | Self::RuntimeLeasesFull
            | Self::DriverSeatTaken
            | Self::TreeBusy(_)
            | Self::RecordingAndEmulation { .. }
            | Self::DialogBusy
            | Self::SnapshotBusy
            | Self::SnapshotTimedOut => Retry::Soon,
            Self::NoMatch | Self::NotActionable { .. } | Self::NotShown { .. } => {
                Retry::WhenAppears
            }
            Self::InputFailed(answer) => answer.retry,
            Self::AfterFocus(failure) => failure.retry(),
            _ => Retry::Never,
        }
    }

    /// Whether part of the action may have reached the application
    /// (ADR-0080's `may_have_run` effect).
    #[must_use]
    pub(crate) fn may_have_run(&self) -> bool {
        matches!(self, Self::HandlerPanicked { .. })
    }

    /// The element this failure is about, if it is about one.
    #[must_use]
    pub(crate) fn element(&self) -> Option<ElementId> {
        match self {
            Self::NodeNotFound { element, .. }
            | Self::ActionUnsupported { element, .. }
            | Self::CommandUnsupported { element }
            | Self::CommandAmbiguous { element }
            | Self::Disabled { element }
            | Self::NotShown { element }
            | Self::HandlerPanicked { element }
            | Self::ResolvePanicked { element }
            | Self::HitTestPanicked { element } => Some(*element),
            _ => None,
        }
    }

    /// The protocol's error object for this failure in `window`: its code, retry advice and
    /// effect, the handle a `gone` or `unknown_handle` is about, and a message that names ids
    /// only, never a label or a value, but for the arguments an operation refuses.
    pub(crate) fn into_error(self, window: WindowId) -> ErrorObject {
        let (code, retry, may_have_run) = (self.code(), self.retry(), self.may_have_run());
        let message = self.to_string();
        let mut error = match self {
            // Part of the input went out: the effect counts the ticks.
            Self::InputPartial {
                failure,
                played,
                total,
            } => {
                return failure.into_error(window).effect(Effect::partial(
                    played,
                    total,
                    EffectUnit::Tick,
                ));
            }
            Self::InputFailed(answer) => return answer,
            Self::AfterFocus(failure) => {
                return failure
                    .into_error(window)
                    .effect(Effect::new(EffectKind::Incidental));
            }
            Self::NotActionable { failed, covered_by } => {
                ErrorObject::not_actionable(message, failed, covered_by)
            }
            Self::NotShown { element } => {
                ErrorObject::not_actionable(message, ActionabilityCheck::Visible, None)
                    .handle(HandleKind::Element, element.to_string())
            }
            Self::Ambiguous { candidates, .. } => ErrorObject::ambiguous(message, candidates),
            Self::UnderADialog { dialog } => {
                ErrorObject::not_actionable(message, ActionabilityCheck::Unblocked, None)
                    .handle(HandleKind::Dialog, dialog.to_string())
            }
            Self::DialogEnded { dialog } => {
                ErrorObject::new(code, message).handle(HandleKind::Dialog, dialog.to_string())
            }
            Self::WrongArguments(arguments) => ErrorObject::wrong_arguments(arguments),
            Self::PresentationGone => {
                ErrorObject::new(code, message).handle(HandleKind::Window, window.to_string())
            }
            Self::NodeGone { node } => {
                ErrorObject::new(code, message).handle(HandleKind::InspectNode, node.to_string())
            }
            Self::UnknownHold { kind, number } => {
                ErrorObject::new(code, message).handle(kind, number.to_string())
            }
            Self::NodeNotFound { element, .. } => {
                ErrorObject::new(code, message).handle(HandleKind::Element, element.to_string())
            }
            Self::NotSupported { capability, .. } => {
                let mut error = ErrorObject::new(code, message);
                error.capability = Some(capability.to_owned());
                error
            }
            _ => ErrorObject::new(code, message),
        }
        .retry(retry);
        if may_have_run {
            error = error.effect(Effect::new(EffectKind::MayHaveRun));
        }
        error
    }

    pub(super) fn from_read(error: WireReadError, issued: bool) -> Self {
        match error {
            WireReadError::NoTree => Self::NoTreeYet,
            WireReadError::NotFound { element } => Self::NodeNotFound { element, issued },
            _ => Self::Malformed,
        }
    }

    pub(super) fn from_unscoped_read(error: WireReadError) -> Self {
        match error {
            WireReadError::NoTree => Self::NoTreeYet,
            _ => Self::Malformed,
        }
    }

    pub(super) fn from_locate(error: WireLocateError) -> Self {
        match error {
            WireLocateError::NoTree => Self::NoTreeYet,
            _ => Self::Malformed,
        }
    }

    pub(super) fn from_act(error: WireActionError, issued: bool) -> Self {
        match error {
            WireActionError::NoTree => Self::NoTreeYet,
            WireActionError::NotFound { element } => Self::NodeNotFound { element, issued },
            WireActionError::Disabled { element } => Self::Disabled { element },
            WireActionError::ActionUnsupported { element, action } => {
                Self::ActionUnsupported { element, action }
            }
            WireActionError::CommandUnsupported { element } => Self::CommandUnsupported { element },
            WireActionError::CommandAmbiguous { element } => Self::CommandAmbiguous { element },
            WireActionError::InvalidArgument { reason } => Self::InvalidArgument { reason },
            _ => Self::Malformed,
        }
    }

    pub(super) fn from_send(error: CommandSendError) -> Self {
        match error {
            CommandSendError::ChannelFull { .. } => Self::InboxFull,
            CommandSendError::OwnerGone { .. } => Self::RuntimeGone,
        }
    }
}

/// Add what runs for `state`'s window to `trail` from now on.
fn follow(state: &PresentationState, trail: &Trail) -> WindowTrail {
    let trail = WindowTrail::new(trail.clone(), state.id());
    state
        .widgets()
        .with_build_owner(|owner| owner.set_trail(trail.clone()));
    trail
}

/// The window a presentation is on the wire.
pub(super) fn window_of(presentation: PresentationId) -> WindowId {
    WindowId::from_u64(presentation.as_u64())
        .expect("BUG: a presentation id packs a non-zero generation")
}

/// Where the owner answers one request: the seam's reply, with what the owner records from an
/// answer and the window its errors name. Owner thread only. Clones answer the same request,
/// and the first answer sent is the one taken.
pub(crate) struct ReplySender<T> {
    reply: Reply<T>,
    window: WindowId,
    /// The presentation's record of the element handles its answers reported.
    issued: Rc<RefCell<IssuedHandles>>,
    record: fn(&T, &mut IssuedHandles),
}

impl<T> Clone for ReplySender<T> {
    fn clone(&self) -> Self {
        Self {
            reply: self.reply.clone(),
            window: self.window,
            issued: Rc::clone(&self.issued),
            record: self.record,
        }
    }
}

impl<T> ReplySender<T> {
    pub(super) fn new(
        reply: Reply<T>,
        window: WindowId,
        issued: Rc<RefCell<IssuedHandles>>,
        record: fn(&T, &mut IssuedHandles),
    ) -> Self {
        Self {
            reply,
            window,
            issued,
            record,
        }
    }

    /// Whether anyone can still take the answer: a request the owner holds whose asker is gone
    /// is let go.
    pub(crate) fn is_awaited(&self) -> bool {
        self.reply.is_awaited()
    }

    /// Tells the asker that the request is held and answered later.
    pub(super) fn parked(&self) {
        self.reply.parked();
    }
}

impl<T> std::fmt::Debug for ReplySender<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReplySender")
            .field("window", &self.window)
            .field("awaited", &self.is_awaited())
            .finish_non_exhaustive()
    }
}

/// The record of element handles `state`'s answers reported, shared by every reply.
pub(super) fn issued_of(state: &PresentationState) -> Rc<RefCell<IssuedHandles>> {
    state
        .dev_agent
        .borrow()
        .as_ref()
        .map_or_default(|slot| Rc::clone(&slot.issued))
}

/// What an agent's reads have reported, enough to tell a handle that is
/// gone from one that was never issued, in memory bounded by the render
/// slots the presentation has used rather than by how many elements came and
/// went.
///
/// An element handle is the generational accessibility id of its render
/// object: the render slot in the low 32 bits, the slot's generation in the
/// high 32 (`RenderId::new_gen`), and a removed element's slot is reused only
/// under a higher generation. So the record keeps, per slot, the runs of
/// consecutive generations reads reported, as inclusive ranges: a handle in
/// one was issued (the element it names is gone if the tree no longer shows
/// it), and one outside every run, or at a slot no read reported, was not.
///
/// A slot's generations reported one read after another form one run, so a
/// slot usually holds one or two. Each generation that came and went between
/// two reads without either reporting it splits a run; past
/// [`Self::MAX_RUNS`] a slot's two oldest runs merge, and the old gap between
/// them counts as issued from then on (`gone` rather than `unknown_handle`).
/// Recent gaps stay exact, and the record stays bounded by the slots.
#[derive(Debug, Default)]
pub(super) struct IssuedHandles {
    runs: FxHashMap<u32, Vec<(u32, u32)>>,
}

impl IssuedHandles {
    /// The most runs of reported generations one slot keeps.
    pub(super) const MAX_RUNS: usize = 16;

    /// The element's place, and which of the things that stood in it it is.
    fn split(element: ElementId) -> (u32, u32) {
        let packed = element.as_u64();
        let slot = u32::try_from(packed & u64::from(u32::MAX))
            .expect("BUG: the low half of a u64 fits a u32");
        let generation =
            u32::try_from(packed >> 32).expect("BUG: the high half of a u64 fits a u32");
        (slot, generation)
    }

    pub(super) fn record(&mut self, element: ElementId) {
        let (slot, generation) = Self::split(element);
        let runs = self.runs.entry(slot).or_default();
        // The first run that ends at or after the generation's predecessor:
        // the only runs the generation can fall in, extend or join.
        let at = runs.partition_point(|&(_, end)| u64::from(end) + 1 < u64::from(generation));
        match runs.get(at).copied() {
            Some((start, end)) if start <= generation && generation <= end => return,
            Some((start, end)) if u64::from(end) + 1 == u64::from(generation) => {
                runs[at] = (start, generation);
                if let Some(&(next_start, next_end)) = runs.get(at + 1)
                    && u64::from(generation) + 1 == u64::from(next_start)
                {
                    runs[at] = (start, next_end);
                    runs.remove(at + 1);
                }
            }
            Some((start, end)) if u64::from(generation) + 1 == u64::from(start) => {
                runs[at] = (generation, end);
            }
            _ => runs.insert(at, (generation, generation)),
        }
        if runs.len() > Self::MAX_RUNS {
            let (_, end) = runs.remove(1);
            runs[0].1 = end;
        }
    }

    pub(super) fn was_issued(&self, element: ElementId) -> bool {
        let (slot, generation) = Self::split(element);
        self.runs.get(&slot).is_some_and(|runs| {
            let at = runs.partition_point(|&(_, end)| end < generation);
            runs.get(at).is_some_and(|&(start, _)| start <= generation)
        })
    }

    #[cfg(test)]
    pub(super) fn slots(&self) -> usize {
        self.runs.len()
    }

    #[cfg(test)]
    pub(super) fn runs(&self) -> usize {
        self.runs.values().map(Vec::len).sum()
    }
}

/// Records the element handles a read reported, so a later call naming one
/// that is no longer in the tree answers `gone` rather than `unknown_handle`.
pub(super) fn record_issued(tree: &Tree, issued: &mut IssuedHandles) {
    for node in &tree.nodes {
        issued.record(node.id);
    }
}

/// Records the element an action reported acting on, which a locator may have named, and the
/// handles its reading reported, as a read does.
pub(super) fn record_issued_outcome(outcome: &ActOutcome, issued: &mut IssuedHandles) {
    if let Some(element) = outcome.element {
        issued.record(element.element);
    }
    match &outcome.snapshot {
        Some(SnapshotReading::Full(tree)) => record_issued(tree, issued),
        Some(SnapshotReading::Delta(delta)) => {
            for node in &delta.appeared {
                issued.record(node.id);
            }
            for change in &delta.changed {
                issued.record(change.node.id);
            }
        }
        _ => {}
    }
}

/// Records the element handles a locate reported, as a read does.
pub(super) fn record_issued_matches(matches: &Matches, issued: &mut IssuedHandles) {
    for found in &matches.matches {
        issued.record(found.element.element);
    }
}

/// Records the element handles a wait's last observation reported.
pub(super) fn record_issued_wait(outcome: &WaitOutcome, issued: &mut IssuedHandles) {
    for node in &outcome.observation.matched {
        issued.record(node.id);
    }
}

/// What a presentation keeps for the development agent: see
/// [`UiRuntime::dev_agent_window`]. Owner thread only.
pub(crate) struct DevAgentSlot {
    /// The port every window handle answers through. Closed, and dropped,
    /// with the presentation.
    port: Arc<DevAgentPort>,
    /// The semantics handle the window handles share; dead once the hook
    /// has dropped them all.
    collecting: Weak<SemanticsHandle>,
    /// The element handles this presentation's answers reported.
    issued: Rc<RefCell<IssuedHandles>>,
    /// The input the window was delivered since the slot was made.
    pub(super) journal: super::agent_journal::InputJournal,
    /// The application's trail as this window adds to it: the build owner has the same.
    pub(super) trail: WindowTrail,
    /// The failures the window contained since the slot was made.
    pub(super) log: super::agent_log::WindowLog,
    /// The window's leases: the one record of what each client holds in it (ADR-0421 §1).
    pub(super) leases: Rc<RefCell<super::agent_lease::Leases>>,
    /// The window's time line, which the perf spans that asked for it hold (ADR-0603 §1).
    pub(super) time_line: RefCell<std::rc::Weak<super::agent_perf::WindowTimeLine>>,
}

/// The development seam's port: a [`flui_view::dev_agent::AgentWindow`] and its leases enqueue
/// their requests through it, while its presentation is open.
///
/// A call on another thread can hold the port (upgraded from the window's
/// weak reference) past the presentation's close, so the port's lifetime
/// does not say whether the window is open; the flag does, cleared when the
/// presentation's [`DevAgentSlot`] goes.
///
/// Admission and close are serialized: a call enqueues while holding the
/// flag's lock, and the close takes the same lock, so once the close
/// returns no call is still enqueueing and none that starts later is
/// admitted. The lock is held across a non-blocking enqueue only.
pub(crate) struct DevAgentPort {
    sender: UiCommandSender,
    window: WindowId,
    open: CrossThreadMutex<bool>,
}

impl DevAgentPort {
    /// Enqueue `command` if the window is open, holding admission open for it.
    fn admit(&self, command: UiCommand) -> Result<(), ErrorObject> {
        let admission = {
            let open = self.open.lock();
            if !*open {
                return Err(AgentError::PresentationGone.into_error(self.window));
            }
            self.sender.enqueue(command)
        };
        // A wake can re-enter this port or synchronously close its presentation.
        // Only the enqueue belongs inside the close/admission fence.
        self.sender
            .deliver_enqueued(admission)
            .map_err(|error| AgentError::from_send(error).into_error(self.window))
    }

    /// Close admission, waiting for any call already admitted to finish
    /// enqueueing.
    fn close(&self) {
        *self.open.lock() = false;
    }
}

impl AgentPort for DevAgentPort {
    fn is_open(&self) -> bool {
        *self.open.lock()
    }

    fn open_lease(&self, role: ClientRole, reply: Reply<WindowLease>) -> Result<(), ErrorObject> {
        self.admit(UiCommand::AgentLeaseOpen {
            presentation_id: self.sender.presentation_id,
            role,
            reply,
        })
    }

    fn call(&self, lease: LeaseId, call: WindowCall) -> Result<(), ErrorObject> {
        self.admit(UiCommand::Agent {
            presentation_id: self.sender.presentation_id,
            lease,
            call,
        })
    }
}

impl DevAgentSlot {
    pub(crate) fn withdraw(&self) {
        self.port.close();
    }

    /// The sender a lease's end goes through.
    pub(super) fn sender(&self) -> &UiCommandSender {
        &self.port.sender
    }

    /// The port a lease's calls go through.
    pub(super) fn port(&self) -> Weak<dyn AgentPort> {
        let port: Weak<dyn AgentPort> = Arc::downgrade(&self.port) as _;
        port
    }
}

impl Drop for DevAgentSlot {
    /// The presentation closed: every window handle answers `gone` from
    /// now on, even through a port a call still holds, and nothing is
    /// enqueued for the closed window after this returns.
    fn drop(&mut self) {
        self.port.close();
    }
}

/// Sends `result` to an agent that may have stopped waiting: an answer's element handles are
/// recorded first, and an error becomes the protocol's error object. A receiver that is gone is
/// traced by the element and code alone: the answer can carry labels and values, which stay out
/// of the log.
pub(super) fn send_reply<T>(
    reply: &ReplySender<T>,
    element: Option<ElementId>,
    result: Result<T, AgentError>,
) {
    let code = result.as_ref().err().map(AgentError::code);
    // The element a failure names is traced even where the caller named none.
    let element = element.or_else(|| result.as_ref().err().and_then(AgentError::element));
    let answer = match result {
        Ok(value) => {
            (reply.record)(&value, &mut reply.issued.borrow_mut());
            Ok(value)
        }
        Err(error) => Err(error.into_error(reply.window)),
    };
    if !reply.reply.send(answer) {
        tracing::trace!(
            element = element.map(tracing::field::display),
            code = code.map(ErrorCode::name),
            "dropping a development agent reply nobody waits for"
        );
    }
}

/// The most readings one presentation owes at once: past it the oldest is
/// answered as failed rather than kept for a frame that may never come (a
/// hidden window runs none).
const MAX_OWED_READINGS: usize = 256;

/// What serving an action that owes a reading came to.
pub(super) enum Served {
    /// The action ran and nothing is owed.
    Answered(ActOutcome),
    /// The action ran; the reading is owed once its effect has settled.
    Reading(ReadingOwed),
}

/// The reading an action owes, with what the action itself answers.
pub(super) struct ReadingOwed {
    outcome: ActOutcome,
    snapshot: Snapshot,
    /// The tree the action started on, for a delta.
    before: Option<TreeSnapshot>,
    /// Where the act began in the application's trail.
    trail: Option<ActTrail>,
    /// The field whose text the answer carries, whatever the reading ([`ActOutcome::value`]).
    value_of: Option<ElementId>,
}

impl ReadingOwed {
    /// What an action that answered `outcome` owes once a frame has passed: the reading
    /// `snapshot` asks for, against `before` for a delta, and what ran since `trail` began.
    pub(super) fn new(
        outcome: ActOutcome,
        snapshot: Snapshot,
        before: Option<TreeSnapshot>,
        trail: Option<ActTrail>,
    ) -> Self {
        Self {
            outcome,
            snapshot,
            before,
            trail,
            value_of: None,
        }
    }

    /// The answer carries the text the field `element` holds once the frame has passed.
    #[must_use]
    pub(super) fn value_of(mut self, element: Option<ElementId>) -> Self {
        self.value_of = element;
        self
    }
}

/// The tree an action that asks for `snapshot` starts on: read for a delta, `None` otherwise.
pub(super) fn tree_before(
    state: &PresentationState,
    window: WindowId,
    snapshot: Snapshot,
) -> Result<Option<TreeSnapshot>, AgentError> {
    if snapshot != Snapshot::Delta {
        return Ok(None);
    }
    let placement = placement_of(state, window);
    state
        .pipeline()
        .with(|pipeline| {
            pipeline
                .semantics_owner()
                .ok_or(AgentError::NoTreeYet)?
                .snapshot_wire(placement)
                .map_err(AgentError::from_unscoped_read)
        })
        .map(Some)
}

/// An action's reply, parked on its presentation until a frame has passed.
/// Owner thread only.
pub(crate) struct PendingActRead {
    owed: ReadingOwed,
    reply: ReplySender<ActOutcome>,
    /// The lease the action was asked through: its end answers the reading without it.
    lease: LeaseId,
    /// On the presentation's clock, when the act that owes it promised an answer by: a turn
    /// without a frame at or past it answers without the reading
    /// ([`UiRuntime::expire_act_reads`]). `None` for `input.inject`, which promises none.
    answer_by: Option<Instant>,
}

impl PendingActRead {
    /// The window or the frame is gone before the reading could be taken, or no
    /// frame came by the act's promise: the action still ran, and the outcome
    /// says the tree could not be read back when a reading, or the text the act typed into, was
    /// owed.
    pub(crate) fn abandon(mut self, state: &PresentationState) {
        self.owed.outcome.trail = self.owed.trail.map(|trail| trail.answer(state));
        self.owed.outcome.readback_failed =
            self.owed.snapshot != Snapshot::None || self.owed.value_of.is_some();
        let element = self.owed.outcome.element.map(|element| element.element);
        send_reply(&self.reply, element, Ok(self.owed.outcome));
    }
}

/// How `state` places its semantics on the wire: its device pixel ratio, and `window`.
pub(super) fn placement_of(state: &PresentationState, window: WindowId) -> Placement {
    state
        .pipeline()
        .with(|pipeline| Placement::new(pipeline.device_pixel_ratio(), window))
}

/// The text the field `element` publishes in `state`'s committed tree, `None` for one that
/// publishes none, as a password field, or has left the tree.
///
/// # Errors
///
/// The tree cannot be read.
fn field_value(
    state: &PresentationState,
    placement: Placement,
    element: ElementId,
) -> Result<Option<String>, AgentError> {
    let query = ReadQuery::new().root(element).max_nodes(1);
    let read = state.pipeline().with(|pipeline| {
        pipeline
            .semantics_owner()
            .ok_or(AgentError::NoTreeYet)?
            .read_wire(&query, placement)
            .map_err(|error| AgentError::from_read(error, true))
    });
    match read {
        Ok(tree) => Ok(tree.nodes.into_nodes().next().and_then(|field| field.value)),
        Err(AgentError::NodeNotFound { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Whether `state`'s committed tree shows the focus its window has now. The input goes to the
/// window's focus and the target is looked for in the tree, so an act that typed on a tree a later
/// move has passed would type into another field.
///
/// It does when the last frame began after the last move, and also when nothing is left to draw:
/// a move inside a frame that the rest of the frame drew, or one nothing shows, owes no other.
pub(super) fn focus_is_drawn(state: &PresentationState) -> bool {
    state.focus_drawn.get() == state.focus_manager().transitions()
        || !(state.is_redraw_pending() || state.has_pending_work_snapshot())
}

/// Where the keyboard focus stands against `element` in `state`'s committed tree.
pub(super) fn focus_against(
    state: &PresentationState,
    element: ElementId,
) -> Result<FocusReading, AgentError> {
    state.pipeline().with(|pipeline| {
        pipeline
            .semantics_owner()
            .ok_or(AgentError::NoTreeYet)?
            .focus_against(element)
            .map_err(|error| AgentError::from_read(error, true))
    })
}

/// The node that holds the keyboard focus in `state`'s committed tree, `None` with it on nothing the
/// tree shows.
pub(super) fn focused_element(state: &PresentationState) -> Result<Option<ElementId>, AgentError> {
    state.pipeline().with(|pipeline| {
        pipeline
            .semantics_owner()
            .ok_or(AgentError::NoTreeYet)?
            .focused_element()
            .map_err(|error| AgentError::from_read(error, true))
    })
}

/// The owner half of `window.snapshot`: the committed tree as wire nodes.
pub(super) fn read_tree(
    state: &PresentationState,
    window: WindowId,
    query: &ReadQuery,
    issued: bool,
) -> Result<Tree, AgentError> {
    let placement = placement_of(state, window);
    state.pipeline().with(|pipeline| {
        pipeline
            .semantics_owner()
            .ok_or(AgentError::NoTreeYet)?
            .read_wire(query, placement)
            .map_err(|error| AgentError::from_read(error, issued))
    })
}

/// The owner half of `element.locate`: every match in the committed tree, or the ones `pick`
/// and `max_matches` leave.
pub(super) fn locate(
    state: &PresentationState,
    window: WindowId,
    params: &LocateParams,
) -> Result<Matches, AgentError> {
    let placement = placement_of(state, window);
    state.pipeline().with(|pipeline| {
        pipeline
            .semantics_owner()
            .ok_or(AgentError::NoTreeYet)?
            .locate_wire(params, placement)
            .map_err(AgentError::from_locate)
    })
}

/// A locator that `element` alone matches in `state`'s committed tree; `issued` is whether an answer
/// of this window's named it, which tells one that has gone from one that never was.
pub(super) fn derive_locator(
    state: &PresentationState,
    window: WindowId,
    element: ElementRef,
    issued: bool,
) -> Result<DerivedLocator, AgentError> {
    let placement = placement_of(state, window);
    state.pipeline().with(|pipeline| {
        pipeline
            .semantics_owner()
            .ok_or(AgentError::NoTreeYet)?
            .derive_locator_wire(element, placement)
            .map_err(|error| AgentError::from_read(error, issued))
    })
}

/// The one element `locator` matches in `state`'s committed tree now, as its pick says: a strict
/// pick that matches several is `ambiguous`, counting every match and naming the first
/// candidates ([`resolve_strict`]), never the first; none is `not_found`.
pub(super) fn resolve(
    state: &PresentationState,
    window: WindowId,
    locator: &Locator,
) -> Result<ElementId, AgentError> {
    let strict = locator.pick == Pick::Strict;
    let mut params = LocateParams::new(locator.clone());
    if strict {
        params.max_matches = Some(STRICT_CANDIDATES);
    }
    let matches = locate(state, window, &params)?;
    let found = if strict {
        resolve_strict(matches.matches.iter(), matches.omitted).map_err(AgentError::from)?
    } else {
        matches.matches.first()
    };
    found
        .map(|found| found.element.element)
        .ok_or(AgentError::NoMatch)
}

impl From<Ambiguity> for AgentError {
    fn from(ambiguity: Ambiguity) -> Self {
        Self::Ambiguous {
            matched: ambiguity.matched,
            candidates: ambiguity.candidates,
        }
    }
}

impl From<LoweringError> for AgentError {
    /// A refusal of the lowering as the agent answers it: the plan's, and a sequence left
    /// holding input, as unplayable input in their own words; what the window cannot deliver
    /// as an invalid argument; what it does not take as not supported by `input.inject`.
    fn from(error: LoweringError) -> Self {
        match error {
            LoweringError::InvalidArgument { reason } => Self::InvalidArgument { reason },
            LoweringError::NotSupported { reason } => Self::NotSupported {
                capability: method::InputInject::NAME,
                reason,
            },
            error @ (LoweringError::Plan(_) | LoweringError::LeftHeld { .. }) => {
                Self::UnplayableInput(error.to_string())
            }
        }
    }
}

impl LoweringError {
    /// The protocol's error object the agent of `window` answers this refusal with: the same
    /// code, message, retry advice and capability, so a host with no agent that refuses a
    /// sequence reports it as the agent would.
    #[must_use]
    pub fn into_error(self, window: WindowId) -> ErrorObject {
        AgentError::from(self).into_error(window)
    }
}

/// Whether an answer of `state`'s agent reported `element`.
pub(super) fn was_issued(state: &PresentationState, element: ElementId) -> bool {
    issued_of(state).borrow().was_issued(element)
}

/// The owner half of `element.actionability`.
///
/// Three steps, none inside another's borrow. The semantics owner says where the pointer would
/// land; the render tree's hit-test runs there, outside every semantics borrow because render
/// objects are user code; then the owner reads the facts against the path the hit-test found. A
/// render object that panics in the hit-test leaves its payload in `hit_panic`, for the caller to
/// answer and resume. Beside the facts the wire carries, the reading holds the part of the element
/// the window shows, which a gesture in the application aims its extent at.
pub(super) fn actionability(
    state: &PresentationState,
    window: WindowId,
    params: &ActionabilityParams,
    hit_panic: &mut FirstPanic,
) -> Result<ActionabilityRead, AgentError> {
    let placement = placement_of(state, window);
    let point = state.pipeline().with(|pipeline| {
        pipeline
            .semantics_owner()
            .ok_or(AgentError::NoTreeYet)?
            .actionability_point(params.element, params.point, placement)
            .map_err(AgentError::from_unscoped_read)
    })?;

    let mut hit = Vec::new();
    if let Some(point) = point {
        let mut result = state.gestures().hit_paths().path();
        // No physical contact: the check asks about the element, not
        // about the reach of a finger or a stylus.
        match state.renderer().hit_test_with_popups(
            &mut result,
            flui_foundation::geometry::Offset::new(point.x, point.y),
            flui_interaction::events::PointerKind::Virtual.into(),
        ) {
            ViewHitTest::Answered {
                panic: Some(payload),
            } => {
                hit_panic.absorb(FirstPanic::from(payload));
                return Err(AgentError::HitTestPanicked {
                    element: params.element.element,
                });
            }
            ViewHitTest::Answered { panic: None } => {}
            ViewHitTest::TreeBusy => return Err(AgentError::RenderTreeBusy),
        }
        hit.extend(result.path().iter().map(|entry| entry.target));
    }

    let read = |previous| {
        state.pipeline().with(|pipeline| {
            pipeline
                .semantics_owner()
                .ok_or(AgentError::NoTreeYet)?
                .actionability_wire(params.element, point, previous, &hit, placement)
                .map_err(AgentError::from_unscoped_read)
        })
    };
    let reading = read(None)?;
    let previous = state.agent_stability.borrow_mut().observe(
        params.element,
        state.tree_revision(),
        !state.has_pending_work_snapshot(),
        reading.facts.rect,
    );
    let mut reading = match previous {
        Some(_) => read(previous)?,
        None => reading,
    };
    // An element the tree lost has no place against the focus.
    let stands = focus_is_drawn(state)
        .then(|| focus_against(state, params.element.element).ok())
        .flatten();
    reading.facts.focus = stands.map(|stands| stands.place);
    reading.facts.editable =
        stands.is_some_and(|stands| stands.on_line().is_some()) && state.text_input().has_client();
    Ok(ActionabilityRead {
        reading,
        compared: previous.is_some(),
        met: hit,
    })
}

/// What [`actionability`] read of an element.
pub(super) struct ActionabilityRead {
    /// The facts, and the part of the element the window shows.
    pub(super) reading: flui_semantics::ActionabilityReading,
    /// Whether its bounds could be compared with an earlier read's (`AgentStability`): when not,
    /// its `stable` is `false` because nothing says yet whether it holds still, not because it
    /// moved.
    pub(super) compared: bool,
    /// The render objects a pointer at the element's point meets, the topmost first; none where it meets
    /// none, or the element has no such point.
    pub(super) met: Vec<RenderId>,
}

/// Whether something lies over `element` where a pointer aimed at it lands, as `read` found it. Nothing
/// does where the pointer reaches the element, or what holds it below where the two part: a pointer goes
/// through an element that takes none (a text in an `IgnorePointer`) to what holds it, and past a pane
/// that hears it and lets it through to what lies under the pane. An element that takes none, drawn
/// over something beside it that does, reads as covered.
pub(super) fn is_covered(
    state: &PresentationState,
    element: ElementId,
    read: &ActionabilityRead,
) -> bool {
    if read.reading.facts.receives {
        return false;
    }
    state.pipeline().with(|pipeline| {
        let Some(own) = pipeline
            .semantics_owner()
            .and_then(|owner| owner.render_object_of(element))
        else {
            return false;
        };
        let tree = pipeline.render_tree();
        let is_in = |inner, outer| {
            std::iter::successors(Some(inner), |&at| tree.parent(at)).any(|at| at == outer)
        };
        // Beside the element, and met before anything that holds it alone.
        let mut over: Vec<RenderId> = Vec::new();
        for &met in &read.met {
            if !is_in(met, own) && !is_in(own, met) {
                over.push(met);
            } else if !over.iter().any(|&over| is_in(over, met)) {
                return false;
            }
        }
        !over.is_empty()
    })
}

/// One way a wheel may be turned to bring out more: what scrolls, and which way on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Way {
    /// `None` where nothing met says that it scrolls: the way is a guess.
    pub(super) scrollable: Option<RenderId>,
    pub(super) direction: Direction,
}

/// What going one way may still bring out of an element, in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Room {
    pub(super) way: Way,
    /// How far it goes until nothing more comes out; infinite where nothing says.
    left: f64,
    /// The longest step that passes over nothing unseen.
    pub(super) step: f64,
}

/// The ways to turn a wheel at `at` over `element`, whose part `shown` shows, that bring out more of what
/// is in it now. `read` met the objects under `at`. They are the ways of
///
/// 1. the scrollables in it, and the scroll view a sliver is in as far as the sliver goes: those along the
///    axis of the outermost first, the ones across it after them;
/// 2. the scrollables around it, as far as they cut it off.
///
/// Of those that go one way the nearest to the pointer comes first, which is the one that takes a wheel
/// turned that way. So a list in a panel is searched before the page the panel is on moves, a pager is not
/// turned to look in a list that shows whole, and there is no way where all of the element shows. Where
/// nothing met says that it scrolls, the ways are guessed: down, then right, or the one the call has
/// `named`, which is taken at its word too where only what is around the element says so.
pub(super) fn ways_to_scroll(
    state: &PresentationState,
    element: ElementId,
    read: &ActionabilityRead,
    at: LogicalPoint,
    shown: LogicalRect,
    named: Option<Direction>,
) -> Vec<Room> {
    let guess = |direction| Room {
        way: Way {
            scrollable: None,
            direction,
        },
        left: f64::INFINITY,
        step: along(direction, shown),
    };
    // A wheel does not reach what is covered: only what is around both can move it.
    let is_covered = is_covered(state, element, read);
    let guessed = || match named {
        _ if is_covered => Vec::new(),
        Some(named) => vec![guess(named)],
        None => vec![guess(Direction::Down), guess(Direction::Right)],
    };
    state.pipeline().with(|pipeline| {
        let own = pipeline
            .semantics_owner()
            .and_then(|owner| Some((owner, owner.render_object_of(element)?)));
        let Some((owner, own)) = own else {
            return guessed();
        };
        let tree = pipeline.render_tree();
        let is_in = |inner, outer| {
            std::iter::successors(Some(inner), |&at| tree.parent(at)).any(|at| at == outer)
        };
        let mut inside: Vec<[Room; 2]> = Vec::new();
        let mut around: Vec<[Room; 2]> = Vec::new();
        for &met in &read.met {
            let Some(ways) = ways_of(pipeline, owner, met, at) else {
                continue;
            };
            let whole = whole_in_window(pipeline, met);
            let shows = whole.map_or(shown, |whole| overlap(whole, shown));
            let rooms = ways.map(|(way, left)| {
                let step = along(way.direction, shows);
                Room { way, left, step }
            });
            if is_in(met, own) {
                inside.push(rooms);
            } else if is_in(own, met) {
                around.push(rooms);
            } else {
                // Beside the element, and over what the pointer meets after it: it takes the wheel.
                break;
            }
        }
        let is_told = !inside.is_empty() || !around.is_empty();
        let up_to = |room: Room, left: f64| Room {
            left: room.left.min(left),
            step: room.step.min(left),
            ..room
        };
        if let Some((ahead, behind)) = hidden_of_sliver(pipeline, own)
            && !around.is_empty()
        {
            let [on, back] = around.remove(0);
            inside.push([up_to(on, ahead), up_to(back, behind)]);
        }
        let sideways = |rooms: &[Room; 2]| is_sideways(rooms[0].way.direction);
        if let Some(outermost) = inside.last().map(sideways) {
            inside.sort_short_by_key(|rooms| sideways(rooms) != outermost);
        }
        let whole = whole_in_window(pipeline, own);
        let around = around.into_iter().flatten().map(|room| {
            let cut = whole.map_or(0.0, |whole| hidden_past(whole, shown, room.way.direction));
            up_to(room, cut)
        });
        let is_guessed = !is_told || (inside.is_empty() && named.is_some());
        let rooms = inside.into_iter().flatten().chain(around);
        let mut rooms: Vec<Room> = rooms.filter(|room| room.left >= 1.0).collect();
        if is_guessed {
            rooms.extend(guessed());
        }
        rooms
    })
}

/// How much of the sliver `own` its scroll view hides on the way it goes on, and on the way back; `None`
/// for a box.
fn hidden_of_sliver(pipeline: &PipelineOwner, own: RenderId) -> Option<(f64, f64)> {
    let sliver = pipeline.render_tree().get(own)?.as_sliver()?.state();
    let (geometry, constraints) = (sliver.geometry()?, sliver.constraints()?);
    // What a sliver pinned ahead of it lies over is hidden too.
    let before = constraints.scroll_offset + constraints.overlap.max(0.0);
    let after = geometry.scroll_extent - constraints.scroll_offset - geometry.paint_extent;
    Some(match constraints.growth_direction {
        GrowthDirection::Forward => (after, before),
        GrowthDirection::Reverse => (before, after),
    })
}

/// The two ways `scrollable` scrolls on screen at `at`, on and back, each with the pixels it has left.
fn ways_of(
    pipeline: &PipelineOwner,
    owner: &SemanticsOwner,
    scrollable: RenderId,
    at: LogicalPoint,
) -> Option<[(Way, f64); 2]> {
    let range = owner.scroll_range_of(scrollable)?;
    let on = direction_on_screen(pipeline, scrollable, range.goes, at)?;
    let way = |direction| Way {
        scrollable: Some(scrollable),
        direction,
    };
    Some([(way(on), range.ahead), (way(opposite(on)), range.behind)])
}

/// The ways the scrollables around `element` have left to go at `at`, the nearest first, each with the pixels
/// it has left.
pub(super) fn ways_around(
    state: &PresentationState,
    element: ElementId,
    at: LogicalPoint,
) -> Vec<(Way, f64)> {
    state.pipeline().with(|pipeline| {
        let own = pipeline
            .semantics_owner()
            .and_then(|owner| Some((owner, owner.render_object_of(element)?)));
        let Some((owner, own)) = own else {
            return Vec::new();
        };
        let tree = pipeline.render_tree();
        std::iter::successors(Some(own), |&at| tree.parent(at))
            .filter_map(|around| ways_of(pipeline, owner, around, at))
            .flatten()
            .filter(|&(_, left)| left >= 1.0)
            .collect()
    })
}

/// The scrollable a wheel turned at `at` towards `direction` moves: the nearest that `read` met there with
/// room that way.
pub(super) fn turned_at(
    state: &PresentationState,
    read: &ActionabilityRead,
    at: LogicalPoint,
    direction: Direction,
) -> Option<RenderId> {
    state.pipeline().with(|pipeline| {
        let owner = pipeline.semantics_owner()?;
        read.met.iter().copied().find(|&met| {
            ways_of(pipeline, owner, met, at).is_some_and(|ways| {
                ways.iter()
                    .any(|&(way, left)| way.direction == direction && left >= 1.0)
            })
        })
    })
}

/// Whether `direction` is along the horizontal axis.
pub(super) const fn is_sideways(direction: Direction) -> bool {
    matches!(direction, Direction::Left | Direction::Right)
}

/// How long `bounds` are along `direction`.
pub(super) const fn along(direction: Direction, bounds: LogicalRect) -> f64 {
    if is_sideways(direction) {
        bounds.width
    } else {
        bounds.height
    }
}

const fn opposite(way: Direction) -> Direction {
    match way {
        Direction::Up => Direction::Down,
        Direction::Left => Direction::Right,
        Direction::Right => Direction::Left,
        _ => Direction::Up,
    }
}

/// The way on screen that scrolls `scrollable` on at `at`, whose content goes on along `goes` in its own
/// space: a wheel is turned in the window's, and a list on its side goes on sideways.
fn direction_on_screen(
    pipeline: &PipelineOwner,
    scrollable: RenderId,
    goes: AxisDirection,
    at: LogicalPoint,
) -> Option<Direction> {
    let (dx, dy) = match goes {
        AxisDirection::TopToBottom => (0.0, 1.0),
        AxisDirection::BottomToTop => (0.0, -1.0),
        AxisDirection::LeftToRight => (1.0, 0.0),
        AxisDirection::RightToLeft => (-1.0, 0.0),
    };
    let here = pipeline.global_to_local(scrollable, Point::new(at.x, at.y), None)?;
    let ahead = Point::new(here.x + dx, here.y + dy);
    let ahead = pipeline.local_to_global(scrollable, ahead, None)?;
    let (dx, dy) = (ahead.x - at.x, ahead.y - at.y);
    Some(match dx.abs() > dy.abs() {
        true if dx < 0.0 => Direction::Left,
        true => Direction::Right,
        false if dy < 0.0 => Direction::Up,
        false => Direction::Down,
    })
}

/// The bounds in the window of all of `own`, by the object's size: the bounds of its node are cut to what a
/// scroll view around it shows.
fn whole_in_window(pipeline: &PipelineOwner, own: RenderId) -> Option<LogicalRect> {
    let size = pipeline.render_tree().get(own)?.laid_out_size()?;
    let to_window = pipeline.transform_to(own, pipeline.root_id()?)?;
    let whole = to_window.transform_rect(&Rect::from_origin_size(Point::ZERO, size));
    Some(LogicalRect::new(
        whole.left(),
        whole.top(),
        whole.width(),
        whole.height(),
    ))
}

/// How far `whole` goes on `towards` there past the part `shown` of it.
const fn hidden_past(whole: LogicalRect, shown: LogicalRect, towards: Direction) -> f64 {
    match towards {
        Direction::Up => shown.y - whole.y,
        Direction::Left => shown.x - whole.x,
        Direction::Right => (whole.x + whole.width) - (shown.x + shown.width),
        _ => (whole.y + whole.height) - (shown.y + shown.height),
    }
}

/// The part of `one` in `other`, empty where they do not meet.
fn overlap(one: LogicalRect, other: LogicalRect) -> LogicalRect {
    let x = one.x.max(other.x);
    let y = one.y.max(other.y);
    let right = (one.x + one.width).min(other.x + other.width);
    let bottom = (one.y + one.height).min(other.y + other.height);
    LogicalRect::new(x, y, (right - x).max(0.0), (bottom - y).max(0.0))
}

/// The owner half of `element.perform_action` once its target is an element: the tree the action starts
/// on is read first (for a delta), then the action is resolved against the committed tree and
/// its handler invoked through the path an assistive technology's action takes. A panic is the
/// caller's to contain; `if_panics` says how far the action got.
pub(super) fn act(
    state: &PresentationState,
    window: WindowId,
    request: &ActionRequest,
    snapshot: Snapshot,
    issued: bool,
    if_panics: &PanicAnswer,
) -> Result<Served, AgentError> {
    let before = tree_before(state, window, snapshot)?;
    let resolved = state.pipeline().with(|pipeline| {
        pipeline
            .semantics_owner()
            .ok_or(AgentError::NoTreeYet)?
            .resolve_wire_action(request)
            .map_err(|error| AgentError::from_act(error, issued))
    })?;
    let element = request.element;
    if_panics.set(AgentError::HandlerPanicked { element });
    let trail = ActTrail::begin(state);
    let did = state
        .dispatch_semantics_action(resolved)
        .map_err(|error| match error {
            SemanticsActionError::PresentationClosed => AgentError::PresentationGone,
            SemanticsActionError::SemanticsUnavailable => AgentError::NoTreeYet,
            SemanticsActionError::UnsupportedAction { .. } => AgentError::ActionUnsupported {
                element,
                action: request.action,
            },
            SemanticsActionError::Disabled { .. } => AgentError::Disabled { element },
            SemanticsActionError::WrongArguments(arguments) => {
                AgentError::WrongArguments(arguments)
            }
            _ => AgentError::NodeNotFound { element, issued },
        })?;
    let effect = match did {
        ActionOutcome::Performed => Effect::new(EffectKind::Ran),
        ActionOutcome::NotPerformed => Effect::new(EffectKind::Declined)
            .detail("the element was asked and did not do it: read the tree for the reason"),
    };
    let mut outcome = ActOutcome::new(InputPath::Semantic, effect);
    outcome.element = Some(ElementRef::new(window, element));
    Ok(match snapshot {
        Snapshot::Delta | Snapshot::Full => {
            Served::Reading(ReadingOwed::new(outcome, snapshot, before, trail))
        }
        _ => {
            outcome.trail = trail.map(|trail| trail.answer(state));
            Served::Answered(outcome)
        }
    })
}

impl UiRuntime {
    /// The development agent's window for `presentation`, or `None` when this
    /// UI runtime does not host it.
    ///
    /// The presentation keeps one port for the development agent, so every
    /// window handle shares one record of issued element handles. The
    /// returned [`AgentWindow`] holds that port weakly: closing the
    /// presentation drops it, and every call on the window answers `gone`.
    /// It holds the presentation's semantics handle strongly: while any
    /// window handle is alive the presentation collects semantics, and once
    /// the hook has dropped them all collection stops on the next frame.
    /// Vending one while none is alive turns collection back on and requests
    /// a frame, which builds the tree; until it commits, a read answers
    /// `busy`.
    ///
    /// What runs for the window is added to `trail`, the application's, from its first vending on
    /// (ADR-0496 §1).
    #[must_use]
    pub fn dev_agent_window(
        &self,
        presentation: PresentationId,
        trail: &Trail,
    ) -> Option<AgentWindow> {
        let state = self.presentations.get(presentation)?;
        // The one place that names the agent's owner side: from here on the runtime's drain,
        // frames and closes serve it (ADR-0402).
        self.agent_side
            .set(Some(&super::agent_side::AGENT_OWNER_SIDE));
        state
            .agent_side
            .set(Some(&super::agent_side::AGENT_OWNER_SIDE));
        // A log entry names the line a contained panic was raised at only once the hook
        // records it; a process with no agent keeps the hook it had (ADR-0537).
        flui_foundation::panic::location::install_hook();
        let window = window_of(presentation);
        let is_first = state.dev_agent.borrow().is_none();
        let (port, collecting, trail, fresh) = {
            let mut slot = state.dev_agent.borrow_mut();
            let slot = slot.get_or_insert_with(|| {
                let mut sender = self.sender_prototype.clone();
                sender.presentation_id = presentation;
                DevAgentSlot {
                    port: Arc::new(DevAgentPort {
                        sender,
                        window,
                        open: CrossThreadMutex::new(true),
                    }),
                    collecting: Weak::new(),
                    issued: Rc::default(),
                    trail: follow(state, trail),
                    journal: super::agent_journal::InputJournal::since(state.written.so_far()),
                    log: super::agent_log::WindowLog::default(),
                    leases: Rc::default(),
                    time_line: RefCell::default(),
                }
            });
            let kept = slot.collecting.upgrade();
            let fresh = kept.is_none();
            let collecting = kept.unwrap_or_else(|| {
                let handle = Arc::new(state.semantics_host().ensure_semantics());
                slot.collecting = Arc::downgrade(&handle);
                handle
            });
            let trail = slot.trail.trail().clone();
            (Arc::clone(&slot.port), collecting, trail, fresh)
        };
        if is_first {
            state.begin_frame_cuts();
        }
        if fresh {
            // Collection starts: no frame reported to an agent before the first vend, and the
            // tree may be a new owner's after a restart. The hub starts at what is shown, so a
            // subscriber hears only what follows it.
            state.begin_agent_events();
            self.request_redraw_for(state);
        }
        let leases = (state.dev_agent.borrow().as_ref()).map(|slot| Rc::clone(&slot.leases));
        if let Some(leases) = leases {
            self.serve_dialogs(state, &leases);
        }
        let port: Weak<dyn AgentPort> = Arc::downgrade(&port) as _;
        Some(flui_view::__runtime::agent_window(
            window, port, collecting, trail,
        ))
    }

    /// Holds an action's reply until a frame has passed, and asks for one, so
    /// the reading comes even when the action dirtied nothing.
    ///
    /// An act's reading carries `act_ends`, the instant its act's promise runs
    /// out on the presentation's clock (its deadline, and the time its input
    /// takes to play past it; for a semantics action, how long the frame that
    /// takes its reading may be in coming): an owner turn without a frame a frame's time
    /// past it ([`STEP`]) answers without the reading
    /// ([`Self::expire_act_reads`]), unless a frame of the same wake follows
    /// it in a window that draws, whose end takes the reading
    /// ([`super::agent_held::Frameless`]); that instant wakes the owner
    /// ([`Self::next_held_act_deadline`]).
    ///
    /// The reading is parked first: the reply is handed on, and the reading
    /// answers it. The code this runs after (the answer of a reading it
    /// displaces, the platform's wake) runs contained in `after`, whose first
    /// panic the caller continues without answering the act again.
    pub(super) fn park_act_read(
        &self,
        state: &PresentationState,
        owed: ReadingOwed,
        lease: LeaseId,
        act_ends: Option<Instant>,
        reply: ReplySender<ActOutcome>,
        after: &mut FirstPanic,
    ) {
        let answer_by = act_ends.map(|ends| ends.checked_add(STEP).unwrap_or(ends));
        let pending = PendingActRead {
            owed,
            reply,
            lease,
            answer_by,
        };
        let displaced = {
            let mut parked = state.agent_reads.borrow_mut();
            parked.push(pending);
            (parked.len() > MAX_OWED_READINGS).then(|| parked.remove(0))
        };
        if let Some(oldest) = displaced {
            after.contain(|| oldest.abandon(state));
        }
        after.contain(|| self.request_agent_frame_for(state));
    }

    /// On an owner turn without a frame, in the windows `turn` answers (a window that draws takes
    /// its readings at its next frame's end): answer every act's reading whose act's promise ran
    /// out with no frame since ([`Self::park_act_read`]), each without its reading, contained,
    /// after the readings are let go; the first panic continues once every window's are sent.
    pub(super) fn expire_act_reads(&self, turn: super::agent_held::Frameless) {
        let mut first = FirstPanic::new();
        for state in self.presentations.iter() {
            if !turn.answers(self, state) {
                continue;
            }
            let now = state.clock().now();
            let expired = {
                let mut owed = state.agent_reads.borrow_mut();
                let (expired, kept): (Vec<PendingActRead>, Vec<PendingActRead>) =
                    std::mem::take(&mut *owed)
                        .into_iter()
                        .partition(|read| read.answer_by.is_some_and(|by| now >= by));
                *owed = kept;
                expired
            };
            first.absorb(super::deliver_each(expired, |read: PendingActRead| {
                read.abandon(state);
            }));
        }
        first.resume();
    }

    /// The readings owed to actions asked through `lease`, taken off `state`, to be answered
    /// without their reading: the actions ran, and nobody reads the lease's answers any more.
    pub(super) fn take_act_reads_of(
        state: &PresentationState,
        lease: LeaseId,
    ) -> Vec<PendingActRead> {
        let mut owed = state.agent_reads.borrow_mut();
        let (taken, kept) = std::mem::take(&mut *owed)
            .into_iter()
            .partition(|read: &PendingActRead| read.lease == lease);
        *owed = kept;
        taken
    }

    /// The earliest instant [`Self::expire_act_reads`] answers one of `state`'s readings at.
    pub(super) fn next_act_read_deadline(state: &PresentationState) -> Option<Instant> {
        state
            .agent_reads
            .borrow()
            .iter()
            .filter_map(|read| read.answer_by)
            .min()
    }

    /// Takes the readings the presentation owes, now that a frame has passed
    /// since the actions that owe them ran: the committed tree, as the frame
    /// left it, against the tree each action started on.
    pub(super) fn complete_agent_reads(state: &PresentationState) {
        let owed = std::mem::take(&mut *state.agent_reads.borrow_mut());
        if owed.is_empty() {
            return;
        }
        let placement = placement_of(state, window_of(state.id()));
        let now = state.pipeline().with(|pipeline| {
            pipeline
                .semantics_owner()
                .map(|owner| owner.snapshot_wire(placement))
        });
        for PendingActRead { owed, reply, .. } in owed {
            let ReadingOwed {
                mut outcome,
                snapshot,
                before,
                trail,
                value_of,
            } = owed;
            let asked = snapshot;
            let reading = match (snapshot, before, &now) {
                (Snapshot::Delta, Some(before), Some(Ok(now))) => Some(SnapshotReading::Delta(
                    before.delta_to(now, false, DELTA_NODES),
                )),
                (Snapshot::Full, ..) => {
                    let query = ReadQuery::new().max_nodes(SNAPSHOT_NODES);
                    state
                        .pipeline()
                        .with(|pipeline| {
                            pipeline
                                .semantics_owner()
                                .map(|owner| owner.read_wire(&query, placement))
                        })
                        .and_then(Result::ok)
                        .map(SnapshotReading::Full)
                }
                _ => None,
            };
            let value = value_of
                .map(|field| field_value(state, placement, field))
                .transpose();
            outcome.readback_failed =
                (reading.is_none() && asked != Snapshot::None) || value.is_err();
            outcome.value = value.ok().flatten().flatten();
            outcome.snapshot = reading;
            outcome.trail = trail.map(|trail| trail.answer(state));
            let element = outcome.element.map(|element| element.element);
            send_reply(&reply, element, Ok(outcome));
        }
    }
}

#[cfg(test)]
#[path = "tests/agent_admission.rs"]
mod admission_tests;
