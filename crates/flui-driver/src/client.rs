//! The driver as a [`Connection`] (ADR-0400 §1): one launched or attached target, driven through
//! one window, the window that had content when the connection was first used. Every call, wait,
//! input and end addresses that window: a call whose parameters name none is sent to it, and one
//! that names another is refused, so the connection's end releases all the input it held. A
//! window the app opens later never takes its place, and once it closes every operation answers
//! `gone`: the connection is not moved to another window.
//!
//! A call goes the way [`Driver::call`] sends it, through the session's input policy and lanes.
//! A call the app had no time left for, its agent silent or answering `timeout`, asks the agent to
//! release the window's held input, and says whether it answered that it did. A tool on the host that
//! hung is the lane's failure, answered with its message. An OS lane releases what it pressed on
//! every exit of each send, so between calls it holds nothing.

use std::any::{Any, TypeId};
use std::time::Duration;

use flui_protocol::client::{ActionReport, CallError, ClockReading, Connection, EndChecks};
use flui_protocol::error::HandleKind;
use flui_protocol::input::{ActionSequence, InputParams, InputPolicy};
use flui_protocol::method::{InputPerformActions, Method as _, TargetsWindow, WindowMethod};
use flui_protocol::report::{Check, UnpassedCheck};
use flui_protocol::snapshot::Snapshot;
use flui_protocol::tree::WindowId;
use flui_protocol::wait::{Condition, WaitOutcome};
use serde_json::{Value, json};

use crate::compose;
use crate::driver::Driver;
use crate::error::{AwaitedCondition, Error, Result};

impl Connection for Driver {
    fn window(&mut self) -> Result<WindowId, CallError> {
        self.connection_window()
            .map_err(|error| call_error(self, None, error))
    }

    fn call<M: WindowMethod>(&mut self, mut params: M::Params) -> Result<M::Output, CallError> {
        let window = self
            .connection_window()
            .map_err(|error| call_error(self, None, error))?;
        params.address(window);
        if let Some(named) = params.window().filter(|named| *named != window) {
            return Err(CallError::Failed(
                Error::invalid_argument(format!(
                    "the connection drives window {window}, and the call names window {named}"
                ))
                .to_wire(),
            ));
        }
        typed_call::<M>(self, params).map_err(|error| call_error(self, Some(window), error))
    }

    fn give_back<M: WindowMethod>(&mut self, params: M::Params) -> Result<M::Output, CallError> {
        self.outlasting_interrupts(|driver| Connection::call::<M>(driver, params))
    }

    fn wait(&mut self, condition: &Condition, limit: Duration) -> Result<WaitOutcome, CallError> {
        let window = self
            .connection_window()
            .map_err(|error| call_error(self, None, error))?;
        compose::wait_until(self, window, condition.clone(), limit)
            .map_err(|error| call_error(self, Some(window), error))
    }

    /// The session's own timeout ([`Driver::set_timeout`]).
    fn expect_limit(&self) -> Duration {
        self.timeout
    }

    fn perform(&mut self, actions: &ActionSequence) -> Result<ActionReport, CallError> {
        let window = self
            .connection_window()
            .map_err(|error| call_error(self, None, error))?;
        self.window(window)
            .perform(actions.clone())
            .map(ActionReport::from)
            .map_err(|error| call_error(self, Some(window), error))
    }

    fn now(&self) -> ClockReading {
        // The driver reads no frame number it could hold exact.
        ClockReading::new(self.clock(), self.virtual_clock())
    }

    fn is_withdrawn(&self) -> bool {
        self.is_interrupted()
    }

    /// None of them: a device holds no exact frame to settle or audit at, and its ledger and its
    /// runtime are the application's own. A test's end there releases the input it held.
    fn end_checks(&self) -> EndChecks {
        EndChecks::none()
    }

    fn finish(&mut self, checks: &EndChecks) -> Vec<UnpassedCheck> {
        let released = self
            .connection_window()
            .and_then(|window| release(self, window));
        let mut unpassed: Vec<UnpassedCheck> =
            UnpassedCheck::try_from_check(Check::from_result("release held input", &released))
                .into_iter()
                .collect();
        // A device has no exact frame to settle at or audit, and no ledger or runtime state to
        // read (ADR-0400 §7): each check asked for is named, never passed.
        let unread = [
            (
                checks.settle,
                "settle",
                "a device holds no exact frame to settle at",
            ),
            (
                !checks.audit.is_empty(),
                "audit",
                "a device audits through the test's own audit, not at its end",
            ),
            (
                checks.semantics,
                "semantics",
                "a device holds no exact frame to compare what it published with",
            ),
            (
                checks.drop_ledger,
                "drop ledger",
                "a device reads no drop ledger",
            ),
            (
                checks.left_behind,
                "nothing left behind",
                "a device reads no timer, ticker, background work or tree of the window",
            ),
        ];
        unpassed.extend(
            unread
                .into_iter()
                .filter(|(asked, ..)| *asked)
                .map(|(_, name, reason)| UnpassedCheck::cannot_verify(name, reason, None)),
        );
        unpassed
    }
}

/// What a call that failed with `error` answers. One the app had no time left for, whether its agent
/// said so or nothing, releases the held input of the connection's window, when one was resolved
/// (`window`), and says whether the agent answered that it did; every other failure, a host tool's
/// timeout included, is answered as it stands.
fn call_error(driver: &mut Driver, window: Option<WindowId>, error: Error) -> CallError {
    if let Error::Timeout {
        awaited: AwaitedCondition::Agent | AwaitedCondition::App,
        ..
    } = error
    {
        let released = window.is_some_and(|window| release(driver, window).is_ok());
        return CallError::Unanswered {
            may_have_run: error.may_have_run(),
            released,
        };
    }
    CallError::Failed(error.to_wire())
}

/// Ask the agent to release the input `window`'s lease holds. A window that closed holds none:
/// its lease went with it, so the agent's `gone` for it is a release. It is asked also when the caller
/// waits for the driver's calls no longer, since what is held would stay pressed for the next one.
fn release(driver: &mut Driver, window: WindowId) -> Result<()> {
    match driver.outlasting_interrupts(|driver| driver.window(window).release_input()) {
        Ok(_)
        | Err(Error::Gone {
            kind: Some(HandleKind::Window),
            ..
        }) => Ok(()),
        Err(error) => Err(error),
    }
}

/// [`Driver::call`] of the window method `M`. The method table is sealed, so `M` is one of its
/// rows: the call is made as that row, whose parameters and output serialize.
fn typed_call<M: WindowMethod>(driver: &mut Driver, params: M::Params) -> Result<M::Output> {
    let params: Box<dyn Any> = Box::new(params);
    macro_rules! window_methods {
        ($($ty:ident = $name:literal, $effect:ident, $($leaves:ident)+, $tier:ident, $params:ty => $output:ty;)+) => {
            $(
                if TypeId::of::<M>() == TypeId::of::<flui_protocol::method::$ty>() {
                    let params = *params
                        .downcast::<$params>()
                        .expect("BUG: a method's parameters are the type its row names");
                    let output: Box<dyn Any> =
                        Box::new(driver.call::<flui_protocol::method::$ty>(params)?);
                    return Ok(*output
                        .downcast::<M::Output>()
                        .expect("BUG: a method's output is the type its row names"));
                }
            )+
        };
    }
    flui_protocol::for_each_window_method!(window_methods);
    panic!("BUG: every window method is a row of the sealed method table")
}

/// Whether [`call_by_name`] calls `method`.
pub(crate) fn is_called_by_name(method: &str) -> bool {
    macro_rules! window_methods {
        ($($ty:ident = $name:literal, $effect:ident, $($leaves:ident)+, $tier:ident, $params:ty => $output:ty;)+) => {
            matches!(method, InputPerformActions::NAME $(| $name)+)
        };
    }
    flui_protocol::for_each_window_method!(window_methods)
}

/// Call `method` of the protocol, by its name, with `params` as the protocol writes them, in the window
/// `connection` drives: what a test sends a recorded command by, whose verbs do not say it. `method` is
/// one of a window, or `input.perform_actions`, whose sequence the connection performs by its input path.
///
/// # Errors
///
/// As [`Connection::call`]; [`ErrorCode::InvalidArgument`] for a method that is not of a window, and for
/// parameters it does not read. A field it does not have is passed over, as the protocol does.
///
/// [`ErrorCode::InvalidArgument`]: flui_protocol::error::ErrorCode::InvalidArgument
pub fn call_by_name<C: Connection>(
    connection: &mut C,
    method: &str,
    params: Value,
) -> Result<Value, CallError> {
    let refused = |why: String| CallError::Failed(Error::invalid_argument(why).to_wire());
    let unread = |error| {
        refused(format!(
            "the parameters are not those of `{method}`: {error}"
        ))
    };
    let answered = |answer: serde_json::Result<Value>| {
        answer.map_err(|error| refused(format!("the answer of `{method}` is no JSON: {error}")))
    };
    if method == InputPerformActions::NAME {
        let InputParams {
            window,
            actions,
            via,
            snapshot,
            ..
        } = serde_json::from_value(params).map_err(unread)?;
        if via.is_some_and(|via| via != InputPolicy::default()) || snapshot != Snapshot::None {
            return Err(refused(format!(
                "the connection chooses the path of `{method}`, and reads no tree after it"
            )));
        }
        let driven = connection.window()?;
        if window != driven {
            return Err(refused(format!(
                "the connection drives window {driven}, and the call names window {window}"
            )));
        }
        let action_report = connection.perform(&actions)?;
        return answered(serde_json::to_value(json!({
            "via": action_report.via, "effect": action_report.effect, "observed": action_report.observed,
        })));
    }
    macro_rules! window_methods {
        ($($ty:ident = $name:literal, $effect:ident, $($leaves:ident)+, $tier:ident, $params:ty => $output:ty;)+) => {
            match method {
                $($name => {
                    let params: $params = serde_json::from_value(params).map_err(unread)?;
                    answered(serde_json::to_value(
                        connection.call::<flui_protocol::method::$ty>(params)?,
                    ))
                })+
                _ => Err(refused(format!("`{method}` is not a method of a window"))),
            }
        };
    }
    flui_protocol::for_each_window_method!(window_methods)
}
