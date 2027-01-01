//! The rows of `trace.jsonl` (ADR-0241 §2): a header, then tagged rows. Unknown fields are
//! ignored and an unknown row tag is an error, as in ADR-0215.

use std::collections::BTreeMap;

use flui_protocol::error::ErrorCode;
use flui_protocol::input_recording::REDACTED;
use flui_protocol::record::RecordLayer;
use flui_protocol::session::Isolation;
use flui_protocol::tree::WindowId;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::Error;

/// The format's major version, `flui_trace` in the header: a change that is not additive bumps
/// it and names its ADR, and a reader refuses every other one.
///
/// 2: a handle is its place, `e12.3` (ADR-0238 §4), where it was a packed number.
pub const FORMAT_VERSION: u32 = 2;

/// The first line of a trace.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Header {
    /// The format's major version, [`FORMAT_VERSION`].
    pub flui_trace: u32,
    /// The protocol the app spoke, `major.minor`.
    pub protocol: String,
    /// What was driven.
    pub target: TraceTarget,
    /// The app's main window when the trace began; a replay refuses a window of another size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<TraceWindow>,
    /// Where OS input landed.
    pub isolation: Isolation,
    /// What a replay compares of the input's positions.
    pub fidelity: Fidelity,
    /// When the trace began, in milliseconds since the Unix epoch.
    pub started_unix_ms: u64,
    /// Whether text was kept.
    pub privacy: Privacy,
    /// The app's recording layers the trace holds beside its rows: `input.jsonl` for `input`,
    /// `native/` for `native`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<RecordLayer>,
}

/// What a trace drove.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct TraceTarget {
    /// `headless` (in process), `launched` (a process the session started) or `attached`.
    pub kind: String,
    /// The OS the driver ran on, as Rust names it.
    pub os: String,
    /// The app, as it introduced itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    /// The OS lane its OS input went through.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lane: Option<String>,
}

/// The main window's surface.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct TraceWindow {
    /// Its handle in this run, which tells a command aimed at it from one aimed at another window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<WindowId>,
    /// Logical width.
    pub width: f64,
    /// Logical height.
    pub height: f64,
    /// Device pixels per logical pixel.
    pub scale: f64,
}

/// What a replay compares of a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Fidelity {
    /// Whether positions are compared.
    pub positions: Positions,
}

/// Whether a lane reproduces positions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Positions {
    /// Exactly: a replay compares them.
    Exact,
    /// Only the order and kinds of events: a replay leaves positions out.
    Order,
}

/// Whether a trace kept text (ADR-0215 §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Privacy {
    /// Typed text and text-bearing tree fields are replaced (the default).
    Redact,
    /// They are kept, as the session asked.
    KeepText,
}

/// One row after the header.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Row {
    /// A driver command, as the caller wrote it.
    Command(CommandRow),
    /// What a command came to.
    Result(ResultRow),
    /// An event the app sent.
    Event(EventRow),
    /// Rows or evidence the writer could not keep.
    Gap(GapRow),
    /// The end: a trace is complete only with it.
    End(EndRow),
}

/// What a window showed at one moment, each part a file of the trace's `evidence/`
/// ([`Trace::tree`](super::Trace::tree), [`Trace::picture`](super::Trace::picture)).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct WindowEvidence {
    /// The window.
    pub window: WindowId,
    /// The elements it published, `evidence/<sha256>.json`: the answer of `window.snapshot`, at most
    /// [`SNAPSHOT_NODES`](flui_protocol::snapshot::SNAPSHOT_NODES) of them, its text redacted unless the
    /// trace keeps text. None where the app did not give them, and past the trace's evidence budget.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree: Option<String>,
    /// Its pixels, `evidence/<sha256>.png`. None where the trace keeps no captures, the app draws
    /// none or had none then, or the budget is spent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
}

/// `command{seq, t_ms, method, params, locators?, shown?}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct CommandRow {
    /// The command's number, from 1.
    pub seq: u64,
    /// When it was sent, in milliseconds from the trace's start on the session's clock.
    pub t_ms: u64,
    /// Its wire name.
    pub method: String,
    /// Its parameters, locators included as written.
    pub params: Value,
    /// A locator of each element the command is aimed at by its handle, by the place of the target in
    /// `params` (a JSON pointer): it found that element and no other just before the command was
    /// sent, so another run, whose handles are others, finds it again (ADR-0497 §3). It quotes the
    /// app, so a trace that keeps no text holds it redacted. None for an app that serves no
    /// `element.locator`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub locators: BTreeMap<String, Value>,
    /// What the window showed as a command that acts was sent, where that is not what the row before
    /// it that shows one says: at the trace's start, in another window, or when the app moved on by
    /// itself. [`Step::before`](super::Step::before) reads either.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shown: Option<WindowEvidence>,
}

/// Takes from an act's answer which of the application's code ran (`trail`, ADR-0496): its lines are
/// one build's, which a replay on the next would call a divergence, and a mark in it says whatever
/// its author wrote. A trace holds what the application was asked and what it showed.
pub(super) fn leave_out_trail(answer: &mut Value) {
    if let Some(fields) = answer.as_object_mut() {
        fields.remove("trail");
    }
}

/// `result{seq, t_ms, ok | error, evidence[], withheld?, shown?}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ResultRow {
    /// The command's number.
    pub seq: u64,
    /// When it answered.
    pub t_ms: u64,
    /// Its output, when it succeeded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<Value>,
    /// Its failure, when it failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<TraceError>,
    /// The evidence files it left, relative to the trace's directory.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<String>,
    /// The captures it took that the trace does not hold, since they show the app's text and the
    /// session kept neither text nor captures.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub withheld: u64,
    /// What the window showed after a command that acts, one that waits and one that failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shown: Option<WindowEvidence>,
}

/// A command's failure as a trace keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct TraceError {
    /// The wire code; none for the driver's own failures.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<ErrorCode>,
    /// The driver's own failure, by name (`lane`, `io`); none when `code` says what it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    /// Whether another run of the app had taken the place of the one the trace is of, and refused the
    /// command unlooked at: it is no step of this trace ([`Trace::steps`](super::Trace::steps)).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub another_run: bool,
    /// For people; redacted unless the trace keeps text.
    pub message: String,
}

impl TraceError {
    /// `error`, its message only when the trace keeps text: a failure can quote what the app
    /// shows.
    pub(crate) fn of(error: &Error, keeps_text: bool) -> Self {
        Self {
            code: error.code(),
            failure: error
                .code()
                .is_none()
                .then(|| error.own_failure().to_owned()),
            another_run: error.is_of_another_run(),
            message: if keeps_text {
                error.to_string()
            } else {
                REDACTED.to_owned()
            },
        }
    }

    /// Whether the trace left the failure's message out, as one that keeps no text does.
    #[must_use]
    pub fn is_redacted(&self) -> bool {
        self.message == REDACTED
    }

    /// Whether `actual`, a replay's failure, has this recorded one's cause. A trace that names no
    /// cause, as one written before `failure` was, says only that the failure was the driver's own.
    pub(crate) fn same_cause(&self, actual: &Self) -> bool {
        match (&self.code, &self.failure) {
            (None, None) => actual.code.is_none(),
            _ => self.cause() == actual.cause(),
        }
    }

    /// What failed, as a replay compares it: the wire code, or the driver's own failure by name.
    pub(crate) fn cause(&self) -> Value {
        match (&self.code, &self.failure) {
            (None, Some(failure)) => Value::from(failure.as_str()),
            (code, _) => serde_json::to_value(code).unwrap_or(Value::Null),
        }
    }
}

/// `event{t_ms, name, params}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct EventRow {
    /// When the driver took it.
    pub t_ms: u64,
    /// The event's name.
    pub name: String,
    /// Its fields.
    #[serde(default)]
    pub params: Value,
}

/// `gap{rows, reason}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct GapRow {
    /// How many rows or evidence files are missing.
    pub rows: u64,
    /// Why.
    pub reason: GapReason,
}

/// Why a trace has a gap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum GapReason {
    /// Captures, and elements of a window, that a row would have named: past the trace's budget, or ones
    /// that could not be read or written.
    #[serde(alias = "evidence_budget")]
    EvidenceLost,
    /// Events the connection dropped before the trace took them.
    EventsDropped,
}

/// `end{}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct EndRow {}

/// Whether a count is left out of its row. It takes what serde hands `skip_serializing_if`, a
/// reference.
fn is_zero<T: Default + PartialEq>(count: &T) -> bool {
    *count == T::default()
}
