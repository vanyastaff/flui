//! Traces: the writer, the reader, replay and codegen, on the headless target and over a
//! scripted agent's socket.

use std::path::{Path, PathBuf};
use std::time::Duration;

use flui_driver::pixels::{CaptureSource, Image};
use flui_driver::protocol::act::ActionabilityParams;
use flui_driver::protocol::input_recording::REDACTED;
use flui_driver::protocol::inspect::InspectParams;
use flui_driver::protocol::method::{self, Method as _};
use flui_driver::protocol::report::Report;
use flui_driver::protocol::verdict::Verdict;
use flui_driver::protocol::version::ProtocolVersion;
use flui_driver::protocol::window::{Pixels, Screenshot, ScreenshotParams};
use flui_driver::testing::{Reply, ScriptedAgent, ScriptedLane};
use flui_driver::trace::{
    self, CodegenOptions, GapReason, Positions, Privacy, Row, Trace, TraceMode, TraceOptions,
};
use flui_driver::{
    Driver, Error, Isolation, Launch, Locator, TapParams, TextMatch, TypeTextParams,
};
use flui_view::prelude::*;
use flui_view::{Signal, StatefulView, ViewState};
use flui_widgets::{Column, RawButton, Text};
use serde_json::json;

use crate::apps::Notes;
use crate::fixtures::{Counter, Probe};
use crate::scenarios::element_of;
use crate::waits::{holds, holds_within, is_named};

/// A counter that counts by `step`: with step 2 it is the counter changed after a trace of it.
#[derive(Clone, StatefulView)]
struct Stepper {
    step: u32,
}

struct StepperState {
    count: Signal<u32>,
}

impl StatefulView for Stepper {
    type State = StepperState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        StepperState {
            count: ctx.signal(0),
        }
    }
}

impl ViewState<Stepper> for StepperState {
    fn build(&self, view: &Stepper, ctx: &dyn BuildContext) -> impl IntoView {
        let count = self.count;
        let step = view.step;
        Column::new((
            Text::new(format!("Count: {}", count.get(ctx))),
            RawButton::new(Text::new("Increment"))
                .identifier("increment")
                .on_pressed(move |ctx| count.update(ctx, |n| *n += step)),
        ))
    }
}

pub(crate) fn stepper(step: u32) -> Driver {
    Driver::launch(Launch::headless(move || Stepper { step }).name("stepper"))
        .expect("the headless app starts")
}

pub(crate) fn counter() -> Driver {
    Driver::launch(
        Launch::headless(|| Counter {
            probe: Probe::default(),
        })
        .name("counter"),
    )
    .expect("the headless app starts")
}

/// A note field, `note`, beside a label with the length of its text.
pub(crate) fn notes() -> Driver {
    Driver::launch(Launch::headless(|| Notes).name("notes")).expect("the headless app starts")
}

pub(crate) fn count() -> Locator {
    Locator::default().name_matching(TextMatch::prefix("Count:"))
}

/// Tap the increment button once and expect the count to read 1.
pub(crate) fn tap_once(driver: &mut Driver) -> flui_driver::Result<()> {
    driver
        .main_window()?
        .act::<method::ElementTap>(TapParams::new(Locator::named("Increment")))?;
    holds(driver, is_named(count(), "Count: 1"))
}

/// Record `run` against `driver` into `dir`, finished with a passing report; the trace.
pub(crate) fn record(
    driver: &mut Driver,
    dir: &Path,
    options: TraceOptions,
    run: impl FnOnce(&mut Driver) -> flui_driver::Result<()>,
) -> Trace {
    driver.start_trace(options).expect("the trace starts");
    let mut report = Report::new();
    report
        .check("the run", || run(driver))
        .expect("the run passes");
    let summary = driver
        .finish_trace(&mut report)
        .expect("the trace finishes");
    assert_eq!(summary.dir.as_deref(), Some(dir));
    Trace::open(dir).expect("the trace reads back")
}

pub(crate) fn trace_dir(root: &tempfile::TempDir, name: &str) -> PathBuf {
    root.path().join(format!("{name}.flui-trace"))
}

/// `trace.jsonl` with what varies between hosts and runs set aside: the start time, the OS, what
/// names the trees by their contents, and the handles the app minted, numbered by first appearance as
/// a replay pairs them.
fn normalized_rows(dir: &Path) -> Vec<serde_json::Value> {
    let text = std::fs::read_to_string(dir.join("trace.jsonl")).expect("the rows");
    let mut handles = std::collections::BTreeMap::new();
    text.lines()
        .map(|line| {
            let mut value: serde_json::Value = serde_json::from_str(line).expect("a JSON line");
            if value.get("flui_trace").is_some() {
                value["started_unix_ms"] = 0.into();
                value["target"]["os"] = "any".into();
            }
            for row in ["command", "result"] {
                if let Some(tree) = value.pointer_mut(&format!("/{row}/shown/tree")) {
                    *tree = "evidence/<sha256>.json".into();
                }
            }
            renumber(&mut value, &mut handles);
            value
        })
        .collect()
}

/// Each handle in `value` (`w3`, `e12`) as the `n`th of its kind to appear.
fn renumber(
    value: &mut serde_json::Value,
    handles: &mut std::collections::BTreeMap<String, String>,
) {
    let mut one = |part: &str| -> Option<String> {
        let kind = part
            .chars()
            .next()
            .filter(|kind| matches!(kind, 'w' | 'e'))?;
        let digits = &part[1..];
        if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let count = handles.keys().filter(|seen| seen.starts_with(kind)).count();
        Some(
            handles
                .entry(part.to_owned())
                .or_insert_with(|| format!("{kind}{}", count + 1))
                .clone(),
        )
    };
    match value {
        serde_json::Value::String(text) => {
            let parts: Option<Vec<String>> = text.split('/').map(&mut one).collect();
            if let Some(parts) = parts {
                *text = parts.join("/");
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                renumber(item, handles);
            }
        }
        serde_json::Value::Object(fields) => {
            for item in fields.values_mut() {
                renumber(item, handles);
            }
        }
        _ => {}
    }
}

#[test]
fn a_headless_trace_matches_its_golden_rows() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "counter");
    let mut driver = counter();
    let trace = record(&mut driver, &dir, TraceOptions::new(&dir), tap_once);
    assert!(trace.is_complete());
    let header = trace.header();
    assert_eq!(header.flui_trace, trace::FORMAT_VERSION);
    assert_eq!(header.target.kind, "headless");
    assert_eq!(header.isolation, Isolation::InProcess);
    assert_eq!(header.fidelity.positions, Positions::Exact);
    assert_eq!(header.privacy, Privacy::Redact);
    let window = header.window.expect("the main window's size");
    assert!(window.width > 0.0 && window.scale > 0.0, "{window:?}");

    let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/counter.trace.jsonl");
    let rows = normalized_rows(&dir);
    let written = rows.iter().fold(String::new(), |mut text, row| {
        text.push_str(&row.to_string());
        text.push('\n');
        text
    });
    if std::env::var_os("FLUI_OVERWRITE").is_some() {
        std::fs::create_dir_all(golden.parent().expect("a folder")).expect("the folder");
        std::fs::write(&golden, &written).expect("the golden file");
    }
    let expected =
        std::fs::read_to_string(&golden).expect("the golden file; FLUI_OVERWRITE=1 writes it");
    assert_eq!(written, expected, "the rows of {}", dir.display());
}

/// A command that acts on an element by its handle is written with a locator the app derived for
/// it, at the place of each target. A command by locator, a read, and an element the app has no
/// longer have none; what a locator quotes from the app is redacted unless the trace keeps text.
#[test]
fn a_command_by_handle_is_written_with_a_locator_of_its_element() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let written = |name: &str, keep_text: bool| {
        let dir = trace_dir(&root, name);
        let mut driver = counter();
        let mut find =
            |locator: Locator| element_of(&mut driver, locator).expect("one such element");
        let increment = find(Locator::named("Increment"));
        let explode = find(Locator::named("Explode"));
        let replaced = find(Locator::named("Replace me"));
        let options = TraceOptions::new(&dir).keep_text(keep_text);
        let trace = record(&mut driver, &dir, options, |driver| {
            let mut window = driver.main_window()?;
            window.act::<method::ElementTap>(TapParams::new(increment))?;
            window.act::<method::ElementTap>(TapParams::new(Locator::named("Increment")))?;
            driver.call::<method::ElementActionability>(ActionabilityParams::new(increment))?;
            let aimed = json!({ "target": { "element": increment }, "to": { "element": explode } });
            driver.call_value("element.drag_to", aimed)?;
            let mut window = driver.main_window()?;
            window.act::<method::ElementTap>(TapParams::new(replaced))?;
            let gone = window.act::<method::ElementTap>(TapParams::new(replaced));
            assert!(gone.is_err(), "the button replaced itself: {gone:?}");
            Ok(())
        });
        let locators = trace.rows().iter().filter_map(|row| match row {
            Row::Command(command) if command.method != "window.list" => {
                Some((command.method.clone(), json!(command.locators)))
            }
            _ => None,
        });
        locators.collect::<Vec<_>>()
    };
    let button =
        |name: &str| json!({ "role": "button", "name": { "match": "exact", "text": name } });
    let expected = |explode: &str, replaced: &str| {
        [
            (
                "element.tap",
                json!({ "/target": { "identifier": "increment" } }),
            ),
            ("element.tap", json!({})),
            ("element.actionability", json!({})),
            (
                "element.drag_to",
                json!({ "/target": { "identifier": "increment" }, "/to": button(explode) }),
            ),
            ("element.tap", json!({ "/target": button(replaced) })),
            ("element.tap", json!({})),
        ]
        .map(|(method, locators)| (method.to_owned(), locators))
    };
    assert_eq!(written("kept", true), expected("Explode", "Replace me"));
    assert_eq!(written("redacted", false), expected(REDACTED, REDACTED));
}

#[test]
fn a_trace_records_commands_as_written_with_their_results() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "steps");
    let mut driver = counter();
    let trace = record(&mut driver, &dir, TraceOptions::new(&dir), tap_once);
    assert_eq!(
        trace
            .native_recordings()
            .expect("a trace without the native layer has none")
            .len(),
        0
    );
    let steps = trace.steps();
    let methods: Vec<&str> = steps
        .iter()
        .map(|step| step.command.method.as_str())
        .collect();
    assert_eq!(
        methods,
        ["window.list", "element.tap", "window.list", "wait.until"]
    );
    let tap = steps[1];
    assert_eq!(
        tap.command.params["target"]["locator"]["name"]["text"], "Increment",
        "the locator as written, never only the handle it resolved to"
    );
    let result = tap.result.expect("the tap answered");
    assert_eq!(
        result.ok.as_ref().expect("it succeeded")["via"],
        "synthetic"
    );
    assert!(steps.iter().all(|step| step.result.is_some()));
    let seqs: Vec<u64> = steps.iter().map(|step| step.command.seq).collect();
    assert_eq!(seqs, [1, 2, 3, 4]);
}

#[test]
fn a_trace_cut_short_reads_as_incomplete() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "cut");
    {
        let mut driver = counter();
        driver
            .start_trace(TraceOptions::new(&dir))
            .expect("the trace starts");
        driver
            .main_window()
            .expect("a window")
            .act::<method::ElementTap>(TapParams::new(Locator::named("Increment")))
            .expect("the tap");
        // The session ends without finishing the trace, as a crash would end it.
    }
    let trace = Trace::open(&dir).expect("an incomplete trace still reads");
    assert!(!trace.is_complete());
    assert!(!trace.rows().iter().any(|row| matches!(row, Row::End(_))));

    // A writer stopped in the middle of a line: the rows before it still read, incomplete.
    let rows = dir.join("trace.jsonl");
    let mut text = std::fs::read_to_string(&rows).expect("the rows");
    text.push_str(r#"{"command":{"seq":9,"t_ms":4"#);
    std::fs::write(&rows, text).expect("the rows");
    let trace = Trace::open(&dir).expect("a torn last line ends the trace");
    assert!(!trace.is_complete());
    assert_eq!(trace.steps().len(), 2);
}

#[test]
fn a_reader_refuses_another_format_an_unknown_row_and_a_row_after_the_end() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "valid");
    let mut driver = counter();
    record(&mut driver, &dir, TraceOptions::new(&dir), |_| Ok(()));
    let rows = std::fs::read_to_string(dir.join("trace.jsonl")).expect("the rows");
    let (header, rest) = rows.split_once('\n').expect("a header line");
    let ours = format!("\"flui_trace\":{}", trace::FORMAT_VERSION);
    assert!(header.contains(&ours), "{header}");
    let of_format = |format: u32| {
        let header = header.replace(&ours, &format!("\"flui_trace\":{format}"));
        format!("{header}\n{rest}")
    };

    let cases = [
        ("newer", of_format(3), "a trace of format 3"),
        // Its handles are packed numbers, which this version refuses as handles.
        ("older", of_format(1), "a trace of format 1"),
        (
            "unknown_row",
            format!("{header}\n{{\"bookmark\":{{\"t_ms\":0}}}}\n{rest}"),
            "not a row",
        ),
        (
            "after_end",
            format!("{rows}{{\"end\":{{}}}}\n"),
            "after the trace's `end`",
        ),
        (
            "orphan_result",
            format!("{header}\n{{\"result\":{{\"seq\":7,\"t_ms\":0,\"ok\":null}}}}\n{rest}"),
            "not open",
        ),
    ];
    for (name, text, says) in cases {
        let case = trace_dir(&root, name);
        std::fs::create_dir_all(&case).expect("the directory");
        std::fs::write(case.join("trace.jsonl"), text).expect("the rows");
        let refused = Trace::open(&case).expect_err(name);
        let Error::Unreadable { message, .. } = &refused else {
            panic!("{name}: {refused:?}");
        };
        assert!(message.contains(says), "{name}: {message}");
    }
    // Unknown fields are a newer writer's additions, and are passed over.
    let case = trace_dir(&root, "additions");
    std::fs::create_dir_all(&case).expect("the directory");
    std::fs::write(
        case.join("trace.jsonl"),
        format!(
            "{}\n{rest}",
            header.replacen('{', "{\"comment\":\"new\",", 1)
        ),
    )
    .expect("the rows");
    assert!(Trace::open(&case).expect("additions read").is_complete());
    // A packed trace is a file, which the reader names.
    let packed = root.path().join("packed.zip");
    std::fs::write(&packed, b"PK").expect("the file");
    let refused = Trace::open(&packed).expect_err("a file");
    assert_eq!(
        refused.missing_capability().as_deref(),
        Some("trace_archive")
    );
}

/// A screen of one colour, the window's size.
pub(crate) fn flat_screen(
    placement: &flui_driver::protocol::session::Placement,
) -> flui_driver::Result<Image> {
    let side =
        |logical: f64| u32::try_from((logical * placement.scale).round() as i64).unwrap_or(1);
    Image::filled(
        side(placement.size.width),
        side(placement.size.height),
        [40, 80, 120, 255],
    )
}

#[test]
fn evidence_is_kept_once_and_past_the_budget_becomes_a_gap() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "evidence");
    let (lane, _) = ScriptedLane::new(Isolation::InProcess);
    let mut driver = counter()
        .with_lane(lane.screen(flat_screen))
        .expect("the lane");
    let options = TraceOptions::new(&dir).keep_captures(true);
    let trace = record(&mut driver, &dir, options, |driver| {
        let mut window = driver.main_window()?;
        window.capture(CaptureSource::Os)?;
        window.capture(CaptureSource::Os)?;
        Ok(())
    });
    let captures: Vec<_> = trace
        .steps()
        .into_iter()
        .filter(|step| step.command.method == "os.screenshot")
        .collect();
    assert_eq!(captures.len(), 2);
    let names: Vec<&String> = captures
        .iter()
        .map(|step| &step.result.expect("an answer").evidence[0])
        .collect();
    assert_eq!(names[0], names[1], "the same capture is one file");
    let file = trace.evidence(names[0]).expect("an evidence name");
    let kept = flui_driver::pixels::read_png(&file).expect("the evidence reads back");
    assert_eq!(kept.pixel(0, 0), Some([40, 80, 120, 255]));
    let other_name = names[0].replace(".png", ".exe");
    assert!(trace.evidence(&other_name).is_err(), "a picture or a tree");
    // A replay sends the captures nowhere: their rows are not in the method table yet, so it
    // lists them, and a replay that skipped a command did not match.
    let replayed = trace::replay(&trace, &mut counter()).expect("the replay runs");
    assert_eq!(replayed.divergence, None, "{replayed:?}");
    assert_eq!(replayed.skipped_commands.len(), 2);
    assert!(!replayed.matched());
    assert!(
        trace.evidence("evidence/../trace.jsonl").is_err(),
        "no path out of the trace"
    );

    let dir = trace_dir(&root, "budget");
    let (lane, _) = ScriptedLane::new(Isolation::InProcess);
    let mut driver = counter()
        .with_lane(lane.screen(flat_screen))
        .expect("the lane");
    let trace = record(
        &mut driver,
        &dir,
        TraceOptions::new(&dir)
            .keep_captures(true)
            .evidence_budget(16),
        |driver| driver.main_window()?.capture(CaptureSource::Os).map(drop),
    );
    let gap = trace
        .rows()
        .iter()
        .find_map(|row| match row {
            Row::Gap(gap) => Some(gap.clone()),
            _ => None,
        })
        .expect("a gap row");
    assert_eq!((gap.rows, gap.reason), (1, GapReason::EvidenceLost));
    let capture = trace
        .steps()
        .into_iter()
        .find(|step| step.command.method == "os.screenshot")
        .expect("the capture");
    assert_eq!(
        capture.result.expect("an answer").evidence,
        Vec::<String>::new()
    );
    assert!(!dir.join("evidence").exists());
}

#[test]
fn text_is_redacted_unless_the_session_keeps_it() {
    let secret = "correct-horse-battery-staple";
    let typed = |driver: &mut Driver| {
        driver
            .main_window()?
            .act::<method::ElementTypeText>(TypeTextParams::new(
                Locator::identifier("note"),
                secret,
            ))?;
        driver.main_window()?.read().map(drop)
    };
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "redacted");
    let trace = record(&mut notes(), &dir, TraceOptions::new(&dir), typed);
    let rows = std::fs::read_to_string(dir.join("trace.jsonl")).expect("the rows");
    assert!(!rows.contains(secret), "typed text is redacted");
    assert!(!rows.contains("Length: "), "the app's text is redacted");
    assert!(
        rows.contains("\"note\""),
        "the caller's locator is kept, so a replay resolves it"
    );
    let read = trace
        .steps()
        .into_iter()
        .find(|step| step.command.method == "window.snapshot")
        .and_then(|step| step.result)
        .and_then(|result| result.ok.clone())
        .expect("the read's tree");
    assert!(read.to_string().contains(REDACTED), "{read}");
    let typing = trace
        .steps()
        .into_iter()
        .find(|step| step.command.method == "element.type_text")
        .expect("the typing");
    assert_eq!(typing.command.params["text"], REDACTED);

    let dir = trace_dir(&root, "kept");
    let trace = record(
        &mut notes(),
        &dir,
        TraceOptions::new(&dir).keep_text(true),
        typed,
    );
    assert_eq!(trace.header().privacy, Privacy::KeepText);
    let rows = std::fs::read_to_string(dir.join("trace.jsonl")).expect("the rows");
    assert!(rows.contains(secret), "typed text is kept: {rows}");
    assert!(rows.contains("Length: "), "the app's text is kept: {rows}");
}

#[test]
fn a_trace_kept_on_failure_goes_with_a_passing_run_and_stays_with_a_failing_one() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "passing");
    let mut driver = counter();
    driver
        .start_trace(TraceOptions::new(&dir).mode(TraceMode::RetainOnFailure))
        .expect("the trace starts");
    let mut report = Report::new();
    report
        .check("the run", || tap_once(&mut driver))
        .expect("it passes");
    let summary = driver
        .finish_trace(&mut report)
        .expect("the trace finishes");
    assert_eq!(summary.dir, None);
    assert!(!dir.exists(), "a passing run leaves no trace");
    assert!(serde_json::to_value(&report).expect("a report serializes")["trace"].is_null());

    let dir = trace_dir(&root, "failing");
    let mut driver = counter();
    driver
        .start_trace(TraceOptions::new(&dir).mode(TraceMode::RetainOnFailure))
        .expect("the trace starts");
    let mut report = Report::new();
    let _ = report.check("the run", || {
        holds_within(
            &mut driver,
            is_named(count(), "Count: 9"),
            Duration::from_millis(100),
        )
    });
    assert_eq!(report.verdict(), Verdict::Fail);
    let summary = driver
        .finish_trace(&mut report)
        .expect("the trace finishes");
    assert_eq!(summary.dir.as_deref(), Some(dir.as_path()));
    assert_eq!(
        serde_json::to_value(&report).expect("a report serializes")["trace"],
        dir.display().to_string()
    );
    assert!(Trace::open(&dir).expect("kept").is_complete());

    // A run that could not be verified keeps its trace as a failing one does.
    let dir = trace_dir(&root, "unverified");
    let mut driver = counter();
    driver
        .start_trace(TraceOptions::new(&dir).mode(TraceMode::RetainOnFailure))
        .expect("the trace starts");
    let mut report = Report::new();
    report.not_run("a check the host cannot make", "no lane");
    assert_eq!(report.verdict(), Verdict::CannotVerify);
    let summary = driver
        .finish_trace(&mut report)
        .expect("the trace finishes");
    assert_eq!(summary.dir.as_deref(), Some(dir.as_path()));

    let refused = driver
        .finish_trace(&mut Report::new())
        .expect_err("no trace is being recorded");
    assert!(
        matches!(refused, Error::InvalidArgument { .. }),
        "{refused:?}"
    );
    let mut again = counter();
    again
        .start_trace(TraceOptions::new(&dir))
        .expect_err("a trace never writes over another");
}

/// A passing run removes the trace it wrote and nothing else: what was in the directory before it,
/// and what came to it during the run, is another's.
#[test]
fn a_passing_run_removes_only_what_its_trace_made() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let passing = |dir: &Path, during: &dyn Fn()| {
        let (lane, _) = ScriptedLane::new(Isolation::InProcess);
        let mut driver = counter()
            .with_lane(lane.screen(flat_screen))
            .expect("the lane");
        driver
            .start_trace(
                TraceOptions::new(dir)
                    .mode(TraceMode::RetainOnFailure)
                    .keep_captures(true),
            )
            .expect("the trace starts");
        driver
            .main_window()
            .expect("a window")
            .capture(CaptureSource::Os)
            .expect("a capture");
        assert!(dir.join("trace.jsonl").exists() && dir.join("input.jsonl").exists());
        during();
        let mut report = Report::new();
        report
            .check("the run", || -> flui_driver::Result<()> { Ok(()) })
            .expect("it passes");
        let summary = driver
            .finish_trace(&mut report)
            .expect("the trace finishes");
        assert_eq!(summary.dir, None);
    };
    let files = |dir: &Path| {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .expect("the directory")
            .map(|entry| {
                let name = entry.expect("an entry").file_name();
                name.to_string_lossy().into_owned()
            })
            .collect();
        names.sort();
        names
    };

    let dir = trace_dir(&root, "shared");
    std::fs::create_dir_all(dir.join("evidence")).expect("the directory");
    std::fs::write(dir.join("evidence/earlier.png"), b"theirs").expect("a file");
    std::fs::write(dir.join("notes.txt"), b"theirs").expect("a file");
    passing(&dir, &|| {
        assert_eq!(files(&dir.join("evidence")).len(), 2, "the capture is kept");
    });
    assert_eq!(files(&dir), ["evidence", "notes.txt"]);
    assert_eq!(files(&dir.join("evidence")), ["earlier.png"]);

    let dir = trace_dir(&root, "made");
    passing(&dir, &|| {
        std::fs::write(dir.join("log.txt"), b"theirs").expect("a file");
        std::fs::write(dir.join("evidence/theirs.png"), b"theirs").expect("a file");
    });
    assert_eq!(files(&dir), ["evidence", "log.txt"]);
    assert_eq!(files(&dir.join("evidence")), ["theirs.png"]);

    let dir = trace_dir(&root, "alone");
    passing(&dir, &|| {});
    assert!(!dir.exists(), "a directory it made goes with it");
}

/// A passing run says when it could not remove its trace, and one whose files went already has
/// nothing left to remove.
#[test]
fn a_trace_that_cannot_be_removed_is_reported() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let finish = |dir: &Path| {
        let mut driver = counter();
        driver
            .start_trace(TraceOptions::new(dir).mode(TraceMode::RetainOnFailure))
            .expect("the trace starts");
        // The file the trace closed goes, as a tool beside the run may take it.
        let input = dir.join("input.jsonl");
        let taken = trace_dir(&root, "taken.jsonl");
        std::fs::rename(&input, &taken).expect("the file is moved");
        (driver, input)
    };
    let passed = |mut driver: Driver| {
        let mut report = Report::new();
        report
            .check("the run", || -> flui_driver::Result<()> { Ok(()) })
            .expect("it passes");
        driver.finish_trace(&mut report)
    };

    let dir = trace_dir(&root, "gone");
    let (driver, _) = finish(&dir);
    passed(driver).expect("nothing is left to remove");
    assert!(!dir.exists());

    let dir = trace_dir(&root, "stuck");
    let (driver, input) = finish(&dir);
    std::fs::create_dir(&input).expect("a directory of its name");
    let error = passed(driver).expect_err("no file is there to remove");
    assert!(error.to_string().contains("input.jsonl"), "{error}");
    assert!(!dir.join("trace.jsonl").exists(), "the rest is removed");
}

/// A capture's file that is there already stands when it holds the capture, and is another's,
/// never written over, when it does not: the trace then says what it could not write.
#[test]
fn evidence_is_never_written_over_a_file_of_its_name() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let capture = |dir: &Path| {
        let (lane, _) = ScriptedLane::new(Isolation::InProcess);
        let mut driver = counter()
            .with_lane(lane.screen(flat_screen))
            .expect("the lane");
        driver
            .start_trace(TraceOptions::new(dir).keep_captures(true))
            .expect("the trace starts");
        driver
            .main_window()
            .expect("a window")
            .capture(CaptureSource::Os)
            .expect("a capture");
        driver.finish_trace(&mut Report::new())
    };
    let first = trace_dir(&root, "first");
    capture(&first).expect("the trace finishes");
    let evidence = std::fs::read_dir(first.join("evidence"))
        .expect("the evidence")
        .next()
        .expect("one capture")
        .expect("an entry");
    let there = |name: &str, bytes: &[u8]| {
        let dir = trace_dir(&root, name);
        std::fs::create_dir_all(dir.join("evidence")).expect("the directory");
        let file = dir.join("evidence").join(evidence.file_name());
        std::fs::write(&file, bytes).expect("a file");
        (dir, file)
    };

    let same = std::fs::read(evidence.path()).expect("the capture");
    let (dir, _) = there("same", &same);
    capture(&dir).expect("the capture is there already");
    let trace = Trace::open(&dir).expect("it reads");
    assert!(
        trace
            .steps()
            .iter()
            .any(|step| step.result.is_some_and(|result| result.evidence.len() == 1)),
        "the result names it"
    );

    let (dir, file) = there("other", b"theirs");
    let refused = capture(&dir).expect_err("the capture could not be written");
    assert!(matches!(refused, Error::Io(_)), "{refused:?}");
    assert!(
        refused
            .to_string()
            .contains(&*evidence.file_name().to_string_lossy()),
        "{refused}"
    );
    assert_eq!(std::fs::read(file).expect("the file"), b"theirs");
}

/// A link in the place of the evidence would take the captures where no reader follows it.
#[cfg(unix)]
#[test]
fn evidence_is_never_written_through_a_link() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let elsewhere = root.path().join("elsewhere");
    std::fs::create_dir(&elsewhere).expect("the directory");
    let dir = trace_dir(&root, "linked");
    std::fs::create_dir(&dir).expect("the directory");
    std::os::unix::fs::symlink(&elsewhere, dir.join("evidence")).expect("the link");
    let (lane, _) = ScriptedLane::new(Isolation::InProcess);
    let mut driver = counter()
        .with_lane(lane.screen(flat_screen))
        .expect("the lane");
    driver
        .start_trace(TraceOptions::new(&dir).keep_captures(true))
        .expect("the trace starts");
    driver
        .main_window()
        .expect("a window")
        .capture(CaptureSource::Os)
        .expect("a capture");
    let refused = driver
        .finish_trace(&mut Report::new())
        .expect_err("the capture could not be written");
    assert!(refused.to_string().contains("evidence"), "{refused}");
    let there = std::fs::read_dir(&elsewhere).expect("the directory");
    assert_eq!(there.count(), 0, "nothing was written through the link");
}

#[test]
fn a_headless_replay_has_no_divergence_and_a_changed_app_diverges_at_its_wait() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "stepper");
    let trace = record(&mut stepper(1), &dir, TraceOptions::new(&dir), tap_once);

    let same = trace::replay(&trace, &mut stepper(1)).expect("the replay runs");
    assert_eq!(same.divergence, None, "{same:?}");
    assert!(same.matched(), "{same:?}");
    assert_eq!(same.replayed, 4);

    let changed = trace::replay(&trace, &mut stepper(2)).expect("the replay runs");
    let divergence = changed.divergence.expect("the changed app diverges");
    assert_eq!(
        (divergence.seq, divergence.method.as_str()),
        (4, "wait.until")
    );
    assert_eq!(divergence.at, "/end");
    // The changed app is idle with a count the wait cannot see change: the headless host,
    // which composes its half, ends the wait idle (ADR-0400 §3).
    assert_eq!(
        (divergence.expected, divergence.actual),
        (serde_json::json!("satisfied"), serde_json::json!("idle"))
    );
}

/// The trace in `dir` with `edit` applied to each line's JSON.
pub(crate) fn rewrite(dir: &Path, mut edit: impl FnMut(&mut serde_json::Value)) {
    let path = dir.join("trace.jsonl");
    let text = std::fs::read_to_string(&path).expect("the rows");
    let edited = text.lines().fold(String::new(), |mut out, line| {
        let mut value: serde_json::Value = serde_json::from_str(line).expect("a JSON line");
        edit(&mut value);
        out.push_str(&value.to_string());
        out.push('\n');
        out
    });
    std::fs::write(&path, edited).expect("the rows");
}

#[test]
fn a_replay_leaves_out_frames_and_compares_positions_only_at_exact_fidelity() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "fidelity");
    record(&mut stepper(1), &dir, TraceOptions::new(&dir), tap_once);
    // The wait's answer recorded other frame counts and its element somewhere else.
    rewrite(&dir, |row| {
        if let Some(ok) = row.pointer_mut("/result/ok")
            && ok.get("end").is_some()
        {
            ok["frames"] = 999.into();
            let x = ok["observation"]["matched"][0]["surface_rect"]["x"]
                .as_i64()
                .expect("the matched element's bounds");
            ok["observation"]["matched"][0]["surface_rect"]["x"] = (x + 7).into();
        }
    });
    let exact = trace::replay(&Trace::open(&dir).expect("it reads"), &mut stepper(1))
        .expect("the replay runs");
    let divergence = exact.divergence.expect("an exact lane compares positions");
    assert_eq!(
        divergence.at, "/observation/matched/0/surface_rect/x",
        "{divergence:?}"
    );

    rewrite(&dir, |row| {
        if row.get("flui_trace").is_some() {
            row["fidelity"]["positions"] = "order".into();
        }
    });
    let order = trace::replay(&Trace::open(&dir).expect("it reads"), &mut stepper(1))
        .expect("the replay runs");
    assert_eq!(
        order.divergence, None,
        "frames never compare, and positions not at order fidelity"
    );
}

/// An inspected render object's visible part is a position, as its box is: a lane that keeps only
/// the order of events does not compare it, whole or absent.
#[test]
fn a_replay_compares_the_visible_part_of_a_render_object_only_at_exact_fidelity() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "visible");
    record(&mut stepper(1), &dir, TraceOptions::new(&dir), |driver| {
        let window = driver.main_window()?.id();
        driver
            .call::<method::InspectRenderTree>(InspectParams::new(window))
            .map(drop)
    });
    // The recorded window was smaller: it cut the first box and hid the second.
    let mut cut = 0;
    rewrite(&dir, |row| {
        let Some(nodes) = row.pointer_mut("/result/ok/nodes") else {
            return;
        };
        for node in nodes.as_array_mut().expect("a list of nodes") {
            let Some(shown) = node.get_mut("shown").and_then(|it| it.as_object_mut()) else {
                continue;
            };
            match cut {
                0 => shown["visible"]["width"] = 1.into(),
                1 => drop(shown.remove("visible")),
                _ => continue,
            }
            cut += 1;
        }
    });
    assert_eq!(cut, 2, "the window shows two render objects at least");
    let exact = trace::replay(&Trace::open(&dir).expect("it reads"), &mut stepper(1))
        .expect("the replay runs");
    let divergence = exact.divergence.expect("an exact lane compares positions");
    assert!(
        divergence.at.ends_with("/shown/visible/width"),
        "{divergence:?}"
    );

    rewrite(&dir, |row| {
        if row.get("flui_trace").is_some() {
            row["fidelity"]["positions"] = "order".into();
        }
    });
    let order = trace::replay(&Trace::open(&dir).expect("it reads"), &mut stepper(1))
        .expect("the replay runs");
    assert_eq!(order.divergence, None);
}

#[test]
fn a_trace_of_another_protocol_is_refused_before_any_command() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "older");
    record(&mut counter(), &dir, TraceOptions::new(&dir), tap_once);
    rewrite(&dir, |row| {
        if row.get("flui_trace").is_some() {
            row["protocol"] = "0.30".into();
        }
    });
    let probe = Probe::default();
    let held = probe.clone();
    let mut app = Driver::launch(Launch::headless(move || Counter { probe: held }))
        .expect("the headless app starts");
    let speaks = app.protocol();
    let refused = trace::replay(&Trace::open(&dir).expect("it reads"), &mut app)
        .expect_err("a trace of another wire is not replayed");
    let Error::Version {
        app: answered,
        client,
        ..
    } = &refused
    else {
        panic!("a version refusal: {refused:?}");
    };
    assert_eq!(
        (*answered, *client),
        (Some(speaks), Some(ProtocolVersion::new(0, 30))),
        "{refused}"
    );
    assert_eq!(probe.presses(), 0, "nothing of the trace was sent");
}

#[test]
fn a_trace_records_the_apps_layers_only_when_asked() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "no_layers");
    let trace = record(
        &mut counter(),
        &dir,
        TraceOptions::new(&dir).record_layers(false),
        |driver| driver.windows().map(drop),
    );
    assert_eq!(trace.header().layers, []);
    assert_eq!(trace.input_recording(), None);
    let dir = trace_dir(&root, "layers");
    let trace = record(&mut counter(), &dir, TraceOptions::new(&dir), |driver| {
        driver.windows().map(drop)
    });
    assert_eq!(
        trace.header().layers,
        [flui_driver::protocol::record::RecordLayer::Input]
    );
}

#[test]
fn every_text_field_of_the_wire_is_redacted_or_named_as_kept() {
    // Strings of the wire that carry no text the app shows or the user typed.
    const KEPT: &[&str] = &[
        // The label of the command a caller asked for, its selector as a text match is.
        "command",
        // Handles, ids the author or the toolkit assigns (ADR-0240), and paths the caller gave.
        "artifact",
        "automation_id",
        "class_name",
        "endpoint",
        "handle",
        "id",
        "identifier",
        "persistent_key",
        // The names an action sequence gave its pointer sources, which `session.holds` lists.
        "pointers",
        "root",
        "token_file",
        "tree",
        // Names from a vocabulary: methods, capabilities, actions, kinds, roles, media types,
        // the reasons of a performance verdict.
        "action",
        "capability",
        "client",
        "kind",
        "kind_args",
        "links",
        "media",
        "member_type",
        "method",
        "methods",
        "mime",
        "native_role",
        "provenance",
        "reasons",
        // The lifecycle hook, frame step or sampling stage a log entry names.
        "site",
        "tags",
        "target",
        "ty",
        // A view of the app's code in a span's report: its type, where the code creates it, and the
        // field that is not compared.
        "created_at",
        "type_name",
        "uncompared",
        "view",
        // Key identities, which ADR-0215 §5 keeps: a recorded key's name, code, modifiers and dead
        // key; the character it types is redacted, and its code with it by the recording. A
        // sequence's keys and a chord's are `KEY_FIELDS`.
        "code",
        "dead",
        "modifiers",
        "named",
        // The bytes of a file an answer gives, which every trace replaces with their digest, the digest of
        // what an application saved, and the kinds of file it offers.
        "contents",
        "extensions",
        "mime_types",
        "sha256",
        // What a server names a layout it keeps: `l3`.
        "earlier",
        "from",
        "layout",
        // The names of the events an app tells of.
        "events",
        // What an app says of its build: FLUI's version and the processor it was built for.
        "arch",
        "flui",
        // What a span's numbers are not good for, in the words of the driver.
        "cautions",
        // A launch's arguments, as the caller wrote them.
        "args",
        // The regional preferences an app reads, which name a locale, not what anyone typed.
        "first_weekday",
        "hour_cycle",
        "locales",
        "measurement",
        "numbering",
        "numeric_region",
        "region",
        // What an exploration or a check came to, which a run answers and no trace of an app holds.
        "cut_short",
        "element",
        "how",
        "leaks",
        "notes",
        "refused",
        "rule",
        "says",
        "silent",
        "steps",
        "test",
        "unanswered",
        "what",
    ];
    let schema_path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        "../flui-protocol/tests/schema/protocol-{}.json",
        flui_driver::protocol::version::PROTOCOL_VERSION
    ));
    let mut schema: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&schema_path).expect("the schema golden"))
            .expect("JSON");
    // Answered from the files of the project with no connection, so no trace holds them. What else has a
    // field of the same name is still asked about.
    let methods = schema["methods"].as_object_mut().expect("the methods");
    let before = methods.len();
    methods.retain(|name, _| !flui_driver::references::answers(name));
    assert_eq!(before - methods.len(), 4);
    leave_out_arguments(&mut schema);
    let mut free = std::collections::BTreeSet::new();
    free_strings(&schema, &mut free);
    assert!(free.contains("name") && !free.contains("like"), "{free:?}");
    let unclassified: Vec<&String> = free
        .iter()
        .filter(|name| {
            !trace::TEXT_FIELDS.contains(&name.as_str())
                && !trace::KEY_FIELDS.contains(&name.as_str())
                && !KEPT.contains(&name.as_str())
        })
        .collect();
    assert!(
        unclassified.is_empty(),
        "string fields neither redacted (trace::TEXT_FIELDS, trace::KEY_FIELDS) nor kept: {unclassified:?}"
    );
}

#[test]
fn no_alternative_types_a_field_two_ways() {
    // A replay follows every alternative of a choice (an optional value, a tagged enum) when it
    // looks for handles, which finds the right positions only while no two alternatives of one
    // choice type a field of the same name as a handle in one and as something else in another.
    let schema_path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        "../flui-protocol/tests/schema/protocol-{}.json",
        flui_driver::protocol::version::PROTOCOL_VERSION
    ));
    let schema: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&schema_path).expect("the schema golden"))
            .expect("JSON");
    let definitions = schema["$defs"].as_object().expect("definitions").clone();
    let resolve = |start: &serde_json::Value| -> serde_json::Value {
        let mut node = start.clone();
        for _ in 0..64 {
            let Some(name) = node
                .get("$ref")
                .and_then(serde_json::Value::as_str)
                .and_then(|reference| reference.strip_prefix("#/$defs/"))
            else {
                break;
            };
            if HANDLES.contains(&name) {
                break;
            }
            match definitions.get(name) {
                Some(definition) => node = definition.clone(),
                None => break,
            }
        }
        node
    };
    let mut conflicts = Vec::new();
    let mut choices = Vec::new();
    collect_choices(&schema, &mut choices);
    for options in choices {
        let mut typed: std::collections::BTreeMap<String, bool> = std::collections::BTreeMap::new();
        for option in &options {
            let option = resolve(option);
            let Some(properties) = option
                .get("properties")
                .and_then(serde_json::Value::as_object)
            else {
                continue;
            };
            for (name, property) in properties {
                let handle = is_handle_schema(property);
                if let Some(earlier) = typed.insert(name.clone(), handle)
                    && earlier != handle
                {
                    conflicts.push(name.clone());
                }
            }
        }
    }
    assert!(
        conflicts.is_empty(),
        "fields a handle in one alternative and not in another: {conflicts:?}"
    );
}

/// Every `anyOf` and `oneOf` list anywhere in `schema`.
fn collect_choices(schema: &serde_json::Value, found: &mut Vec<Vec<serde_json::Value>>) {
    match schema {
        serde_json::Value::Object(fields) => {
            for key in ["anyOf", "oneOf"] {
                if let Some(serde_json::Value::Array(options)) = fields.get(key) {
                    found.push(options.clone());
                }
            }
            for value in fields.values() {
                collect_choices(value, found);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_choices(item, found);
            }
        }
        _ => {}
    }
}

/// The definitions of a handle's schema.
const HANDLES: [&str; 6] = [
    "WindowId",
    "ElementId",
    "ElementRef",
    "TrailEntryId",
    "InspectHandle",
    "DialogId",
];

/// Whether a property's schema is a handle, alone, optional or in a list.
fn is_handle_schema(schema: &serde_json::Value) -> bool {
    let reference = |schema: &serde_json::Value| {
        schema
            .get("$ref")
            .and_then(serde_json::Value::as_str)
            .and_then(|reference| reference.strip_prefix("#/$defs/"))
            .is_some_and(|name| HANDLES.contains(&name))
    };
    reference(schema)
        || schema.get("items").is_some_and(reference)
        || ["anyOf", "oneOf"].iter().any(|key| {
            schema
                .get(*key)
                .and_then(serde_json::Value::as_array)
                .is_some_and(|options| options.iter().any(&reference))
        })
}

#[test]
fn no_field_the_trace_redacts_holds_a_handle() {
    let schema_path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        "../flui-protocol/tests/schema/protocol-{}.json",
        flui_driver::protocol::version::PROTOCOL_VERSION
    ));
    let schema: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&schema_path).expect("the schema golden"))
            .expect("JSON");
    let mut handles = std::collections::BTreeSet::new();
    handle_properties(&schema, &mut handles);
    // A replay finds handles by each method's schema, so a name that is a handle in one type and
    // text in another (`id`) is mapped where it is a handle and left alone where it is text. The
    // redaction goes by name: a name it redacts must be text in every type, or it would destroy
    // the handles a replay pairs.
    let redacted: Vec<&String> = handles
        .iter()
        .filter(|name| trace::TEXT_FIELDS.contains(&name.as_str()))
        .collect();
    assert!(
        redacted.is_empty(),
        "fields both redacted and holding a handle somewhere: {redacted:?}"
    );
    assert!(
        handles.contains("id") && handles.contains("window"),
        "{handles:?}"
    );
}

/// The names of the properties anywhere in `schema` whose value is a handle, alone, optional or
/// in a list.
fn handle_properties(schema: &serde_json::Value, found: &mut std::collections::BTreeSet<String>) {
    match schema {
        serde_json::Value::Object(fields) => {
            if let Some(serde_json::Value::Object(properties)) = fields.get("properties") {
                for (name, property) in properties {
                    if is_handle_schema(property) {
                        found.insert(name.clone());
                    }
                }
            }
            for value in fields.values() {
                handle_properties(value, found);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                handle_properties(item, found);
            }
        }
        _ => {}
    }
}

/// Take what stands under one of [`trace::ARGUMENT_FIELDS`] out of `schema`, with the definitions nothing else
/// of it refers to: all of it is redacted, whatever a field there is called.
fn leave_out_arguments(schema: &mut serde_json::Value) {
    match schema {
        serde_json::Value::Object(fields) => {
            if let Some(serde_json::Value::Object(properties)) = fields.get_mut("properties") {
                properties.retain(|name, _| !trace::ARGUMENT_FIELDS.contains(&name.as_str()));
            }
            fields.values_mut().for_each(leave_out_arguments);
            let Some(serde_json::Value::Object(mut definitions)) = fields.remove("$defs") else {
                return;
            };
            let mut left = std::collections::BTreeSet::new();
            fields
                .values()
                .for_each(|value| references(value, &mut left));
            let mut reached = serde_json::Map::new();
            while let Some(name) = left.pop_first() {
                if let Some(definition) = definitions.remove(&name) {
                    references(&definition, &mut left);
                    reached.insert(name, definition);
                }
            }
            fields.insert("$defs".to_owned(), reached.into());
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(leave_out_arguments),
        _ => {}
    }
}

/// The names of the definitions `schema` refers to.
fn references(schema: &serde_json::Value, found: &mut std::collections::BTreeSet<String>) {
    match schema {
        serde_json::Value::Object(fields) => {
            let named = fields.get("$ref").and_then(serde_json::Value::as_str);
            found.extend(named.and_then(|named| Some(named.rsplit_once('/')?.1.to_owned())));
            fields.values().for_each(|value| references(value, found));
        }
        serde_json::Value::Array(items) => items.iter().for_each(|item| references(item, found)),
        _ => {}
    }
}

/// The names of the properties anywhere in `schema` that hold a free string: a string with no
/// `const`, `enum` or `pattern`, alone or beside `null`.
fn free_strings(schema: &serde_json::Value, found: &mut std::collections::BTreeSet<String>) {
    match schema {
        serde_json::Value::Object(fields) => {
            if let Some(serde_json::Value::Object(properties)) = fields.get("properties") {
                for (name, property) in properties {
                    if is_free_string(property) {
                        found.insert(name.clone());
                    }
                }
            }
            for value in fields.values() {
                free_strings(value, found);
            }
        }
        serde_json::Value::Array(items) => items.iter().for_each(|item| free_strings(item, found)),
        _ => {}
    }
}

fn is_free_string(property: &serde_json::Value) -> bool {
    let plain = |schema: &serde_json::Value| {
        let typed = match schema.get("type") {
            Some(serde_json::Value::String(kind)) => kind == "string",
            Some(serde_json::Value::Array(kinds)) => kinds.iter().any(|kind| kind == "string"),
            _ => false,
        };
        typed
            && ["const", "enum", "pattern", "format"]
                .iter()
                .all(|key| schema.get(*key).is_none())
    };
    if plain(property) {
        return true;
    }
    if let Some(items) = property.get("items")
        && plain(items)
    {
        return true;
    }
    ["anyOf", "oneOf"].iter().any(|key| {
        property
            .get(*key)
            .and_then(serde_json::Value::as_array)
            .is_some_and(|options| options.iter().any(&plain))
    })
}

/// A `recording.native_line` event line of stream 0 of recording 1.
#[cfg(any(unix, windows))]
fn native_line(line: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "event": "recording.native_line",
        "params": { "recording": 1, "window": "w1", "stream": 0, "line": line },
    })
}

/// A `recording.row` event line of recording 1.
#[cfg(any(unix, windows))]
fn input_row(row: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "event": "recording.row",
        "params": { "recording": 1, "window": "w1", "row": row },
    })
}

/// A stand-in app that serves the input and native layers of a recording: it sends the lines of
/// one native stream and then `lines` once the recording starts.
#[cfg(any(unix, windows))]
fn native_app(lines: Vec<serde_json::Value>) -> flui_driver::testing::ScriptedAgent {
    use flui_driver::protocol::record::RecordLayer;
    use flui_driver::protocol::session::Capabilities;
    use flui_driver::testing::{AfterLines, Reply, ScriptedAgent};
    use serde_json::json;

    let mut capabilities = Capabilities::default();
    capabilities.methods = [
        "window.list",
        "window.placement",
        "recording.start",
        "recording.stop",
    ]
    .map(str::to_owned)
    .to_vec();
    capabilities.record = vec![RecordLayer::Input, RecordLayer::Native];
    let mut asked_native = false;
    ScriptedAgent::start_with(
        capabilities,
        Box::new(move |method, params| match method {
            "window.list" => Reply::Result(json!({ "windows": ["w1"] })),
            "window.placement" => Reply::Result(json!({
                "window": "w1", "size": { "width": 320.0, "height": 200.0 }, "scale": 2.0,
                "visible": true, "focused": true,
            })),
            "recording.start" => {
                asked_native = params["layers"] == json!(["input", "native"]);
                let mut sent = vec![
                    native_line(json!({ "header": { "flui_native_recording": 4, "backend": "win32" } })),
                    native_line(json!({ "row": { "row": "click_settings" } })),
                    native_line(json!({ "gap": { "rows": 2 } })),
                ];
                sent.extend(lines.iter().cloned());
                Reply::ResultThenLines {
                    result: json!({
                        "recording": 1,
                        "window": "w1",
                        "header": { "flui_recording": 7, "clock": "monotonic", "windows": [{ "window": 1, "scale_factor": 2.0 }] },
                    }),
                    lines: sent,
                    then: AfterLines::Serve,
                }
            }
            // The app sends the recording's `end` row before it answers the stop, as the agent
            // does (ADR-0288 §11).
            "recording.stop" => Reply::LinesThenResult {
                lines: vec![input_row(json!({ "end": { "lost_rows": 0 } }))],
                result: json!({ "rows": 1, "lost_rows": 0, "native_lost_rows": 2, "complete": asked_native }),
            },
            _ => Reply::Close,
        }),
    )
    .expect("the stand-in starts")
}

/// A driver attached to `agent`.
#[cfg(any(unix, windows))]
fn attached(agent: &flui_driver::testing::ScriptedAgent) -> Driver {
    Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(5)).expect("attached")
}

/// A report of one check that passed.
#[cfg(any(unix, windows))]
fn passed() -> Report {
    let mut report = Report::new();
    report.push(flui_driver::protocol::report::Check::new(
        "recorded",
        flui_driver::protocol::report::Outcome::Passed,
    ));
    report
}

#[cfg(any(unix, windows))]
#[test]
fn a_trace_holds_the_apps_native_recording_and_reads_it_back_without_the_core() {
    use flui_driver::protocol::native_recording::{Backend, Row as NativeRow};
    use flui_driver::protocol::record::RecordLayer;
    use serde_json::json;

    let agent = native_app(vec![
        input_row(json!({ "deadline": { "window": 1, "t": 5, "member": 1 } })),
        json!({ "event": "events.gap", "params": { "missed": 3 } }),
    ]);
    let mut driver = attached(&agent);
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "native");
    driver
        .start_trace(TraceOptions::new(&dir))
        .expect("the trace starts");
    driver
        .windows()
        .expect("a command between the start and the stop");
    let mut report = passed();
    let summary = driver
        .finish_trace(&mut report)
        .expect("the trace finishes");
    let stopped = summary
        .recording
        .expect("the app's recording came to an end");
    assert!(
        stopped.complete,
        "recording.start asked for the input and native layers"
    );
    assert_eq!(
        (
            summary.native.len(),
            summary.native[0].rows,
            summary.native[0].lost_rows
        ),
        (1, 1, 2)
    );

    let trace = Trace::open(&dir).expect("the trace reads back");
    assert_eq!(
        trace.header().layers,
        [RecordLayer::Input, RecordLayer::Native]
    );
    let input =
        std::fs::read_to_string(trace.input_recording().expect("input.jsonl")).expect("it reads");
    let lines: Vec<&str> = input.lines().collect();
    assert_eq!(lines.len(), 3, "the header, the row and the end: {input}");
    assert!(lines[2].contains("\"end\""), "{input}");
    let native = trace
        .native_recordings()
        .expect("the native layer reads through the protocol");
    assert_eq!(native.len(), 1);
    assert_eq!(native[0].header.backend, Backend::Win32);
    let rows: Vec<&NativeRow> = native[0].rows().collect();
    assert!(
        matches!(
            rows.as_slice(),
            [NativeRow::ClickSettings { settings: None, .. }]
        ),
        "{rows:?}"
    );
    assert_eq!(
        native[0].lost_rows(),
        2,
        "the gap stays where the stream lost rows"
    );
    let (events, dropped) = driver.take_events();
    assert_eq!(dropped, 0);
    assert!(
        matches!(events.as_slice(), [flui_driver::protocol::events::Event::EventsGap(gap)] if gap.missed == 3),
        "the recording's rows were the trace's, and every other event is still the caller's: \
         {events:?}"
    );
    let event = trace
        .rows()
        .iter()
        .find_map(|row| match row {
            Row::Event(event) => Some(event.clone()),
            _ => None,
        })
        .expect("the event is in the trace too");
    assert_eq!(
        (event.name.as_str(), &event.params),
        ("events.gap", &json!({ "missed": 3 }))
    );
    drop(driver);
    agent
        .join(Duration::from_secs(5))
        .expect("the stand-in ends");
}

/// The native layer's files are the trace's own, so a passing run removes them with the rest.
#[cfg(any(unix, windows))]
#[test]
fn a_passing_run_removes_the_native_layer_too() {
    let agent = native_app(Vec::new());
    let mut driver = attached(&agent);
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "native");
    driver
        .start_trace(TraceOptions::new(&dir).mode(TraceMode::RetainOnFailure))
        .expect("the trace starts");
    let summary = driver
        .finish_trace(&mut passed())
        .expect("the trace finishes");
    assert_eq!(summary.native.len(), 1, "it held a native stream");
    assert_eq!(summary.dir, None);
    assert!(!dir.exists(), "{:?}", std::fs::read_dir(&dir));
    drop(driver);
    agent
        .join(Duration::from_secs(5))
        .expect("the stand-in ends");
}

/// The rows of the trace's recording that arrive while the caller takes its events are the
/// trace's all the same.
#[cfg(any(unix, windows))]
#[test]
fn taking_events_loses_no_row_of_the_recording() {
    use serde_json::json;

    // Few enough for the connection's queue, enough to still arrive while the first are written.
    const ROWS: u64 = 1000;
    let rows =
        (0..ROWS).map(|t| input_row(json!({ "deadline": { "window": 1, "t": t, "member": 1 } })));
    let agent = native_app(rows.collect());
    let mut driver = attached(&agent);
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "taken");
    driver
        .start_trace(TraceOptions::new(&dir))
        .expect("the trace starts");
    let input = dir.join("input.jsonl");
    let written = || {
        let text = std::fs::read_to_string(&input).unwrap_or_default();
        text.lines().count() as u64
    };
    let end = std::time::Instant::now() + Duration::from_secs(5);
    while written() <= ROWS && std::time::Instant::now() < end {
        let (events, dropped) = driver.take_events();
        assert!(events.is_empty() && dropped == 0, "{events:?}");
    }
    driver
        .finish_trace(&mut passed())
        .expect("the trace finishes");
    let text = std::fs::read_to_string(&input).expect("the recording");
    assert_eq!(
        text.lines()
            .filter(|line| line.contains("deadline"))
            .count() as u64,
        ROWS
    );
    drop(driver);
    agent
        .join(Duration::from_secs(5))
        .expect("the stand-in ends");
}

#[test]
fn a_native_recording_past_its_bounds_or_of_a_newer_version_is_refused() {
    use flui_driver::protocol::native_recording::MAX_LINE_BYTES;
    use flui_driver::trace::native;

    let root = tempfile::tempdir().expect("a temporary directory");
    let path = root.path().join("0.jsonl");
    let header = r#"{"flui_native_recording":4,"backend":"headless"}"#;
    std::fs::write(&path, format!("{header}\n{{\"row\":\"click_settings\"}}\n")).expect("the file");
    let read = native::read(&path).expect("a recording within its bounds");
    assert_eq!(read.rows().count(), 1);

    let cases = [
        (
            "newer",
            r#"{"flui_native_recording":99,"backend":"headless"}"#.to_owned() + "\n",
            "version 99",
        ),
        (
            "long",
            format!(
                "{header}\n{{\"row\":\"click_settings\",\"pad\":\"{}\"}}\n",
                "x".repeat(MAX_LINE_BYTES)
            ),
            "longer than",
        ),
        (
            "unknown",
            format!("{header}\n{{\"row\":\"teleport\"}}\n"),
            "not a row",
        ),
    ];
    for (name, text, says) in cases {
        std::fs::write(&path, text).expect("the file");
        let refused = native::read(&path).expect_err(name);
        let Error::Unreadable { message, line, .. } = &refused else {
            panic!("{name}: {refused:?}");
        };
        assert!(message.contains(says), "{name}: {message}");
        assert!(line.is_some(), "{name}: the line is named");
    }
}

#[test]
fn an_app_launch_row_is_skipped_by_a_replay_and_written_as_no_call_by_codegen() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let source = trace_dir(&root, "source");
    record(
        &mut stepper(1),
        &source,
        TraceOptions::new(&source),
        tap_once,
    );
    let header = std::fs::read_to_string(source.join("trace.jsonl"))
        .expect("the rows")
        .lines()
        .next()
        .expect("a header")
        .to_owned();

    let dir = trace_dir(&root, "launch");
    std::fs::create_dir_all(&dir).expect("the directory");
    let command = serde_json::json!({ "command": {
        "seq": 1, "t_ms": 0, "method": "app.launch", "params": { "app": "stepper" },
    } });
    let result = serde_json::json!({ "result": { "seq": 1, "t_ms": 0, "ok": {} } });
    std::fs::write(
        dir.join("trace.jsonl"),
        format!("{header}\n{command}\n{result}\n"),
    )
    .expect("the rows");
    let trace = Trace::open(&dir).expect("it reads");

    let replayed = trace::replay(&trace, &mut stepper(1)).expect("the replay runs");
    assert_eq!(replayed.replayed, 0, "{replayed:?}");
    assert_eq!(replayed.refused, None, "{replayed:?}");
    assert_eq!(replayed.divergence, None, "{replayed:?}");
    let skipped = replayed
        .skipped_commands
        .first()
        .expect("the launch row is skipped");
    assert_eq!((skipped.seq, skipped.method.as_str()), (1, "app.launch"));
    assert!(
        skipped.reason.contains("begins or ends a session"),
        "{skipped:?}"
    );

    let generated = trace::codegen(
        &trace,
        &CodegenOptions::new("generated", "Launch::headless(app)"),
    )
    .expect("a test");
    assert!(
        !generated.contains("call_by_name("),
        "no call for the launch: {generated}"
    );
    assert!(
        generated.contains("app.launch (seq 1): it begins or ends a session"),
        "{generated}"
    );
}

/// A trace of an app that is still starting begins once its first window is there, whose size its
/// header holds for the replay to compare; the replay waits for the window as well.
#[test]
fn a_trace_and_its_replay_wait_for_the_window_of_an_app_that_starts() {
    let starting = || {
        let mut looked = 0;
        let agent = ScriptedAgent::start(
            &[method::WindowList::NAME, method::WindowPlacement::NAME],
            Box::new(move |name, _| {
                Reply::Result(match name {
                    "window.list" => {
                        looked += 1;
                        if looked > 2 {
                            json!({ "windows": ["w1"] })
                        } else {
                            json!({ "windows": [], "starting": true })
                        }
                    }
                    _ => json!({
                        "window": "w1", "size": { "width": 320.0, "height": 200.0 }, "scale": 2.0,
                        "visible": true, "focused": true,
                    }),
                })
            }),
        )
        .expect("the stand-in binds its endpoint");
        let driver = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))
            .expect("the driver attaches");
        (agent, driver)
    };
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "starting");
    let (_agent, mut driver) = starting();
    let trace = record(&mut driver, &dir, TraceOptions::new(&dir), |driver| {
        driver.main_window().map(drop)
    });
    let window = trace.header().window.expect("the window that opened");
    assert_eq!((window.width, window.height), (320.0, 200.0));

    let (_agent, mut driver) = starting();
    let report = trace::replay(&trace, &mut driver).expect("the replay waits for the window");
    assert!(report.matched(), "{report:?}");
}

/// A trace that holds captures by the app replays against the app unchanged: the driver's own are
/// skipped, being no one answer of the app's, and a call of the method itself compares by what it
/// says of the picture and not by which payload of its connection it was. Fails if a capture is
/// recorded under the method's name, or a payload's number is compared.
#[test]
fn a_trace_of_the_apps_own_captures_replays() {
    let attach = |scale: f64| {
        let agent = ScriptedAgent::start(
            &[method::WindowList::NAME, method::WindowScreenshot::NAME],
            Box::new(move |name, _| match name {
                "window.list" => Reply::Result(serde_json::json!({ "windows": ["w1"] })),
                _ => Reply::Screenshot(Screenshot::new(
                    CaptureSource::Presented,
                    1,
                    1,
                    scale,
                    Pixels::rgba8(vec![40, 80, 120, 255]),
                )),
            }),
        )
        .expect("the stand-in binds its endpoint");
        let driver = Driver::attach(&agent.endpoint(), agent.token(), Duration::from_secs(10))
            .expect("the driver attaches");
        (agent, driver)
    };
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "own-captures");
    let (_agent, mut driver) = attach(1.0);
    let trace = record(&mut driver, &dir, TraceOptions::new(&dir), |driver| {
        let mut window = driver.main_window()?;
        window.capture(CaptureSource::Presented)?;
        window.capture_stable(CaptureSource::Presented, Duration::from_secs(1))?;
        let window = window.id();
        driver
            .call::<method::WindowScreenshot>(ScreenshotParams::new(window))
            .map(drop)
    });
    let count = |method: &str| {
        let steps = trace.steps();
        steps
            .iter()
            .filter(|step| step.command.method == method)
            .count()
    };
    assert_eq!(
        (
            count("pixels.capture"),
            count("pixels.capture_stable"),
            count("window.screenshot")
        ),
        (1, 1, 1)
    );

    let (_agent, mut same) = attach(1.0);
    let replayed = trace::replay(&trace, &mut same).expect("the replay runs");
    assert_eq!(replayed.divergence, None, "{replayed:?}");
    assert_eq!(replayed.skipped_commands.len(), 2, "{replayed:?}");
    let (_agent, mut rescaled) = attach(2.0);
    let replayed = trace::replay(&trace, &mut rescaled).expect("the replay runs");
    assert_eq!(
        replayed.divergence.map(|found| found.at).as_deref(),
        Some("/scale"),
        "what the answer says of the picture is compared"
    );
}
