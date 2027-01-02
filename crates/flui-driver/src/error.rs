//! What a driver call fails with: one variant per code of ADR-0080 and ADR-0238 §3 with the fields
//! that code carries, and the failures only the driver sees (its transport, a lane, the user
//! taking the desktop back, an expectation that never held).

use std::io;
use std::path::{Path, PathBuf};

use flui_protocol::act::{ActOutcome, ActionabilityCheck, Effect, EffectKind};
use flui_protocol::error::{ErrorCode, ErrorFields, ErrorObject, HandleKind, Retry};
use flui_protocol::version::ProtocolVersion;

/// A driver call's result.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// What a [`Error::Timeout`] waited on.
///
/// The app's and the host's are answered differently: a call the app left unanswered, or that its agent
/// gave up waiting for, may have run in the app, and the input it held is released there; a tool on the
/// host that hung (an accessibility provider, `adb`, `xcrun`, a browser session, a capture) is the lane's
/// failure, kept with its message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum AwaitedCondition {
    /// The app's agent, which did not answer within the call's budget.
    Agent,
    /// What the app was to come to, a frame or a turn at its input, say: its agent answered
    /// `timeout`.
    App,
    /// A tool on the host that the lane, a capture or a scripted double drives.
    Host,
}

/// Why a driver call failed.
///
/// The variants up to [`Error::Platform`] are the app's answers, one per wire code, each with the
/// fields its code carries and the `retry` the app said; [`Error::from_wire`] reads them. The driver
/// raises the same codes for what it refuses itself, with the code's own retry.
/// [`Error::PartlySent`] is an answer of either side whose call went out in part, around the
/// failure that ended it. The rest are the driver's own failures.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// A parameter is malformed or contradicts another, or the target refused a rule the call
    /// broke (a scenario's window size, among others).
    #[error("invalid argument: {message}")]
    InvalidArgument {
        /// What was wrong, for people.
        message: String,
        /// Whether the same call can succeed later.
        retry: Retry,
    },
    /// The target cannot do this at all; `capability` names what it lacks.
    #[error("not supported{}: {message}", capability.as_deref().map_or_default(|c| format!(" ({c})")))]
    NotSupported {
        /// The capability the target lacks.
        capability: Option<String>,
        /// What was asked, for people.
        message: String,
        /// Whether the same call can succeed later.
        retry: Retry,
    },
    /// The target is busy; `retry` says whether the same call may succeed later. A busy that
    /// ended an OS sequence after part of it went out comes as [`Error::PartlySent`], which says
    /// it may have run and invites no retry.
    #[error("busy: {message}")]
    Busy {
        /// Why, for people.
        message: String,
        /// How much of the call reached the app, when the app said so: part of an input it
        /// played before it was found busy.
        effect: Option<Effect>,
        /// Whether the same call can succeed later.
        retry: Retry,
    },
    /// Nothing matched; `candidates` lists the nearest elements.
    #[error("not found: {message}")]
    NotFound {
        /// What was looked for, for people.
        message: String,
        /// The nearest elements by role, name and identifier, as outline lines.
        candidates: Vec<String>,
        /// How much of the call reached the app, when the app said so.
        effect: Option<Effect>,
        /// Whether the same call can succeed later.
        retry: Retry,
    },
    /// The handle was never issued to this session.
    #[error("unknown handle {}: {message}", handle.as_deref().unwrap_or("?"))]
    UnknownHandle {
        /// What kind of handle.
        kind: Option<HandleKind>,
        /// The handle as it was sent.
        handle: Option<String>,
        /// For people.
        message: String,
        /// Whether the same call can succeed later.
        retry: Retry,
    },
    /// What the handle named is gone: an element, a window, or the app's process.
    #[error("gone{}: {message}", exit.map_or_default(|code| format!(" (exit code {code})")))]
    Gone {
        /// What kind of handle; [`HandleKind::Process`] when the app itself went.
        kind: Option<HandleKind>,
        /// The handle as it was sent.
        handle: Option<String>,
        /// The process's exit code, when the app exited and the OS reported one.
        exit: Option<i32>,
        /// How much of an acting call reached what went, when that is known: an element that went
        /// away while it was acted on may have run the act first.
        effect: Option<Effect>,
        /// For people.
        message: String,
        /// Whether the same call can succeed later.
        retry: Retry,
    },
    /// The element refuses interaction.
    #[error("disabled: {message}")]
    Disabled {
        /// For people.
        message: String,
        /// Whether the same call can succeed later.
        retry: Retry,
    },
    /// The element does not offer this action.
    #[error("action unsupported: {message}")]
    ActionUnsupported {
        /// For people.
        message: String,
        /// Whether the same call can succeed later.
        retry: Retry,
    },
    /// The target window is not in the foreground.
    #[error("not in the foreground: {message}")]
    NotForeground {
        /// For people.
        message: String,
        /// Whether the same call can succeed later.
        retry: Retry,
    },
    /// Keyboard focus is outside the target.
    #[error("focus is elsewhere: {message}")]
    FocusElsewhere {
        /// For people.
        message: String,
        /// Whether the same call can succeed later.
        retry: Retry,
    },
    /// The point is outside the target: never clamped into it.
    #[error("outside the target: {message}")]
    OutsideTarget {
        /// For people.
        message: String,
        /// Whether the same call can succeed later.
        retry: Retry,
    },
    /// No answer came in time. A call that does not repeat (`Method::repeats`, ADR-0421 §4)
    /// carries `may_have_run` and is never resent: read the tree for its effect.
    #[error("timeout: {message}")]
    Timeout {
        /// What did not come in time: the agent's answer, what the app was to come to, or a host tool's.
        awaited: AwaitedCondition,
        /// How much of a call that does not repeat may have reached the app.
        effect: Option<Effect>,
        /// For people.
        message: String,
        /// Whether the same call can succeed later.
        retry: Retry,
    },
    /// Input is held by a previous call.
    #[error("input held: {message}")]
    InputHeld {
        /// For people.
        message: String,
        /// How much of the call reached the app, when the app said so.
        effect: Option<Effect>,
        /// Whether the same call can succeed later.
        retry: Retry,
    },
    /// The app or the agent is shutting down.
    #[error("shutting down: {message}")]
    ShuttingDown {
        /// For people.
        message: String,
        /// Whether the same call can succeed later.
        retry: Retry,
    },
    /// A strict locator matched more than one element, or an element offers two commands of the label
    /// asked for.
    #[error("ambiguous: {message}")]
    Ambiguous {
        /// For people.
        message: String,
        /// The first ten elements matched, as outline lines; none of a command.
        candidates: Vec<String>,
        /// Whether the same call can succeed later.
        retry: Retry,
    },
    /// An actionability check never held within the timeout.
    #[error("not actionable{}: {message}", failed.map_or_default(|check| format!(" ({})", check.name())))]
    NotActionable {
        /// The check that never held.
        failed: Option<ActionabilityCheck>,
        /// What the hit-test reached instead, as its outline line.
        covered_by: Option<String>,
        /// For people.
        message: String,
        /// How much of the call reached the app, when the app said so.
        effect: Option<Effect>,
        /// Whether the same call can succeed later.
        retry: Retry,
    },
    /// A handle from an earlier generation that is still unknown after re-reading, or a request meant
    /// for an earlier run of the app, which the present one did not look at.
    #[error("stale handle {}: {message}", handle.as_deref().unwrap_or("?"))]
    Stale {
        /// What is stale: an element's or a window's handle, or the process a request was meant for.
        kind: Option<HandleKind>,
        /// The handle as it was sent.
        handle: Option<String>,
        /// For people.
        message: String,
        /// Whether the same call can succeed later.
        retry: Retry,
    },
    /// The driver and the app share no protocol version, or a trace being replayed was recorded at
    /// another than the app speaks.
    #[error("no shared protocol: {message}")]
    Version {
        /// The schema the app speaks.
        app: Option<ProtocolVersion>,
        /// The schema the driver asked for, or the one the replayed trace was recorded at.
        client: Option<ProtocolVersion>,
        /// For people.
        message: String,
        /// Whether the same call can succeed later.
        retry: Retry,
    },
    /// The call needs the app's driver: another client drives it, or this connection observes.
    #[error("not the app's driver: {message}")]
    NotDriver {
        /// For people.
        message: String,
        /// Whether the same call can succeed later.
        retry: Retry,
    },
    /// The app failed in a way no other code names: a panic in its code during the call among
    /// others, contained by the app, which keeps serving.
    #[error("platform: {message}")]
    Platform {
        /// How much of an acting call reached the app, when the app said.
        effect: Option<Effect>,
        /// For people.
        message: String,
        /// Whether the same call can succeed later.
        retry: Retry,
    },
    /// The person at the machine used it during an OS-input run: the lane stopped before its
    /// next event and released everything it held. The run cannot be verified.
    #[error("interrupted by user input on the {lane} lane: {event}")]
    InterruptedByUser {
        /// The lane that saw it.
        lane: String,
        /// What it saw.
        event: String,
    },
    /// The process was asked to end (Ctrl-C, `SIGTERM`) during an OS-input run, and has a handler of
    /// its own that let it go on: the lane stopped there and released everything it held. The run
    /// cannot be verified.
    #[error("the process was asked to end while the {lane} lane sent input")]
    AskedToEnd {
        /// The lane that stopped.
        lane: String,
    },
    /// A lane failed, or cannot run on this host (no device, a locked desktop, a refused portal).
    #[error("the {lane} lane failed: {message}")]
    Lane {
        /// The lane.
        lane: String,
        /// Whether the host cannot run the lane at all, which makes a check cannot-verify.
        unavailable: bool,
        /// For people.
        message: String,
    },
    /// The lane could not release input it pressed itself: the keys, mouse buttons and touch
    /// contacts in `held` are still down, and a pen named there is still down or in range. Not
    /// [`Error::InputHeld`], which is someone else's input in the way and worth waiting out; this
    /// is the lane's own failure, which a retry of the call does not cure. A lane gathers it from
    /// its parts with [`lane::release_outcome`](crate::lane::release_outcome).
    ///
    /// After a run that failed first ([`lane::send_guarded`](crate::lane::send_guarded)), that
    /// failure is `first`, and the run's effect and verdict are read from it rather than from the
    /// release: a run the person interrupted is cannot-verify, since it did not complete because
    /// of a person, and the input it left down is still named here.
    #[error("the {lane} lane left {} held: {message}", held.join(", "))]
    ReleaseFailed {
        /// The lane.
        lane: String,
        /// What it still holds, by name.
        held: Vec<String>,
        /// The first release each part could not make, in the order the parts ran, for people.
        message: String,
        /// The failure that ended the run before the release, when one did: what the run's
        /// effect and verdict are read from ([`Error::effect`], [`Error::is_cannot_verify`]).
        first: Option<Box<Error>>,
    },
    /// Part of an acting call went out before the failure `first` ended it, which `first` cannot
    /// say itself: `effect` says how much. It answers to `first`'s wire code, verdict and missing
    /// capability, and the wire states it as `first` with `effect` and `retry`. The driver builds
    /// it when an OS sequence fails after some of its events went out
    /// ([`lane::send_guarded`](crate::lane::send_guarded)), with `retry: never`, since the same
    /// call would send them again, and when an act that types fails after it moved the focus
    /// (`incidental`, its retry kept); [`Error::from_wire`] reads an app's answer that carries an
    /// effect on a code whose variant holds none as this, its retry kept.
    #[error("{first} (part of the call went out first)")]
    PartlySent {
        /// How much went out.
        effect: Effect,
        /// Whether the same call can succeed later.
        retry: Retry,
        /// The failure that ended the call.
        first: Box<Error>,
    },
    /// The conversation with the app broke its protocol: a line that is not one, an answer to
    /// nothing asked.
    #[error("protocol: {message}")]
    Protocol {
        /// For people.
        message: String,
    },
    /// The app was asked for a semantics action and did not do it: it was off, had nowhere left to go
    /// (a scroll at its end), or was gone. The wire answers it as an outcome of
    /// [`EffectKind::Declined`], which the acts of an element refuse, so that a test does not go on
    /// past an act that was not done.
    #[error("the app was asked and did not do it{}", outcome.effect.detail.as_deref().map_or_default(|detail| format!(": {detail}")))]
    Declined {
        /// The app's answer, with the snapshot that was asked for.
        outcome: Box<ActOutcome>,
    },
    /// An expectation did not hold within its timeout: expected against what was last seen.
    #[error("expected {expected}, last saw {actual}")]
    Expectation {
        /// What was expected.
        expected: String,
        /// What was last seen.
        actual: String,
    },
    /// A file the driver reads (a trace, a baseline image, a native recording) is not what it
    /// should be: past a bound, of a format this driver does not read, or malformed.
    #[error("{}{}: {message}", path.display(), line.map_or_default(|line| format!(", line {line}")))]
    Unreadable {
        /// The file.
        path: PathBuf,
        /// The 1-based line that is not, when the file is read by lines.
        line: Option<u64>,
        /// What is wrong, for people.
        message: String,
    },
    /// The driver's own input or output failed: starting the app, its endpoint, a file.
    #[error(transparent)]
    Io(#[from] io::Error),
}

impl Error {
    /// The error the app answered with, read into its variant, its `retry` kept.
    #[must_use]
    pub fn from_wire(error: ErrorObject) -> Self {
        let ErrorFields {
            code,
            message,
            retry,
            effect,
            kind,
            handle,
            exit,
            candidates,
            failed,
            covered_by,
            capability,
            app,
            client,
            ..
        } = error.into_fields();
        // A code whose variant holds no effect, answered with one: the effect is the part of the
        // call that went out before it failed.
        let carried = effect.clone();
        let read = match code {
            ErrorCode::InvalidArgument => Self::InvalidArgument { message, retry },
            ErrorCode::NotSupported => Self::NotSupported {
                capability,
                message,
                retry,
            },
            ErrorCode::Busy => Self::Busy {
                message,
                effect,
                retry,
            },
            ErrorCode::NotFound => Self::NotFound {
                message,
                candidates,
                effect,
                retry,
            },
            ErrorCode::UnknownHandle => Self::UnknownHandle {
                kind,
                handle,
                message,
                retry,
            },
            ErrorCode::Gone => Self::Gone {
                kind,
                handle,
                exit,
                effect,
                message,
                retry,
            },
            ErrorCode::Disabled => Self::Disabled { message, retry },
            ErrorCode::ActionUnsupported => Self::ActionUnsupported { message, retry },
            ErrorCode::NotForeground => Self::NotForeground { message, retry },
            ErrorCode::FocusElsewhere => Self::FocusElsewhere { message, retry },
            ErrorCode::OutsideTarget => Self::OutsideTarget { message, retry },
            ErrorCode::Timeout => Self::Timeout {
                awaited: AwaitedCondition::App,
                effect,
                message,
                retry,
            },
            ErrorCode::InputHeld => Self::InputHeld {
                message,
                effect,
                retry,
            },
            ErrorCode::ShuttingDown => Self::ShuttingDown { message, retry },
            ErrorCode::Ambiguous => Self::Ambiguous {
                message,
                candidates,
                retry,
            },
            ErrorCode::NotActionable => Self::NotActionable {
                failed,
                covered_by,
                message,
                effect,
                retry,
            },
            ErrorCode::Stale => Self::Stale {
                kind,
                handle,
                message,
                retry,
            },
            ErrorCode::Version => Self::Version {
                app,
                client,
                message,
                retry,
            },
            ErrorCode::NotDriver => Self::NotDriver { message, retry },
            // `Platform`, and every code a newer schema adds, which an older reader reads as it.
            _ => Self::Platform {
                effect,
                message,
                retry,
            },
        };
        // An effect on a code whose variant holds none (the app played part of an input before
        // the failure): the answer is that failure, partly sent, its retry as the app said.
        match carried {
            Some(effect) if read.effect().is_none() => Self::PartlySent {
                effect,
                retry,
                first: Box::new(read),
            },
            _ => read,
        }
    }

    /// This failure, after part of an OS sequence went out as `effect` says: the failure itself
    /// when it already names an effect of its own and invites no retry (a command that timed
    /// out, which may have run), [`Error::PartlySent`] with `retry: never` otherwise.
    #[must_use]
    pub(crate) fn after_partly_sent(self, effect: Effect) -> Self {
        if self.effect().is_some() && self.retry() == Retry::Never {
            return self;
        }
        Self::PartlySent {
            effect,
            retry: Retry::Never,
            first: Box::new(self),
        }
    }

    /// This failure of an act that had already moved the focus, or selected what a field holds, and
    /// sent none of what it was asked for: with the effect `incidental` and its retry kept, or the
    /// failure itself where it names an effect.
    #[must_use]
    pub(crate) fn after_incidental(self) -> Self {
        if self.effect().is_some() {
            return self;
        }
        Self::PartlySent {
            effect: Effect::new(EffectKind::Incidental),
            retry: self.retry(),
            first: Box::new(self),
        }
    }

    /// The error as the wire states it: the inverse of [`Self::from_wire`] for the app's answers.
    /// A failure only the driver sees takes the code a caller branches on the same way:
    /// `not_supported` with the missing capability when the check could not be made
    /// ([`Self::is_cannot_verify`]), `platform` otherwise, its message the whole failure.
    #[must_use]
    pub fn to_wire(&self) -> ErrorObject {
        if let Self::PartlySent {
            effect,
            retry,
            first,
        } = self
        {
            let mut object = first.to_wire();
            object.effect = Some(effect.clone());
            object.retry = *retry;
            return object;
        }
        let code = self.code().unwrap_or(if self.is_cannot_verify() {
            ErrorCode::NotSupported
        } else {
            ErrorCode::Platform
        });
        let message = match self {
            Self::InvalidArgument { message, .. }
            | Self::NotSupported { message, .. }
            | Self::Busy { message, .. }
            | Self::NotFound { message, .. }
            | Self::UnknownHandle { message, .. }
            | Self::Gone { message, .. }
            | Self::Disabled { message, .. }
            | Self::ActionUnsupported { message, .. }
            | Self::NotForeground { message, .. }
            | Self::FocusElsewhere { message, .. }
            | Self::OutsideTarget { message, .. }
            | Self::Timeout { message, .. }
            | Self::InputHeld { message, .. }
            | Self::ShuttingDown { message, .. }
            | Self::Ambiguous { message, .. }
            | Self::NotActionable { message, .. }
            | Self::Stale { message, .. }
            | Self::Version { message, .. }
            | Self::NotDriver { message, .. }
            | Self::Platform { message, .. } => message.clone(),
            _ => self.to_string(),
        };
        let mut object = ErrorObject::new(code, message);
        object.retry = self.retry();
        object.effect = self.effect().cloned();
        match self {
            Self::NotSupported { capability, .. } => object.capability.clone_from(capability),
            Self::NotFound { candidates, .. } | Self::Ambiguous { candidates, .. } => {
                object.candidates.clone_from(candidates);
            }
            Self::UnknownHandle { kind, handle, .. } | Self::Stale { kind, handle, .. } => {
                object.kind = *kind;
                object.handle.clone_from(handle);
            }
            Self::Gone {
                kind, handle, exit, ..
            } => {
                object.kind = *kind;
                object.handle.clone_from(handle);
                object.exit = *exit;
            }
            Self::NotActionable {
                failed, covered_by, ..
            } => {
                object.failed = *failed;
                object.covered_by.clone_from(covered_by);
            }
            Self::Version { app, client, .. } => {
                object.app = *app;
                object.client = *client;
            }
            _ => {}
        }
        if self.code().is_none() && code == ErrorCode::NotSupported {
            object.capability = self.missing_capability();
        }
        object
    }

    /// The driver refuses a parameter or a rule the call broke.
    pub(crate) fn invalid_argument(message: impl Into<String>) -> Self {
        Self::InvalidArgument {
            message: message.into(),
            retry: ErrorCode::InvalidArgument.default_retry(),
        }
    }

    /// The target lacks `capability`.
    pub(crate) fn not_supported(capability: impl Into<String>, message: impl Into<String>) -> Self {
        Self::NotSupported {
            capability: Some(capability.into()),
            message: message.into(),
            retry: ErrorCode::NotSupported.default_retry(),
        }
    }

    /// Nothing matched.
    pub(crate) fn not_found(message: impl Into<String>) -> Self {
        Self::NotFound {
            message: message.into(),
            candidates: Vec::new(),
            effect: None,
            retry: ErrorCode::NotFound.default_retry(),
        }
    }

    /// The target is busy.
    pub(crate) fn busy(message: impl Into<String>) -> Self {
        Self::Busy {
            message: message.into(),
            effect: None,
            retry: ErrorCode::Busy.default_retry(),
        }
    }

    /// A point outside the target.
    pub(crate) fn outside_target(message: impl Into<String>) -> Self {
        Self::OutsideTarget {
            message: message.into(),
            retry: ErrorCode::OutsideTarget.default_retry(),
        }
    }

    /// The handle `handle` of `kind` is gone; `exit` is a process's exit code.
    pub(crate) fn gone(
        kind: HandleKind,
        handle: Option<String>,
        exit: Option<i32>,
        message: impl Into<String>,
    ) -> Self {
        Self::Gone {
            kind: Some(kind),
            handle,
            exit,
            effect: None,
            message: message.into(),
            retry: ErrorCode::Gone.default_retry(),
        }
    }

    /// The file at `path` is not what the driver reads.
    pub(crate) fn unreadable(path: &Path, message: impl Into<String>) -> Self {
        Self::Unreadable {
            path: path.to_owned(),
            line: None,
            message: message.into(),
        }
    }

    /// Line `line` of the file at `path` is not what the driver reads.
    pub(crate) fn unreadable_line(path: &Path, line: u64, message: impl Into<String>) -> Self {
        Self::Unreadable {
            path: path.to_owned(),
            line: Some(line),
            message: message.into(),
        }
    }

    /// The app's process went: `exit` is its exit code when the OS reported one.
    pub(crate) fn process_gone(message: impl Into<String>, exit: Option<i32>) -> Self {
        Self::gone(HandleKind::Process, None, exit, message)
    }

    /// Whether the app refused a request unlooked at, since it is another run than the connection was
    /// made to: a relay between them stayed while the app behind it was replaced.
    pub(crate) const fn is_of_another_run(&self) -> bool {
        matches!(
            self,
            Self::Stale {
                kind: Some(HandleKind::Process),
                ..
            }
        )
    }

    /// The wire code this error answers to; `None` for the driver's own failures.
    #[must_use]
    pub fn code(&self) -> Option<ErrorCode> {
        if let Self::PartlySent { first, .. } = self {
            return first.code();
        }
        Some(match self {
            Self::InvalidArgument { .. } => ErrorCode::InvalidArgument,
            Self::NotSupported { .. } => ErrorCode::NotSupported,
            Self::Busy { .. } => ErrorCode::Busy,
            Self::NotFound { .. } => ErrorCode::NotFound,
            Self::UnknownHandle { .. } => ErrorCode::UnknownHandle,
            Self::Gone { .. } => ErrorCode::Gone,
            Self::Disabled { .. } => ErrorCode::Disabled,
            Self::ActionUnsupported { .. } => ErrorCode::ActionUnsupported,
            Self::NotForeground { .. } => ErrorCode::NotForeground,
            Self::FocusElsewhere { .. } => ErrorCode::FocusElsewhere,
            Self::OutsideTarget { .. } => ErrorCode::OutsideTarget,
            Self::Timeout { .. } => ErrorCode::Timeout,
            Self::InputHeld { .. } => ErrorCode::InputHeld,
            Self::ShuttingDown { .. } => ErrorCode::ShuttingDown,
            Self::Ambiguous { .. } => ErrorCode::Ambiguous,
            Self::NotActionable { .. } => ErrorCode::NotActionable,
            Self::Stale { .. } => ErrorCode::Stale,
            Self::Version { .. } => ErrorCode::Version,
            Self::NotDriver { .. } => ErrorCode::NotDriver,
            Self::Platform { .. } => ErrorCode::Platform,
            Self::InterruptedByUser { .. }
            | Self::AskedToEnd { .. }
            | Self::Lane { .. }
            | Self::ReleaseFailed { .. }
            | Self::PartlySent { .. }
            | Self::Protocol { .. }
            | Self::Declined { .. }
            | Self::Expectation { .. }
            | Self::Unreadable { .. }
            | Self::Io(_) => return None,
        })
    }

    /// The name of the driver's own failure, one with no [`Self::code`]: a trace keeps it, so a
    /// replay tells two of them apart.
    pub(crate) fn own_failure(&self) -> &'static str {
        match self {
            Self::PartlySent { first, .. } => first.own_failure(),
            Self::InterruptedByUser { .. } => "interrupted_by_user",
            Self::AskedToEnd { .. } => "asked_to_end",
            Self::Lane { .. } => "lane",
            Self::ReleaseFailed { .. } => "release_failed",
            Self::Protocol { .. } => "protocol",
            Self::Declined { .. } => "declined",
            Self::Expectation { .. } => "expectation",
            Self::Unreadable { .. } => "unreadable",
            Self::Io(_) => "io",
            _ => "driver",
        }
    }

    /// Whether the same call can succeed later: what the app said for its answers, what a partly
    /// sent call says ([`Error::PartlySent`]), and never for the driver's own failures.
    #[must_use]
    pub fn retry(&self) -> Retry {
        match self {
            Self::InvalidArgument { retry, .. }
            | Self::NotSupported { retry, .. }
            | Self::Busy { retry, .. }
            | Self::NotFound { retry, .. }
            | Self::UnknownHandle { retry, .. }
            | Self::Gone { retry, .. }
            | Self::Disabled { retry, .. }
            | Self::ActionUnsupported { retry, .. }
            | Self::NotForeground { retry, .. }
            | Self::FocusElsewhere { retry, .. }
            | Self::OutsideTarget { retry, .. }
            | Self::Timeout { retry, .. }
            | Self::InputHeld { retry, .. }
            | Self::ShuttingDown { retry, .. }
            | Self::Ambiguous { retry, .. }
            | Self::NotActionable { retry, .. }
            | Self::Stale { retry, .. }
            | Self::Version { retry, .. }
            | Self::NotDriver { retry, .. }
            | Self::Platform { retry, .. }
            | Self::PartlySent { retry, .. } => *retry,
            Self::InterruptedByUser { .. }
            | Self::AskedToEnd { .. }
            | Self::Lane { .. }
            | Self::ReleaseFailed { .. }
            | Self::Protocol { .. }
            | Self::Declined { .. }
            | Self::Expectation { .. }
            | Self::Unreadable { .. }
            | Self::Io(_) => Retry::Never,
        }
    }

    /// How much of an acting call reached the app, when the failure says; for a release that
    /// failed after the run did, what that first failure says.
    #[must_use]
    pub fn effect(&self) -> Option<&Effect> {
        match self {
            Self::Timeout { effect, .. }
            | Self::Platform { effect, .. }
            | Self::Gone { effect, .. }
            | Self::Busy { effect, .. }
            | Self::NotFound { effect, .. }
            | Self::InputHeld { effect, .. }
            | Self::NotActionable { effect, .. } => effect.as_ref(),
            Self::Declined { outcome } => Some(&outcome.effect),
            Self::PartlySent { effect, .. } => Some(effect),
            Self::ReleaseFailed {
                first: Some(first), ..
            } => first.effect(),
            _ => None,
        }
    }

    /// Whether the call may have run: its effect is anything but nothing, or the app's word that it
    /// did not do it.
    #[must_use]
    pub fn may_have_run(&self) -> bool {
        self.effect().is_some_and(|effect| match effect.kind {
            EffectKind::Partial => effect.sent != Some(0),
            EffectKind::Declined => false,
            _ => true,
        })
    }

    /// Whether this failure means the check could not be made rather than that it failed: a
    /// capability the target lacks, a lane the host cannot run, or the user taking the desktop
    /// back during an OS-input run; for a release that failed after the run did, whether that
    /// first failure means so. A report turns such a check into `cannot_verify`, never a failure
    /// and never a pass.
    #[must_use]
    pub fn is_cannot_verify(&self) -> bool {
        match self {
            Self::ReleaseFailed {
                first: Some(first), ..
            }
            | Self::PartlySent { first, .. } => first.is_cannot_verify(),
            _ => matches!(
                self,
                Self::NotSupported { .. }
                    | Self::InterruptedByUser { .. }
                    | Self::AskedToEnd { .. }
                    | Self::Lane {
                        unavailable: true,
                        ..
                    }
            ),
        }
    }

    /// The capability a cannot-verify failure names, for a report's list.
    #[must_use]
    pub fn missing_capability(&self) -> Option<String> {
        match self {
            Self::ReleaseFailed {
                first: Some(first), ..
            }
            | Self::PartlySent { first, .. } => first.missing_capability(),
            Self::NotSupported { capability, .. } => {
                Some(capability.clone().unwrap_or_else(|| "unnamed".to_owned()))
            }
            Self::InterruptedByUser { .. } | Self::AskedToEnd { .. } => {
                Some("uninterrupted_os_input".to_owned())
            }
            Self::Lane {
                lane,
                unavailable: true,
                ..
            } => Some(format!("{lane}_lane")),
            _ => None,
        }
    }
}

/// A check whose attempt failed with a driver error is cannot-verify exactly when the error is.
impl flui_protocol::report::CheckFailure for Error {
    fn is_cannot_verify(&self) -> bool {
        Self::is_cannot_verify(self)
    }

    fn missing_capability(&self) -> Option<String> {
        Self::missing_capability(self)
    }
}
