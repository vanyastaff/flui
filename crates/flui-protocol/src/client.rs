//! A client's connection to one window of an application (ADR-0400 §1): the one surface a test
//! drives at every depth, from a view mounted in process to an application on a device.
//!
//! A [`Connection`] names protocol types and `std` alone: it is a contract with no runtime behind
//! it, so the test kit and the driver implement the same trait and a scenario written over it
//! runs on either. It drives one window, the one it was opened on: every call, wait, input and
//! end addresses it, and a call whose parameters name another window is refused.

use std::fmt;
use std::path::Path;
use std::time::Duration;

use crate::act::{ActOutcome, Effect, JournalSpan};
use crate::error::{ErrorCode, ErrorObject};
use crate::input::{ActionSequence, InputPath};
use crate::method::WindowMethod;
use crate::report::{CheckFailure, UnpassedCheck};
use crate::tree::WindowId;
use crate::wait::{Condition, WaitOutcome};

mod end;
mod text_scale;
pub use end::{EndChecks, ExpectedFinding, SETTLE_LIMIT};
pub use text_scale::audit_text_scale;

/// How long an expectation holds out on a connection that was told no other limit.
pub const EXPECT_LIMIT: Duration = Duration::from_secs(5);

/// A connection to one window of an application: see the [module docs](self).
pub trait Connection {
    /// The window the connection drives: the one every call, wait, input and end addresses. An
    /// application still starting has none yet, so its connection holds out until the first shows
    /// content, for as long as it was opened to wait.
    ///
    /// # Errors
    ///
    /// As [`Self::call`]; [`ErrorCode::NotFound`] when no window showed content in time.
    fn window(&mut self) -> Result<WindowId, CallError>;

    /// One request to the connection's window. Parameters that name no window are sent to it
    /// ([`TargetsWindow::address`]). A read runs no frame; an act or a wait may run frames and move
    /// the clock for as long as serving it takes, and the connection's input path may compose
    /// an act from several requests.
    ///
    /// # Errors
    ///
    /// [`CallError::Failed`] with what the application or the connection refused, an
    /// `invalid_argument` among them for parameters that name another window;
    /// [`CallError::Unanswered`] when no answer arrived.
    ///
    /// [`TargetsWindow::address`]: crate::method::TargetsWindow::address
    fn call<M: WindowMethod>(&mut self, params: M::Params) -> Result<M::Output, CallError>;

    /// As [`Self::call`], for a call that puts the application back as it was found: it is made
    /// though whoever asked waits for the connection's calls no longer.
    ///
    /// # Errors
    ///
    /// As [`Self::call`].
    fn give_back<M: WindowMethod>(&mut self, params: M::Params) -> Result<M::Output, CallError> {
        self.call::<M>(params)
    }

    /// Hold out until the application answers `condition` (ADR-0400 §3), at most `limit` of the
    /// connection's clock. A wait that runs out is an answer, unsatisfied, not an error.
    ///
    /// # Errors
    ///
    /// As [`Self::call`].
    fn wait(&mut self, condition: &Condition, limit: Duration) -> Result<WaitOutcome, CallError>;

    /// How long a test over the connection waits for what it expects, when the test does not say: the
    /// target's own, since one that draws on a processor needs longer than one that does not.
    fn expect_limit(&self) -> Duration {
        EXPECT_LIMIT
    }

    /// Perform `actions` on the window, by the connection's input path.
    ///
    /// # Errors
    ///
    /// As [`Self::call`].
    fn perform(&mut self, actions: &ActionSequence) -> Result<ActionReport, CallError>;

    /// Where the connection's clock stands.
    fn now(&self) -> ClockReading;

    /// The checks the end of a test asks of this connection ([`Self::finish`]): every one, unless
    /// the connection cannot make some of them on any window. One that reaches an application
    /// over a wire reads no drop ledger and no exact frame, so it leaves those out, and a test
    /// that ends there is judged by what it could check. A check asked of [`Self::finish`]
    /// against this answer is still named as cannot-verify.
    fn end_checks(&self) -> EndChecks {
        EndChecks::default()
    }

    /// The end of a test (ADR-0400 §7): the connection performs and releases what it can of
    /// `checks`, and hands back every check that did not pass, a check it cannot make among
    /// them as cannot-verify. An empty list is a clean end.
    fn finish(&mut self, checks: &EndChecks) -> Vec<UnpassedCheck>;

    /// Whether whoever asked waits for the connection's calls no longer, so that one of them goes
    /// unanswered for that alone. A connection nobody can interrupt is never withdrawn, as this
    /// default says.
    fn is_withdrawn(&self) -> bool {
        false
    }

    /// Write the records of the window's frame to `directory` (ADR-0406 §2), the capture's
    /// header naming `step` of the asking tester's journal. A connection that reads no frame in
    /// process, an application it reaches over a wire among them, writes nothing and answers
    /// [`FrameCaptureWrite::NoFrame`], as this default does.
    fn write_frame_capture(&mut self, _step: u64, _directory: &Path) -> FrameCaptureWrite {
        FrameCaptureWrite::NoFrame
    }
}

/// A borrowed connection drives the window its lender does: a test that goes on with what only its target has
/// lends it to a tester for the steps between. The end of that tester is an [end](Connection::finish) of the
/// connection, so what is left to go on with is the connection's own: one to an application that runs by
/// itself has let go of its input, and one that hosts the application has closed it.
impl<C: Connection> Connection for &mut C {
    fn window(&mut self) -> Result<WindowId, CallError> {
        C::window(self)
    }

    fn call<M: WindowMethod>(&mut self, params: M::Params) -> Result<M::Output, CallError> {
        C::call::<M>(self, params)
    }

    fn give_back<M: WindowMethod>(&mut self, params: M::Params) -> Result<M::Output, CallError> {
        C::give_back::<M>(self, params)
    }

    fn wait(&mut self, condition: &Condition, limit: Duration) -> Result<WaitOutcome, CallError> {
        C::wait(self, condition, limit)
    }

    fn expect_limit(&self) -> Duration {
        C::expect_limit(self)
    }

    fn perform(&mut self, actions: &ActionSequence) -> Result<ActionReport, CallError> {
        C::perform(self, actions)
    }

    fn now(&self) -> ClockReading {
        C::now(self)
    }

    fn end_checks(&self) -> EndChecks {
        C::end_checks(self)
    }

    fn finish(&mut self, checks: &EndChecks) -> Vec<UnpassedCheck> {
        C::finish(self, checks)
    }

    fn is_withdrawn(&self) -> bool {
        C::is_withdrawn(self)
    }

    fn write_frame_capture(&mut self, step: u64, directory: &Path) -> FrameCaptureWrite {
        C::write_frame_capture(self, step, directory)
    }
}

/// One frame at 60 Hz: the step a virtual clock moves by between two frames.
pub const FRAME: Duration = Duration::from_millis(16);

/// A target whose clock the test moves (ADR-0400 §1).
///
/// It is not a [`Connection`] bound: a device's clock is the wall's, so a scenario that pumps,
/// settles or freezes a frame compiles only for a target that has one.
pub trait VirtualClock {
    /// Move the clock by `by`, running the frames due on the way.
    ///
    /// # Errors
    ///
    /// [`CallError`] once the target can no longer run frames, as after the end of the test.
    fn advance(&mut self, by: Duration) -> Result<ClockAdvance, CallError>;
}

/// A borrowed target moves the clock its lender does.
impl<C: VirtualClock> VirtualClock for &mut C {
    fn advance(&mut self, by: Duration) -> Result<ClockAdvance, CallError> {
        C::advance(self, by)
    }
}

/// What moving a virtual clock ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct ClockAdvance {
    /// The frames presented on the way.
    pub frames: u64,
}

impl ClockAdvance {
    /// A move that presented `frames`.
    #[must_use]
    pub const fn new(frames: u64) -> Self {
        Self { frames }
    }
}

/// What [`Connection::write_frame_capture`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum FrameCaptureWrite {
    /// The capture is in the directory.
    Written,
    /// The connection reads no frame in process, so it wrote nothing.
    NoFrame,
    /// The capture could not be written; the text says what the directory or the file system
    /// refused.
    Refused(String),
}

/// Why a call has no answer to hand back.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CallError {
    /// The application, or the connection on its behalf, refused the call or failed it: the
    /// error says which code, whether to retry, and how much of an action reached the app.
    Failed(ErrorObject),
    /// The call's answer did not arrive. The connection has asked the agent to release the
    /// input its lease holds; `released` says whether the agent answered that it did, never
    /// assumed.
    Unanswered {
        /// Whether the call may have reached the application and is never resent: one that does
        /// not repeat ([`Method::repeats`](crate::method::Method::repeats)).
        may_have_run: bool,
        /// Whether the agent answered that it released what the lease holds.
        released: bool,
    },
}

impl fmt::Display for CallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Failed(error) => error.fmt(f),
            Self::Unanswered {
                may_have_run,
                released,
            } => {
                let ran = if *may_have_run {
                    "it may have run"
                } else {
                    "it did not run"
                };
                let held = if *released {
                    "the agent released its input"
                } else {
                    "the agent did not answer that it released its input"
                };
                write!(f, "the call had no answer: {ran}, and {held}")
            }
        }
    }
}

impl std::error::Error for CallError {}

/// A check whose call failed is cannot-verify when the target lacks what it needed
/// (`not_supported`); an unanswered call is a failure, never cannot-verify.
impl CheckFailure for CallError {
    fn is_cannot_verify(&self) -> bool {
        matches!(self, Self::Failed(error) if error.code == ErrorCode::NotSupported)
    }

    fn missing_capability(&self) -> Option<String> {
        match self {
            Self::Failed(error) if error.code == ErrorCode::NotSupported => Some(
                error
                    .capability
                    .clone()
                    .unwrap_or_else(|| "unnamed".to_owned()),
            ),
            _ => None,
        }
    }
}

/// Where a connection's clock stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ClockReading {
    /// The frame the window last presented, when the connection knows it exactly.
    pub frame: Option<u64>,
    /// How long the connection has been open, on its clock.
    pub time: Duration,
    /// Whether the clock is virtual: moved by the test, never by the wall.
    pub virtual_clock: bool,
}

impl ClockReading {
    /// `time` on a clock that is virtual or not, at no frame the connection knows.
    #[must_use]
    pub const fn new(time: Duration, virtual_clock: bool) -> Self {
        Self {
            frame: None,
            time,
            virtual_clock,
        }
    }
}

/// What performing an action sequence did.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ActionReport {
    /// The input path the sequence took.
    pub via: InputPath,
    /// How much of it reached the app.
    pub effect: Effect,
    /// The input-journal entries it produced, when the path reads them.
    pub observed: Option<JournalSpan>,
}

impl From<ActOutcome> for ActionReport {
    fn from(outcome: ActOutcome) -> Self {
        Self {
            via: outcome.via,
            effect: outcome.effect,
            observed: outcome.observed,
        }
    }
}
