//! Replaying a trace against a target: [`replay()`].

use std::collections::{BTreeMap, BTreeSet};

use flui_protocol::error::Retry;
use flui_protocol::input_recording::REDACTED;
use flui_protocol::method::{
    self, EventsSubscribe, Method as _, PerfStop, RecordingStart, RecordingStop, SessionHolds,
};
use flui_protocol::version::ProtocolVersion;
use serde_json::Value;

use super::format::{Positions, Privacy, TraceError};
use super::handles::{HeldAs, Hold, WireSchema};
use super::reader::Trace;
use super::redact::{self, holds_redaction};
use crate::driver::Driver;
use crate::error::{Error, Result};
use crate::scenario::WindowSpec;

/// Fields a replay never compares: the times and frame counts of a run.
const VOLATILE: &[&str] = &["t_ms", "frame", "frames"];

/// The lists of `session.holds` that name holds by their numbers, each with the method that starts
/// one.
const HELD: [(&str, &str); 3] = [
    ("recordings", RecordingStart::NAME),
    ("subscriptions", EventsSubscribe::NAME),
    ("app_subscriptions", EventsSubscribe::NAME),
];

/// The fields of `method`'s answer that are the run's own and never compared: the number of what
/// it left held, which is paired, the environment a recording starts in, which another host has
/// otherwise, and what a recording or a perf span measured, which is the run's pace.
fn of_the_run(method: &str) -> &'static [&'static str] {
    match method {
        RecordingStart::NAME => &["recording", "header"],
        RecordingStop::NAME => &["rows", "lost_rows", "native_lost_rows"],
        EventsSubscribe::NAME => &["subscription"],
        PerfStop::NAME => &[
            "frame_time",
            "refresh_period_ms",
            "dropped",
            "janky",
            "input_to_present",
            "worst",
        ],
        _ => &[],
    }
}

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
    /// text, or stop what the trace did not start.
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
///   source's id that looks like one (`e1`) is text. Locators are sent as written, so the replay
///   resolves them again.
/// - **Holds** (a recording, a subscription, a perf span): the number of one stands for the
///   replay's the same way, in the stop that names it and in what `session.holds` lists. A stop of
///   one that no command of the trace started ends the replay there, refused: its number may be
///   another hold's here. A hold from before the trace is not compared.
/// - **Redacted text** is never sent: a command of a redacted trace whose parameters hold the
///   redaction mark ends the replay there, refused (ADR-0215 §5, ADR-0241 §4); the trace does not
///   hold what was typed. A trace recorded with `keep_text` replays it.
/// - **Times and frames** (`t_ms`, `frame`, `frames`) are left out of the comparison, and so are
///   the environment a recording starts in, the rows it counted and the times a perf span measured.
/// - **Positions** (`rect`, `surface_rect`, `point`, `at`, `x`, `y`) are compared only when the
///   header's fidelity is exact.
/// - **Text** in a redacted trace is compared redacted: the replay's result is redacted the same
///   way first, and the report counts the texts it could not compare.
/// - **A failure** compares by its wire code, or by the name of the driver's own failure.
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
        let stopped = Hold::stopped_by(row.name)
            .and_then(|hold| Some((hold, hold.stopped(&command.params)?)));
        // The number of a hold the trace did not start may name one the replay did start, and a
        // stop that succeeded in the trace has nothing to stop here.
        if let Some((_, held)) = &stopped
            && !handles.holds.contains_key(held)
            && (held.number.is_some() || step.result.is_some_and(|result| result.ok.is_some()))
        {
            report.refused = Some(Skipped {
                seq: command.seq,
                method: command.method.clone(),
                reason: "it stops a recording, a subscription or a perf span that no command of \
                         the trace started, so the replay has none to stop in its place"
                    .into(),
            });
            break;
        }
        let mut params = command.params.clone();
        handles.substitute(
            &mut params,
            &schema.handles(row.name, false, &command.params),
        );
        if let Some((hold, held)) = &stopped
            && let Some(field) = hold.number
            && let Some(Some(number)) = handles.holds.get(held)
        {
            params[field] = Value::from(*number);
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
        // The trace's own text is redacted again: one written before a field joined the redaction
        // holds what the replay's answer has lost.
        let expected = recorded.ok.clone().map(|mut ok| {
            if redacted {
                redact::output(&schema, row.name, &mut ok);
            }
            ok
        });
        if let Some(hold) = Hold::started_by(row.name)
            && let (Some(then), Ok(now)) = (&expected, &answered)
            && let Some(held) = hold.started(&command.params, then)
        {
            let number = hold
                .started(&command.params, now)
                .and_then(|now| now.number);
            handles.holds.insert(held, number);
        }
        let mut compare = Compare {
            positions,
            handles: &mut handles,
            handle_positions: expected
                .as_ref()
                .map_or_default(|ok| schema.handles(row.name, true, ok)),
            own: of_the_run(row.name),
            lists_holds: row.name == SessionHolds::NAME,
            redacted_texts: 0,
        };
        let divergence = match (&expected, &recorded.error, answered) {
            (Some(expected), _, Ok(actual)) => compare.values(expected, &actual),
            (_, Some(expected), Err(actual)) => (!expected.same_cause(&actual)).then(|| Mismatch {
                at: "/error".into(),
                expected: expected.cause(),
                actual: actual.cause(),
            }),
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
    /// What the trace started, with the number the replay's own start answered, where it has one.
    holds: BTreeMap<HeldAs, Option<u64>>,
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
    /// The fields of the result that are the run's own ([`of_the_run`]).
    own: &'static [&'static str],
    /// Whether the result lists what is held ([`HELD`]).
    lists_holds: bool,
    /// The strings that are the redaction mark on both sides.
    redacted_texts: u64,
}

impl Compare<'_> {
    /// The numbers the list `key` of `session.holds` has for `window`, as the replay numbers them:
    /// those the trace's commands started, of each side. A hold from before the trace, as its own
    /// recording is, is no command's work, and the two runs need not agree on it.
    fn held(
        &self,
        key: &str,
        window: Option<&str>,
        expected: &Value,
        actual: &Value,
    ) -> Option<(Vec<u64>, Vec<u64>)> {
        let (_, started_by) = HELD.iter().find(|(list, _)| *list == key)?;
        let paired: BTreeMap<u64, u64> = self
            .handles
            .holds
            .iter()
            .filter(|(held, _)| held.started_by == *started_by && held.window.as_deref() == window)
            .filter_map(|(held, number)| Some((held.number?, (*number)?)))
            .collect();
        let numbers = |list: &Value| -> Option<Vec<u64>> {
            list.as_array()?.iter().map(Value::as_u64).collect()
        };
        let mut expected: Vec<u64> = numbers(expected)?
            .iter()
            .filter_map(|number| paired.get(number).copied())
            .collect();
        expected.sort_unstable();
        let mut actual = numbers(actual)?;
        actual.retain(|number| paired.values().any(|paired| paired == number));
        Some((expected, actual))
    }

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
                    let own = at.is_empty() && self.own.contains(&key.as_str());
                    if own
                        || VOLATILE.contains(&key.as_str())
                        || (!self.positions && POSITIONS.contains(&key.as_str()))
                    {
                        continue;
                    }
                    let child = format!("{at}/{}", key.replace('~', "~0").replace('/', "~1"));
                    if self.lists_holds
                        && let (Some(then), Some(now)) = (left.get(key), right.get(key))
                        && let window = left.get("window").and_then(Value::as_str)
                        && let Some((expected, actual)) = self.held(key, window, then, now)
                    {
                        if expected != actual {
                            return Some(Mismatch {
                                at: child,
                                expected: expected.into(),
                                actual: actual.into(),
                            });
                        }
                        continue;
                    }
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
