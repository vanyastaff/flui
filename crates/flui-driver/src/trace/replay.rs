//! Replaying a trace against a target: [`replay()`].

use std::collections::{BTreeMap, BTreeSet};

use flui_protocol::error::Retry;
use flui_protocol::input_recording::REDACTED;
use flui_protocol::method::{
    self, AppBuild, AppTrail, Authority, EventsSubscribe, Method as _, PerfExplain, PerfRead,
    PerfStart, PerfStop, RecordingStart, RecordingStop, SessionHolds, WindowEnvironment,
};
use flui_protocol::session::{QualifiedHandle, RunMark};
use flui_protocol::tree::line_of_run;
use flui_protocol::version::ProtocolVersion;
use serde_json::{Map, Value};

use super::format::{Positions, Privacy, TraceError, leave_out_trail};
use super::handles::{HeldAs, Hold, WireSchema, kind_of};
use super::reader::Trace;
use super::redact::{self, holds_redaction};
use crate::driver::Driver;
use crate::error::{Error, Result};
use crate::rows::COVERED_BY;
use crate::scenario::WindowSpec;

/// Whether the field `name` of an answer is a time or a count of frames, which are the run's own and
/// never compared. A time of the wire ends its name with its unit, or is its unit (ADR-0403 §4).
fn is_of_the_clock(name: &str) -> bool {
    ["frame", "frames", "ms"].contains(&name)
        || ["_ns", "_us", "_ms", "_s"]
            .iter()
            .any(|unit| name.ends_with(unit))
}

/// Whether the field `key` of the object at `at` numbers a tree the window published. How many it
/// published before is the run's own: a frame that fell otherwise, a screen reader that came first.
fn is_a_revision(at: &str, key: &str) -> bool {
    key == "revision" || (at.ends_with("/delta") && ["from", "to"].contains(&key))
}

/// The lists of `session.holds` that name holds by their numbers, each with the method that starts
/// one.
const HELD: [(&str, &str); 3] = [
    ("recordings", RecordingStart::NAME),
    ("subscriptions", EventsSubscribe::NAME),
    ("app_subscriptions", EventsSubscribe::NAME),
];

/// Whether the field `name` at the top of `method`'s answer is the run's own and never compared: the
/// number of what it left held, which is paired; what the host tells the app, which another host tells
/// otherwise (the preferences a window or a recording starts in, the process and the machine of the
/// build); what a recording or a perf span measured, which is the run's pace; and the lines of the
/// application that ran, which are its build's. What a window's widgets make of a preference is the
/// app's where both answers, `recorded` and `replayed`, hold the same preference.
fn is_of_the_run(
    method: &str,
    name: &str,
    recorded: &Map<String, Value>,
    replayed: &Map<String, Value>,
) -> bool {
    let told_alike = |preference| recorded.get(preference) == replayed.get(preference);
    match method {
        // All else of the build and of the environment is the host's, a field added later included.
        AppBuild::NAME => !["name", "id"].contains(&name),
        WindowEnvironment::NAME => match name {
            "window" | "platform" => false,
            "motion" => !told_alike("motion_preference"),
            "text_sizing" => !told_alike("text_scale"),
            _ => true,
        },
        RecordingStart::NAME => ["recording", "header"].contains(&name),
        RecordingStop::NAME => ["rows", "lost_rows", "native_lost_rows"].contains(&name),
        AppTrail::NAME => [
            "entries",
            "since",
            "dropped",
            "omitted",
            "framework",
            "marks_unseen",
        ]
        .contains(&name),
        EventsSubscribe::NAME => name == "subscription",
        PerfExplain::NAME | PerfRead::NAME => true,
        PerfStop::NAME => [
            "frame_time",
            "refresh_period_ms",
            "dropped",
            "janky",
            "input_to_present",
            "track_ticks",
            "worst",
            "views",
        ]
        .contains(&name),
        _ => false,
    }
}

/// Fields a replay compares only at exact fidelity: where things were.
const POSITIONS: &[&str] = &["rect", "surface_rect", "point", "at", "x", "y"];

/// Whether the field `key` of the object at `at` says where something was. `visible` is a
/// rectangle only of an inspected node's `shown`, and elsewhere whether an element is seen.
fn is_a_position(at: &str, key: &str) -> bool {
    POSITIONS.contains(&key) || (key == "visible" && at.ends_with("/shown"))
}

/// What a replay came to.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct ReplayReport {
    /// The commands sent again.
    pub replayed: u64,
    /// The commands not sent, each with why.
    pub skipped_commands: Vec<SkippedCommand>,
    /// The command the replay refused to send, which ended it: one that would send redacted
    /// text, or stop what the trace did not start.
    pub refused: Option<SkippedCommand>,
    /// The first result that differed; none when every compared result matched.
    pub divergence: Option<Divergence>,
    /// The command the trace holds no answer to, since the app or the call broke at it: the replay
    /// sent it, which may bring back what broke, had no answer to compare with, and stopped
    /// there.
    pub unanswered: Option<u64>,
    /// Whether the trace ends with its `end` row: one that does not was cut short, and what the
    /// app did after its last row was never replayed.
    pub complete: bool,
    /// The texts, and the numbers of inspected nodes, compared only as redacted: the trace does not
    /// hold them, so one that changed is not seen as a divergence. None in a trace that keeps text.
    pub redacted_texts: u64,
}

impl ReplayReport {
    /// Whether the target answered as the whole trace did: it is complete and holds a command, and
    /// each command was sent, answered and matched in what [`replay()`] compares. What a run
    /// measured is not compared (its times, frames and tree revisions, what a perf span reported, what a recording
    /// counted), nor is what its host told the app (the preferences a window or a recording starts in,
    /// the process and the machine of the build), nor are the events, the captures and the app's own
    /// recording a trace holds, nor the texts it redacted ([`Self::redacted_texts`]).
    #[must_use]
    pub fn matched(&self) -> bool {
        self.complete
            && self.replayed > 0
            && self.unanswered.is_none()
            && self.divergence.is_none()
            && self.skipped_commands.is_empty()
            && self.refused.is_none()
    }
}

/// A command a replay did not send.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SkippedCommand {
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
    /// Where `actual` holds handles, as JSON pointers into it.
    named: BTreeSet<String>,
    /// Where `actual` quotes the line of the element that covers another.
    covered_by: Option<String>,
}

impl Divergence {
    /// Writes `run`, of the app the trace was replayed in, behind each handle in what that app
    /// answered. What the trace holds is of a run that is gone, and a trace does not say which.
    pub fn qualify(&mut self, run: RunMark) {
        for place in &self.named {
            if let Some(Value::String(handle)) = self.actual.pointer_mut(place) {
                *handle = QualifiedHandle::new(&*handle, run).to_string();
            }
        }
        if let Some(place) = &self.covered_by
            && let Some(Value::String(line)) = self.actual.pointer_mut(place)
            && let Some(of_run) = line_of_run(line, run)
        {
            *line = of_run;
        }
    }
}

/// Replay `trace` against `driver`'s target (ADR-0241 §6): each command is sent again, through
/// the method table, and its result compared with the recorded one modulo what varies between
/// runs.
///
/// - **Handles** are renumbered by first appearance: the first handle of a window, an element, a
///   trail's entry or an inspected tree's node that a result names stands for the one the replay's
///   result names in its place, and a later command's parameters are sent with the replay's handle.
///   Only the positions the method's own schema types as a handle are read as handles (`handles`): a
///   text, a locator's name or an input source's id that looks like one (`e1`) is text. Locators are
///   sent as written, so the replay resolves them again. An element an act is aimed at and no result
///   named, such as one read before the trace began, is found by the locator the trace holds beside its
///   handle (ADR-0497 §3); a read of such an element, or a trail's entry or an inspected node no result
///   named, is sent with the recorded handle, which may be another's in this run. The two main windows
///   stand for each other from the start.
/// - **Holds** (a recording, a subscription, a perf span): the number of one stands for the
///   replay's the same way, in the stop that names it and in what `session.holds` lists. A stop of
///   one that no command of the trace started ends the replay there, refused: its number may be
///   another hold's here. One from before the trace is not compared: it measures the app and
///   changes nothing in it. What else a connection held before the trace (a key, a button, a
///   clock's rate) changes what the app does, so it shows as a divergence: start a trace before
///   the first input.
/// - **Redacted text** is never sent: a command of a redacted trace whose parameters hold the
///   redaction mark ends the replay there, refused (ADR-0215 §5, ADR-0241 §4); the trace does not
///   hold what was typed. A trace recorded with `keep_text` replays it.
/// - **Times, frames and tree revisions** (a field that ends with a unit of time, `frame`, `frames`,
///   `revision`, a delta's `from` and `to`) are left out of
///   the comparison, and so are a payload's number (`blob.id`), which counts what one connection
///   sent, and what a run measured: the environment a recording starts in, the rows it counted, and
///   what a perf span reports. So is which code of the application ran, in `app.trail` as in an act,
///   whose answer a trace keeps without it.
/// - **What a host tells its app** (in `app.build` all but the name and the identifier, in
///   `window.environment` the brightness, the insets and the preferences) is left out as well. The motion
///   and the text sizing in force are compared where both runs hold the same preference for them.
/// - **Positions** (`rect`, `surface_rect`, `point`, `at`, `x`, `y`, and the `visible` part of an
///   inspected render object) are compared only when the header's fidelity is exact.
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
    let mut handles = Handles::default();
    if let Some(window) = header.window {
        let placement = driver.main_window()?.placement()?;
        WindowSpec::new(window.width, window.height, window.scale).check(&placement)?;
        if let Some(recorded) = window.id {
            handles.pair(&recorded.to_string(), &placement.window.to_string());
        }
    }
    let schema = WireSchema::of_the_protocol();
    let mut report = ReplayReport {
        complete: trace.is_complete(),
        ..ReplayReport::default()
    };
    let positions = header.fidelity.positions == Positions::Exact;
    let redacted = header.privacy == Privacy::Redact;
    for step in trace.steps() {
        let command = step.command;
        let Some(row) = method::find(&command.method) else {
            report.skipped_commands.push(SkippedCommand {
                seq: command.seq,
                method: command.method.clone(),
                reason: "not a method of the protocol's table".into(),
            });
            continue;
        };
        if crate::compose::begins_or_ends_session(row.name) {
            report.skipped_commands.push(SkippedCommand {
                seq: command.seq,
                method: command.method.clone(),
                reason: "it begins or ends a session, which the replay holds".into(),
            });
            continue;
        }
        if row.name == method::SessionCapabilities::NAME {
            report.skipped_commands.push(SkippedCommand {
                seq: command.seq,
                method: command.method.clone(),
                reason: "it reports the host the trace ran on, which another host answers \
                         differently"
                    .into(),
            });
            continue;
        }
        if redacted && holds_redaction(&command.params) {
            report.refused = Some(SkippedCommand {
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
        if row.needs == Some(Authority::Files) {
            report.refused = Some(SkippedCommand {
                seq: command.seq,
                method: command.method.clone(),
                reason: "it names files of the machine it was recorded on, which nobody chose for \
                         this run"
                    .into(),
            });
            break;
        }
        if redact::lacks_a_file(row.name, &command.params) {
            report.refused = Some(SkippedCommand {
                seq: command.seq,
                method: command.method.clone(),
                reason:
                    "it gave the application files, of which a trace keeps only the length and \
                         the digest"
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
            report.refused = Some(SkippedCommand {
                seq: command.seq,
                method: command.method.clone(),
                reason: "it stops a recording, a subscription or a perf span that no command of \
                         the trace started, so the replay has none to stop in its place"
                    .into(),
            });
            break;
        }
        // An element no answer of the trace named has no handle of the replay's in its place: it is
        // found by its locator, when the trace holds that whole.
        let params = command.with_locators(|element, locator| {
            !handles.are_paired(&element.to_string()) && !holds_redaction(locator)
        });
        let positions_of_handles = schema.handles(row.name, false, &params);
        let mut params = params.into_owned();
        handles.substitute(&mut params, &positions_of_handles);
        if let Some((hold, held)) = &stopped
            && let Some(field) = hold.number
            && let Some(Some(number)) = handles.holds.get(held)
        {
            params[field] = Value::from(*number);
        }
        // What the target says is compared, and reported, as the trace would keep it.
        let mut answered = match driver.call_value(row.name, params) {
            Ok(mut actual) => {
                leave_out_trail(&mut actual);
                if redacted {
                    redact::output(schema, row.name, &mut actual);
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
        let mut expected = recorded.ok.clone().map(|mut ok| {
            if redacted {
                redact::output(schema, row.name, &mut ok);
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
        if row.name == SessionHolds::NAME
            && let (Some(then), Ok(now)) = (&mut expected, &mut answered)
        {
            handles.leave_the_traces_holds(then, now);
        }
        let mut compare = Compare {
            positions,
            handles: &mut handles,
            handle_positions: expected
                .as_ref()
                .map_or_default(|ok| schema.handles(row.name, true, ok)),
            method: row.name,
            redacted_texts: 0,
        };
        let divergence = match (&expected, &recorded.error, &answered) {
            (Some(expected), _, Ok(actual)) => compare.values(expected, actual),
            (_, Some(expected), Err(actual)) => (!expected.same_cause(actual)).then(|| Mismatch {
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
                actual: actual.clone(),
            }),
            (None, None, _) => None,
        };
        // A trace that keeps text holds the mark only where the app itself showed it.
        if redacted {
            report.redacted_texts = report.redacted_texts.saturating_add(compare.redacted_texts);
        }
        if let Some(mismatch) = divergence {
            let named = answered
                .as_ref()
                .map_or_else(|_| BTreeSet::new(), |ok| schema.handles(row.name, true, ok));
            // A place under the one that differs, and no other whose name begins as that does.
            let under = |place: &str| {
                let rest = place.strip_prefix(mismatch.at.as_str())?;
                (rest.is_empty() || rest.starts_with('/')).then(|| rest.to_owned())
            };
            report.divergence = Some(Divergence {
                named: named.iter().filter_map(|place| under(place)).collect(),
                covered_by: under(&format!("/{COVERED_BY}")),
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

    /// Whether `recorded` stands for a handle of the replay's.
    fn are_paired(&self, recorded: &str) -> bool {
        self.recorded_to_actual.contains_key(recorded)
    }

    /// Replace each recorded handle at `positions` (JSON pointers) in `params` with the
    /// replay's.
    fn substitute(&self, params: &mut Value, positions: &BTreeSet<String>) {
        for position in positions {
            let Some(Value::String(text)) = params.pointer_mut(position) else {
                continue;
            };
            if kind_of(text).is_none() {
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

    /// The numbers that calls to `started_by` answered for `window`, each as the trace holds it beside
    /// the one the replay's call got.
    fn started(&self, started_by: &str, window: Option<&str>) -> Vec<(u64, u64)> {
        self.holds
            .iter()
            .filter(|(held, _)| held.started_by == started_by && held.window.as_deref() == window)
            .filter_map(|(held, number)| Some((held.number?, (*number)?)))
            .collect()
    }

    /// Leave of two answers to `session.holds` what a replay compares, the recorded one's numbers
    /// as the replay's: the recordings, the subscriptions and the perf spans the trace's commands
    /// started, and what else the connections hold (a key, a button, a clock's rate), which
    /// changes what the app does. A measurement from before the trace changes nothing in the app,
    /// and the two connections need not agree on it, nor on having called a window that holds
    /// nothing.
    fn leave_the_traces_holds(&self, recorded: &mut Value, replayed: &mut Value) {
        let windows = |answer: &Value| -> BTreeSet<String> {
            let entries = answer.get("windows").and_then(Value::as_array);
            entries
                .into_iter()
                .flatten()
                .filter_map(|entry| Some(entry.get("window")?.as_str()?.to_owned()))
                .collect()
        };
        let (then, now) = (windows(recorded), windows(replayed));
        for (answer, own, other, counterpart) in [
            (&mut *recorded, true, now, &self.recorded_to_actual),
            (&mut *replayed, false, then, &self.actual_to_recorded),
        ] {
            self.leave_started(answer, None, own);
            let Some(entries) = answer.get_mut("windows").and_then(Value::as_array_mut) else {
                continue;
            };
            entries.retain_mut(|entry| {
                let window = entry.get("window").and_then(Value::as_str);
                let paired = window.and_then(|window| counterpart.get(window));
                let kept = paired.is_some_and(|paired| other.contains(paired));
                let named = if own {
                    window
                } else {
                    paired.map(String::as_str)
                };
                let named = named.map(str::to_owned);
                self.leave_started(entry, named.as_deref(), own);
                kept || !holds_nothing(entry)
            });
        }
    }

    /// Leave in `entry`, the holds of `window` by its name in the trace or of no window, those the
    /// trace's commands started; its numbers are the trace's when `recorded`, else the replay's.
    fn leave_started(&self, entry: &mut Value, window: Option<&str>, recorded: bool) {
        for (list, started_by) in HELD {
            let Some(Value::Array(numbers)) = entry.get_mut(list) else {
                continue;
            };
            let started = self.started(started_by, window);
            let mut kept: Vec<u64> = numbers
                .iter()
                .filter_map(Value::as_u64)
                .filter_map(|number| {
                    let named =
                        |(then, now): &&(u64, u64)| number == if recorded { *then } else { *now };
                    started.iter().find(named).map(|(_, now)| *now)
                })
                .collect();
            kept.sort_unstable();
            *numbers = kept.into_iter().map(Value::from).collect();
        }
        let span = HeldAs {
            started_by: PerfStart::NAME,
            window: window.map(str::to_owned),
            number: None,
        };
        if !self.holds.contains_key(&span)
            && let Some(fields) = entry.as_object_mut()
        {
            fields.remove("span");
        }
    }
}

/// Whether `entry`, a window's of `session.holds`, holds nothing.
fn holds_nothing(entry: &Value) -> bool {
    entry.as_object().is_some_and(|fields| {
        fields.iter().all(|(name, value)| {
            name == "window"
                || matches!(value, Value::Null | Value::Bool(false))
                || value.as_array().is_some_and(Vec::is_empty)
        })
    })
}

/// Whether `left` and `right` name things of one kind, so that one can stand for the other: two
/// windows, two elements named with their window or both without, two entries of one trail, two nodes of
/// one inspected tree.
fn are_of_one_kind(left: &str, right: &str) -> bool {
    left.contains('/') == right.contains('/') && left.chars().next() == right.chars().next()
}

struct Mismatch {
    at: String,
    expected: Value,
    actual: Value,
}

impl Mismatch {
    /// What stands at `at` on one side alone.
    fn of(at: String, expected: Option<&Value>, actual: Option<&Value>) -> Self {
        let value = |side: Option<&Value>| side.cloned().unwrap_or(Value::Null);
        Self {
            at,
            expected: value(expected),
            actual: value(actual),
        }
    }
}

struct Compare<'a> {
    positions: bool,
    handles: &'a mut Handles,
    /// Where the recorded result holds handles, as JSON pointers.
    handle_positions: BTreeSet<String>,
    /// The method whose result it is, which says what of it is the run's own ([`is_of_the_run`]).
    method: &'a str,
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
                    let own = at.is_empty() && is_of_the_run(self.method, key, left, right);
                    if own
                        || is_of_the_clock(key)
                        || is_a_revision(&at, key)
                        // A payload's number counts what one connection sent.
                        || (key == "id" && at.ends_with("/blob"))
                        || (!self.positions && is_a_position(&at, key))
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
                            return Some(Mismatch::of(child, left, right));
                        }
                    }
                }
                None
            }
            // Of two lists the first place where one has something else, or nothing at all: a tree
            // read is one list, which is no answer to what changed in it.
            (Value::Array(left), Value::Array(right)) => {
                (0..left.len().max(right.len())).find_map(|index| {
                    let at = format!("{at}/{index}");
                    match (left.get(index), right.get(index)) {
                        (Some(left), Some(right)) => self.walk(at, left, right),
                        (left, right) => Some(Mismatch::of(at, left, right)),
                    }
                })
            }
            (Value::String(left), Value::String(right))
                if self.handle_positions.contains(&at)
                    && kind_of(left).is_some()
                    && kind_of(right).is_some() =>
            {
                let agrees = are_of_one_kind(left, right) && self.handles.pair(left, right);
                (!agrees).then(|| differ(at))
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
