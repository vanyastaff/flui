//! A step of a trace: a command, what it came to, and what the window showed around it.

use std::time::Duration;

use flui_protocol::method;

use super::format::{CommandRow, ResultRow, TraceError, WindowEvidence};
use crate::rows;

/// A command and what it came to.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Step<'a> {
    /// The command.
    pub command: &'a CommandRow,
    /// Its result; none when the trace ends before it answered.
    pub result: Option<&'a ResultRow>,
    /// What the window showed as the command was sent, as far as the trace knows. Before a command that
    /// acts it is the window it names or, where it names none, the trace's own, though the element it
    /// then finds may be in another. Before any other it is what the last look at the window it names
    /// found, or the last look at any where it names none.
    pub before: Option<&'a WindowEvidence>,
}

impl<'a> Step<'a> {
    /// What the window showed after the command, the one of the element that an act found; none for one
    /// that read the app alone. After one that the app left unanswered it is the window with neither
    /// elements nor a picture: nobody knows.
    #[must_use]
    pub fn after(&self) -> Option<&'a WindowEvidence> {
        self.result?.shown.as_ref()
    }

    /// How long the command took to answer; none where the trace ends before it did.
    #[must_use]
    pub fn took(&self) -> Option<Duration> {
        let took_ms = self.result?.t_ms.saturating_sub(self.command.t_ms);
        Some(Duration::from_millis(took_ms))
    }

    /// Why the command did not do what it was sent for: it failed, was a check that did not pass, or has
    /// no answer in the trace.
    #[must_use]
    pub fn failure(&self) -> Option<String> {
        let Some(result) = self.result else {
            return Some("the trace ends before it was answered".into());
        };
        match (&result.error, &result.ok) {
            (Some(error), _) => Some(cause(error)),
            (None, Some(answer)) => rows::unmet(&self.command.method, answer),
            (None, None) => None,
        }
    }

    /// Whether the command read the app and did no more: it neither acted nor checked, and did not
    /// fail.
    #[must_use]
    pub fn only_reads(&self) -> bool {
        let method = &self.command.method;
        let acts = method::find(method).is_none_or(|row| row.effect.changes_app());
        !acts && !rows::is_check(method) && self.failure().is_none()
    }
}

/// `error` by its cause, and in its own words where the trace keeps them.
fn cause(error: &TraceError) -> String {
    let cause = match (&error.code, &error.failure) {
        (Some(code), _) => code.to_string(),
        (None, Some(failure)) => failure.clone(),
        (None, None) => "failed".into(),
    };
    if error.is_redacted() {
        return format!("{cause} (the trace leaves out its message, as it does the app's text)");
    }
    // It names the cause itself.
    error.message.clone()
}
