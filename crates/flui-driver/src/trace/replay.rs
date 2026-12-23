//! Replaying a trace against a target: [`replay()`].

use std::collections::{BTreeMap, BTreeSet};

use flui_protocol::error::Retry;
use flui_protocol::input_recording::REDACTED;
use flui_protocol::method::{self, Method as _};
use flui_protocol::version::ProtocolVersion;
use serde_json::Value;

use super::format::{Positions, Privacy, TraceError};
use super::handles::{HoldNumber, RecordedHold, WireSchema};
use super::reader::Trace;
use super::redact::{self, holds_redaction};
use crate::driver::Driver;
use crate::error::{Error, Result};
use crate::scenario::WindowSpec;

/// Fields a replay never compares: the times and frame counts of a run, and the numbers
/// `session.holds` lists, one of which was the recording the trace itself held.
const VOLATILE: &[&str] = &[
    "t_ms",
    "frame",
    "frames",
    "recordings",
    "subscriptions",
    "app_subscriptions",
];

/// Fields a replay compares only at exact fidelity: where things were.
const POSITIONS: &[&str] = &["rect", "surface_rect", "point", "at", "x", "y"];

/// What a replay came to.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct ReplayReport {
    /// The commands sent again.
    pub replayed: u64,
    /// The commands not sent, each with why.
    pub skipped: Vec<Skipped>,
    /// The command the replay refused to send, which ended it: one that would send redacted
    /// text.
    pub refused: Option<Skipped>,
    /// The first result that differed; none when every compared result matched.
    pub divergence: Option<Divergence>,
    /// The command the trace holds no answer to, since the app or the call broke at it: the replay
    /// sent it, which may bring back what broke, had no answer to compare with, and stopped
    /// there.
    pub unanswered: Option<u64>,
    /// Whether the trace ends with its `end` row: one that does not was cut short, and what the
    /// app did after its last row was never replayed.
    pub complete: bool,
    /// The texts compared only as redacted: the trace does not hold them, so a text that changed
    /// is not seen as a divergence. None in a trace that keeps text.
    pub redacted_texts: u64,
}

impl ReplayReport {
    /// Whether the target answered as the whole trace did: it is complete and holds a command, and
    /// each command was sent, answered and matched. The events, the captures and the app's own
    /// recording a trace holds are not compared, and neither are the texts it redacted
    /// ([`Self::redacted_texts`]).
    #[must_use]
    pub fn matched(&self) -> bool {
        self.complete
            && self.replayed > 0
            && self.unanswered.is_none()
            && self.divergence.is_none()
            && self.skipped.is_empty()
            && self.refused.is_none()
    }
}

/// A command a replay did not send.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Skipped {
    /// Its number.
    pub seq: u64,
    /// Its method.
    pub method: String,
    /// Why.
    pub reason: String,
}

/// Where a replay's result first differed from the recorded one.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Divergence {
    /// The command's number.
    pub seq: u64,
    /// Its method.
    pub method: String,
    /// Where in the result they differ, as a JSON pointer.
    pub at: String,
    /// What the trace holds there.
    pub expected: Value,
    /// What the replay answered there.
    pub actual: Value,
}

/// Replay `trace` against `driver`'s target (ADR-0241 §6): each command is sent again, through
/// the method table, and its result compared with the recorded one modulo what varies between
/// runs.
///
/// - **Handles** are renumbered by first appearance: the first element or window handle a result
///   names stands for the one the replay's result names in its place, and a later command's
///   parameters are sent with the replay's handle. Only the positions the method's own schema
///   types as a handle are read as handles (`handles`): a text, a locator's name or an input
///   source's id that looks like one (`e1`) is text. The number of a recording or a subscription
///   stands for the replay's the same way. Locators are sent as written, so the replay
///   resolves them again.
/// - **Redacted text** is never sent: a command of a redacted trace whose parameters hold the
///   redaction mark ends the replay there, refused (ADR-0215 §5, ADR-0241 §4); the trace does not
///   hold what was typed. A trace recorded with `keep_text` replays it.
/// - **Times and frames** (`t_ms`, `frame`, `frames`) are left out of the comparison.
/// - **Positions** (`rect`, `surface_rect`, `point`, `at`, `x`, `y`) are compared only when the
///   header's fidelity is exact.
/// - **Text** in a redacted trace is compared redacted: the replay's result is redacted the same
///   way first, and the report counts the texts it could not compare.
/// - A failure compares by its wire code, or by the name of the driver's own failure.
///
/// The first result that differs ends the replay with a [`Divergence`]; a command the trace holds no
/// answer to is sent and ends it too. A command whose method is not in the protocol's table (a
/// pixel check, whose row joins the table with the front ends) is listed as skipped, never
/// compared. A trace cut short replays as far as it goes and never [matches](ReplayReport::matched).
///
/// # Errors
///
/// [`Error::Version`] naming both when the trace was recorded at another protocol than the app
/// speaks; [`Error::InvalidArgument`] naming both windows when the target's main window is not the size
/// the trace was recorded at; the target's failure to read its main window.
pub fn replay(trace: &Trace, driver: &mut Driver) -> Result<ReplayReport> {
    let header = trace.header();
    // A replay compares each result field by field, so results of another wire differ in fields
    // the app did not regress in: the trace replays only against the protocol it was recorded at.
    let app = driver.protocol();
    if header.protocol != app.to_string() {
        return Err(Error::Version {
            app: Some(app),
            client: header.protocol.parse::<ProtocolVersion>().ok(),
            message: format!(
                "the trace was recorded at protocol {} and the app speaks {app}; record it again \
                 against this app",
                header.protocol
            ),
            retry: Retry::Never,
        });
    }
    if let Some(window) = header.window {
        let placement = driver.main_window()?.placement()?;
        WindowSpec::new(window.width, window.height, window.scale).check(&placement)?;
    }
    let schema = WireSchema::of_the_protocol();
    let mut handles = Handles::default();
    let mut report = ReplayReport {
        complete: trace.is_complete(),
        ..ReplayReport::default()
    };
    let positions = header.fidelity.positions == Positions::Exact;
    let redacted = header.privacy == Privacy::Redact;
    for step in trace.steps() {
        let command = step.command;
        let Some(row) = method::find(&command.method) else {
            report.skipped.push(Skipped {
                seq: command.seq,
                method: command.method.clone(),
                reason: "not a method of the protocol's table".into(),
            });
            continue;
        };
        if crate::compose::begins_or_ends_session(row.name) {
            report.skipped.push(Skipped {
                seq: command.seq,
                method: command.method.clone(),
                reason: "it begins or ends a session, which the replay holds".into(),
            });
            continue;
        }
        if row.name == method::SessionCapabilities::NAME {
            report.skipped.push(Skipped {
                seq: command.seq,
                method: command.method.clone(),
                reason: "it reports the host the trace ran on, which another host answers \
                         differently"
                    .into(),
            });
            continue;
        }
        if redacted && holds_redaction(&command.params) {
            report.refused = Some(Skipped {
                seq: command.seq,
                method: command.method.clone(),
                reason:
                    "its parameters were redacted: the trace does not hold what was typed, and \
                         a replay never sends the redaction mark in its place; record with \
                         `keep_text` to replay it"
                        .into(),
            });
            break;
        }
        let mut params = command.params.clone();
        handles.substitute(
            &mut params,
            &schema.handles(row.name, false, &command.params),
        );
        if let Some(hold) = HoldNumber::named_by(row.name)
            && let Some(named) = hold.read(&command.params)
            && let Some(number) = handles.holds.get(&named)
        {
            params[hold.field] = Value::from(*number);
        }
        // What the target says is compared, and reported, as the trace would keep it.
        let answered = match driver.call_value(row.name, params) {
            Ok(mut actual) => {
                if redacted {
                    redact::output(&schema, row.name, &mut actual);
                }
                Ok(actual)
            }
            Err(error) => Err(TraceError::of(&error, !redacted)),
        };
        report.replayed += 1;
        let Some(recorded) = step.result else {
            report.unanswered = Some(command.seq);
            break;
        };
        let minted = HoldNumber::minted_by(row.name);
        if let Some(hold) = minted
            && let Some(recorded) = recorded.ok.as_ref().and_then(|ok| hold.read(ok))
            && let Some((.., number)) = answered.as_ref().ok().and_then(|ok| hold.read(ok))
        {
            handles.holds.insert(recorded, number);
        }
        let mut compare = Compare {
            positions,
            handles: &mut handles,
            handle_positions: recorded
                .ok
                .as_ref()
                .map_or_default(|ok| schema.handles(row.name, true, ok)),
            minted: minted.map(|hold| hold.field),
            redacted_texts: 0,
        };
        let divergence = match (&recorded.ok, &recorded.error, answered) {
            (Some(expected), _, Ok(actual)) => compare.values(expected, &actual),
            (_, Some(expected), Err(actual)) => {
                let (expected, actual) = (expected.cause(), actual.cause());
                (expected != actual).then(|| Mismatch {
                    at: "/error".into(),
                    expected,
                    actual,
                })
            }
            (Some(expected), _, Err(actual)) => Some(Mismatch {
                at: String::new(),
                expected: expected.clone(),
                actual: serde_json::json!({ "error": actual }),
            }),
            (_, Some(expected), Ok(actual)) => Some(Mismatch {
                at: String::new(),
                expected: serde_json::json!({ "error": expected }),
                actual,
            }),
            (None, None, _) => None,
        };
        // A trace that keeps text holds the mark only where the app itself showed it.
        if redacted {
            report.redacted_texts = report.redacted_texts.saturating_add(compare.redacted_texts);
        }
        if let Some(mismatch) = divergence {
            report.divergence = Some(Divergence {
                seq: command.seq,
                method: command.method.clone(),
                at: mismatch.at,
                expected: mismatch.expected,
                actual: mismatch.actual,
            });
            break;
        }
    }
    Ok(report)
}

/// A recorded handle and the replay's in its place, each way, so two recorded handles never
/// stand for one of the replay's.
#[derive(Debug, Default)]
struct Handles {
    recorded_to_actual: BTreeMap<String, String>,
    actual_to_recorded: BTreeMap<String, String>,
    /// The replay's number of each recording and subscription the trace names.
    holds: BTreeMap<RecordedHold, u64>,
}

impl Handles {
    /// Pair `recorded` with `actual`; whether that agrees with every earlier pairing.
    fn pair(&mut self, recorded: &str, actual: &str) -> bool {
        match (
            self.recorded_to_actual.get(recorded),
            self.actual_to_recorded.get(actual),
        ) {
            (Some(paired), _) => paired == actual,
            (None, Some(_)) => false,
            (None, None) => {
                self.recorded_to_actual
                    .insert(recorded.to_owned(), actual.to_owned());
                self.actual_to_recorded
                    .insert(actual.to_owned(), recorded.to_owned());
                true
            }
        }
    }

    /// Replace each recorded handle at `positions` (JSON pointers) in `params` with the
    /// replay's.
    fn substitute(&self, params: &mut Value, positions: &BTreeSet<String>) {
        for position in positions {
            let Some(Value::String(text)) = params.pointer_mut(position) else {
                continue;
            };
            if !is_handle(text) {
                continue;
            }
            if let Some(actual) = self.recorded_to_actual.get(text.as_str()) {
                actual.clone_into(text);
            } else if let Some((window, element)) = text.split_once('/') {
                let window = self
                    .recorded_to_actual
                    .get(window)
                    .map_or(window, String::as_str);
                *text = format!("{window}/{element}");
            }
        }
    }
}

/// Whether `text` is a handle the app minted: `w3`, `e12` or `w3/e12`.
fn is_handle(text: &str) -> bool {
    let numbered = |part: &str, prefix: char| {
        part.strip_prefix(prefix).is_some_and(|digits| {
            !digits.is_empty()
                && !digits.starts_with('0')
                && digits.bytes().all(|byte| byte.is_ascii_digit())
        })
    };
    match text.split_once('/') {
        Some((window, element)) => numbered(window, 'w') && numbered(element, 'e'),
        None => numbered(text, 'w') || numbered(text, 'e'),
    }
}

struct Mismatch {
    at: String,
    expected: Value,
    actual: Value,
}

struct Compare<'a> {
    positions: bool,
    handles: &'a mut Handles,
    /// Where the recorded result holds handles, as JSON pointers.
    handle_positions: BTreeSet<String>,
    /// The field of the result that holds the number of what the call left held, paired already.
    minted: Option<&'static str>,
    /// The strings that are the redaction mark on both sides.
    redacted_texts: u64,
}

impl Compare<'_> {
    fn values(&mut self, expected: &Value, actual: &Value) -> Option<Mismatch> {
        self.walk(String::new(), expected, actual)
    }

    /// The first place `expected` and `actual` differ under `at`; a pair of handles at one of
    /// the result's handle positions pairs instead of comparing.
    fn walk(&mut self, at: String, expected: &Value, actual: &Value) -> Option<Mismatch> {
        let differ = |at: String| Mismatch {
            at,
            expected: expected.clone(),
            actual: actual.clone(),
        };
        match (expected, actual) {
            (Value::Object(left), Value::Object(right)) => {
                let keys: std::collections::BTreeSet<&String> =
                    left.keys().chain(right.keys()).collect();
                for key in keys {
                    let paired = at.is_empty() && self.minted == Some(key.as_str());
                    if paired
                        || VOLATILE.contains(&key.as_str())
                        || (!self.positions && POSITIONS.contains(&key.as_str()))
                    {
                        continue;
                    }
                    let child = format!("{at}/{}", key.replace('~', "~0").replace('/', "~1"));
                    match (left.get(key), right.get(key)) {
                        (Some(left), Some(right)) => {
                            if let Some(mismatch) = self.walk(child, left, right) {
                                return Some(mismatch);
                            }
                        }
                        (left, right) => {
                            return Some(Mismatch {
                                at: child,
                                expected: left.cloned().unwrap_or(Value::Null),
                                actual: right.cloned().unwrap_or(Value::Null),
                            });
                        }
                    }
                }
                None
            }
            (Value::Array(left), Value::Array(right)) => {
                if left.len() != right.len() {
                    return Some(differ(at));
                }
                left.iter()
                    .zip(right)
                    .enumerate()
                    .find_map(|(index, (left, right))| {
                        self.walk(format!("{at}/{index}"), left, right)
                    })
            }
            (Value::String(left), Value::String(right))
                if self.handle_positions.contains(&at) && is_handle(left) && is_handle(right) =>
            {
                let same_kind = left.contains('/') == right.contains('/')
                    && left.chars().next() == right.chars().next();
                (!same_kind || !self.handles.pair(left, right)).then(|| differ(at))
            }
            (Value::String(left), Value::String(right))
                if left == REDACTED && right == REDACTED =>
            {
                self.redacted_texts = self.redacted_texts.saturating_add(1);
                None
            }
            (left, right) => (left != right).then(|| differ(at)),
        }
    }
}
