//! `flui perf trend`, end to end over records files on disk: what it prints, warns and appends
//! for tonight's records against a history directory laid out as a workflow downloads it.

use std::fs;
use std::path::Path;

use assert_cmd::cargo::cargo_bin_cmd;
use serde_json::{Value, json};
use tempfile::TempDir;

/// The methods the app of a span serves.
#[cfg(unix)]
const SERVED: &[&str] = &["window.list", "perf.start", "perf.stop"];

/// One record line: `scenario`'s report on run `run` of the Linux leg, its 90th percentile `p90`.
fn record(run: u64, scenario: &str, p90: f64) -> Value {
    json!({
        "run": run,
        "platform": "linux-x11",
        "commit": "0123abc",
        "scenario": scenario,
        "report": {
            "frames": 120,
            "frame_time": { "p50": p90 / 2.0, "p90": p90, "p95": p90, "p99": p90 * 1.5, "max": p90 * 2.0 }
        }
    })
}

/// Writes `records` as `dir/<name>/frame-times.jsonl`, one run's artifact.
fn write_run(dir: &Path, name: &str, records: &[Value]) {
    let run = dir.join(name);
    fs::create_dir_all(&run).expect("run directory");
    let lines: Vec<String> = records.iter().map(Value::to_string).collect();
    fs::write(run.join("frame-times.jsonl"), lines.join("\n")).expect("records file");
}

#[test]
fn a_scenario_slower_than_its_history_warns_and_the_command_succeeds() {
    let dir = TempDir::new().expect("temp dir");
    let history = dir.path().join("history");
    for run in 1..=20_u32 {
        let p90 = f64::from(run);
        write_run(
            &history,
            &format!("run-{run}"),
            &[
                record(u64::from(run), "app_scroll_notes", p90),
                record(u64::from(run), "app_start", 30.0),
            ],
        );
    }
    // A file that is not records is left out with its reason; the twenty runs still count.
    write_run(&history, "broken", &[json!({ "not": "a record" })]);
    let tonight = dir.path().join("tonight.jsonl");
    let mut no_frames = record(21, "app_toggle_compact", 0.0);
    no_frames["report"]["frames"] = json!(0);
    // The slower scenario comes after one within its limit: every record is judged, not only
    // the records before the first that is within.
    let lines = [
        record(21, "app_start", 29.0).to_string(),
        record(21, "app_scroll_notes", 19.5).to_string(),
        record(21, "app_open_note", 8.0).to_string(),
        no_frames.to_string(),
        // A name that would break the table, or start a workflow command on a line of its own.
        record(21, "app|\n::error::x", 8.0).to_string(),
    ];
    fs::write(&tonight, lines.join("\n")).expect("tonight's records");
    let summary = dir.path().join("summary.md");

    let output = cargo_bin_cmd!("flui")
        .args(["perf", "trend", "--github", "--history"])
        .arg(&history)
        .arg("--summary")
        .arg(&summary)
        .arg(&tonight)
        .output()
        .expect("flui runs");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stdout}\n{stderr}");
    // The nearest-rank 95th percentile of 1..=20 is the 19th value, 19.
    assert!(
        stdout.contains(
            "::warning title=Frame time on linux-x11::app_scroll_notes: the 90th-percentile frame \
             time, 19.50 ms, is over 19.00 ms, the 95th percentile of its last 20 runs"
        ),
        "{stdout}"
    );
    assert_eq!(
        stdout.matches("::warning").count(),
        1,
        "only the slower scenario warns: {stdout}"
    );
    assert!(
        stdout.contains(
            "| linux-x11 | app_start | 120 | 14.50 | 29.00 | 43.50 | 30.00 | within, over 20 runs |"
        ),
        "{stdout}"
    );
    assert!(
        stdout.contains("| app_open_note | 120 |")
            && stdout.contains("recorded; 0 of the 20 runs a limit needs"),
        "a scenario with no history is recorded: {stdout}"
    );
    assert!(
        stdout.contains("| linux-x11 | app\\| ::error::x | 120 |")
            && !stdout.lines().any(|line| line.starts_with("::error")),
        "a cell's `|` and line break are escaped: {stdout}"
    );
    assert!(
        stdout.starts_with(
            "| Platform | Scenario | Frames | p50 ms | p90 ms | p99 ms | Limit ms | Verdict |\n\
             |---|---|---:|---:|---:|---:|---:|---|\n"
        ),
        "{stdout}"
    );
    assert!(
        stdout.contains(
            "| linux-x11 | app_toggle_compact | 0 | 0.00 | 0.00 | 0.00 | - | no frame presented |"
        ),
        "{stdout}"
    );
    assert!(
        stderr.contains("broken") && stderr.contains("left out"),
        "the unreadable history file is named: {stderr}"
    );
    let appended = fs::read_to_string(&summary).expect("the summary was written");
    assert!(
        appended.contains("| linux-x11 | app_scroll_notes | 120 | 9.75 | 19.50 | 29.25 | 19.00 | **slower**, over 20 runs |"),
        "{appended}"
    );
}

/// The largest records file `flui perf trend` reads, in bytes.
const MAX_FILE_BYTES: usize = 1 << 20;

/// `flui perf trend` over `tonight` with an empty history, its summary appended to `summary`.
fn trend(dir: &Path, tonight: &Path, summary: &Path) -> std::process::Output {
    cargo_bin_cmd!("flui")
        .args(["perf", "trend", "--history"])
        .arg(dir.join("no-history"))
        .arg("--summary")
        .arg(summary)
        .arg(tonight)
        .output()
        .expect("flui runs")
}

#[test]
fn tonight_records_that_cannot_be_read_fail_the_command() {
    let dir = TempDir::new().expect("temp dir");
    let summary = dir.path().join("summary.md");
    let line = format!("{}\n", record(1, "app_start", 5.0));
    // A file of exactly the limit is read; one byte more is refused before it is decoded.
    let mut at_limit = line.clone().into_bytes();
    at_limit.resize(MAX_FILE_BYTES, b'\n');
    let mut over_limit = at_limit.clone();
    over_limit.push(b'\n');
    let mut not_utf8 = line.into_bytes();
    not_utf8.extend_from_slice(&[0xff, b'\n']);
    // A directory opens on Unix and fails at its read.
    fs::create_dir(dir.path().join("a directory.jsonl")).expect("directory");
    let cases: [(&str, Option<Vec<u8>>, &str); 5] = [
        ("not a record", Some(b"{\"run\": 1}\n".to_vec()), "line 1"),
        ("missing", None, "missing.jsonl"),
        ("too large", Some(over_limit), "over the 1048576 bytes"),
        ("not UTF-8", Some(not_utf8), "UTF-8"),
        ("a directory", None, "a directory.jsonl"),
    ];
    for (case, content, said) in cases {
        let tonight = dir.path().join(format!("{case}.jsonl"));
        if let Some(content) = content {
            fs::write(&tonight, content).expect("tonight's records");
        }
        let output = trend(dir.path(), &tonight, &summary);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{case}: {stderr}");
        assert!(
            stderr.contains("cannot read tonight's records")
                && stderr.contains(said)
                && !stderr.contains("panicked"),
            "{case}: {stderr}"
        );
    }

    let tonight = dir.path().join("at-limit.jsonl");
    fs::write(&tonight, at_limit).expect("tonight's records");
    let output = trend(dir.path(), &tonight, &summary);
    assert!(
        output.status.success()
            && String::from_utf8_lossy(&output.stdout).contains("| app_start |"),
        "a file of exactly the limit is read: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    // A summary that cannot be written fails the command with the reason, after the table.
    let output = trend(dir.path(), &tonight, &dir.path().join("missing/summary.md"));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success() && !stderr.contains("panicked"),
        "{stderr}"
    );
}

/// The history is the `*.jsonl` files of a run's directory, at most 64: a file deeper than a run's
/// directory or of another kind is not read, and files past the bound are named.
#[test]
fn the_history_reads_each_runs_records_files_and_no_others() {
    let dir = TempDir::new().expect("temp dir");
    let history = dir.path().join("history");
    for run in 1..=20_u64 {
        write_run(
            &history,
            &format!("run-{run}"),
            &[record(run, "app_start", 5.0)],
        );
    }
    // Either one read would make the earlier runs 21.
    write_run(
        &history.join("run-21"),
        "nested",
        &[record(21, "app_start", 100.0)],
    );
    fs::create_dir_all(history.join("run-22")).expect("run directory");
    fs::write(
        history.join("run-22/notes.txt"),
        record(22, "app_start", 100.0).to_string(),
    )
    .expect("notes");
    let tonight = dir.path().join("tonight.jsonl");
    fs::write(&tonight, record(30, "app_start", 6.0).to_string()).expect("tonight's records");
    let output = cargo_bin_cmd!("flui")
        .args(["perf", "trend", "--history"])
        .arg(&history)
        .arg(&tonight)
        .output()
        .expect("flui runs");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}");
    assert!(
        stdout.contains("| 5.00 | **slower**, over 20 runs |"),
        "{stdout}"
    );
    assert!(
        !stdout.contains("::warning"),
        "no workflow command without --github: {stdout}"
    );

    for run in 23..=67_u64 {
        write_run(
            &history,
            &format!("run-{run}"),
            &[record(run, "app_start", 5.0)],
        );
    }
    let output = cargo_bin_cmd!("flui")
        .args(["perf", "trend", "--history"])
        .arg(&history)
        .arg(&tonight)
        .output()
        .expect("flui runs");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    // 65 records files: the 65th is named and left out.
    assert_eq!(
        stderr.matches("past the first 64 files").count(),
        1,
        "{stderr}"
    );

    // A history that exists but cannot be listed is named, not taken for an empty one.
    let output = cargo_bin_cmd!("flui")
        .args(["perf", "trend", "--history"])
        .arg(&tonight)
        .arg(&tonight)
        .output()
        .expect("flui runs");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(
        stderr.contains(&format!("history file {} left out", tonight.display())),
        "{stderr}"
    );
}

/// `flui perf record` against a stand-in agent: it connects as an observer, measures the app's
/// only window from its start until its input ends, and appends the span's report as a record
/// that `flui perf trend` reads.
#[cfg(unix)]
#[test]
fn a_recorded_span_is_a_records_line_the_trend_reads() {
    use std::os::unix::net::UnixListener;
    use std::process::{Command, Stdio};

    use super::peer::{Peer, TOKEN};

    let dir = TempDir::new().expect("temp dir");
    let listener = UnixListener::bind(dir.path().join("agent.sock")).expect("bind");
    let records = dir.path().join("frame-times.jsonl");
    let mut child = Command::new(env!("CARGO_BIN_EXE_flui"))
        .current_dir(dir.path())
        .env("FLUI_AGENT_ENDPOINT", dir.path().join("agent.sock"))
        .env("FLUI_AGENT_TOKEN", TOKEN)
        .args([
            "perf",
            "record",
            "--scenario",
            "app_scroll_notes",
            "--run",
            "4",
        ])
        .args(["--platform", "linux-x11", "--commit", "c0ffee"])
        .arg(&records)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn flui perf record");
    let mut peer = Peer::serving(&listener, SERVED);
    assert!(peer.hello.contains("\"observer\""), "{}", peer.hello);
    // The app has just started: its window is there at the second look.
    for windows in [
        json!({ "windows": [], "starting": true }),
        json!({ "windows": ["w1"] }),
    ] {
        let (id, method, _) = peer.request();
        assert_eq!(method, "window.list");
        peer.answer(&id, &windows);
    }
    let (id, method, params) = peer.request();
    assert_eq!(
        (method.as_str(), &params),
        ("perf.start", &json!({ "window": "w1", "views": 0 })),
        "a trend judges frames: no build is timed"
    );
    peer.answer(&id, &json!({}));
    // The steps are done: a line stops the span, whatever its bytes.
    {
        use std::io::Write as _;
        let mut stdin = child.stdin.take().expect("BUG: stdin is piped");
        stdin
            .write_all(&[0xff, b'\n'])
            .expect("write the stop line");
    }
    let (id, method, params) = peer.request();
    assert_eq!(
        (method.as_str(), params),
        ("perf.stop", json!({ "window": "w1" }))
    );
    let report = json!({
        "frames": 90,
        "frame_time": { "p50": 4.0, "p90": 7.5, "p95": 8.0, "p99": 11.0, "max": 16.0 },
        "refresh_period_ms": 16.67,
        "dropped": 0,
        "janky": 0,
        "track_ticks": { "shown": 640, "passed_over": 3 }
    });
    peer.answer(&id, &report);
    let output = child.wait_with_output().expect("flui perf record ends");
    let said = String::from_utf8_lossy(&output.stdout).into_owned()
        + &String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{said}");
    assert!(
        said.contains("7.50 ms, 640 more drawn from motion tracks alone (3 passed over),"),
        "{said}"
    );
    let text = fs::read_to_string(&records).expect("the records file");
    let lines: Vec<&str> = text.lines().collect();
    assert!(text.ends_with('\n'), "a record is a whole line: {text:?}");
    assert_eq!(lines.len(), 1, "{text}");
    let record: Value = serde_json::from_str(lines[0]).expect("a record");
    assert_eq!(
        (
            &record["run"],
            &record["platform"],
            &record["commit"],
            &record["scenario"]
        ),
        (
            &json!(4),
            &json!("linux-x11"),
            &json!("c0ffee"),
            &json!("app_scroll_notes")
        )
    );
    assert_eq!(
        record["report"], report,
        "the report is the app's, unchanged"
    );

    let output = cargo_bin_cmd!("flui")
        .args(["perf", "trend", "--history"])
        .arg(dir.path().join("no-history"))
        .arg(&records)
        .output()
        .expect("flui runs");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}");
    assert!(
        stdout.contains(
            "| linux-x11 | app_scroll_notes | 90 | 4.00 | 7.50 | 11.00 | - | recorded; 0 of the 20 runs a limit needs |"
        ),
        "{stdout}"
    );
}

/// `flui perf views` against a stand-in agent, asked for `args` beside: it measures the window it
/// was given until its input ends, with as many views as it was told to name, and gives its output
/// for the `views` the app reports.
#[cfg(unix)]
fn perf_views(args: &[&str], asked: u32, views: &Value) -> std::process::Output {
    use std::os::unix::net::UnixListener;
    use std::process::{Command, Stdio};

    use super::peer::{Peer, TOKEN};

    let dir = TempDir::new().expect("temp dir");
    let listener = UnixListener::bind(dir.path().join("agent.sock")).expect("bind");
    let mut child = Command::new(env!("CARGO_BIN_EXE_flui"))
        .current_dir(dir.path())
        .env("FLUI_AGENT_ENDPOINT", dir.path().join("agent.sock"))
        .env("FLUI_AGENT_TOKEN", TOKEN)
        .args(["perf", "views", "--window", "w2@0001"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn flui perf views");
    let mut peer = Peer::serving(&listener, SERVED);
    assert!(peer.hello.contains("\"observer\""), "{}", peer.hello);
    let (id, method, params) = peer.request();
    assert_eq!(
        (method.as_str(), params),
        ("perf.start", json!({ "window": "w2", "views": asked }))
    );
    peer.answer(&id, &json!({}));
    // The script is done: its pipe closes.
    drop(child.stdin.take());
    let (id, method, params) = peer.request();
    assert_eq!(
        (method.as_str(), params),
        ("perf.stop", json!({ "window": "w2" }))
    );
    peer.answer(
        &id,
        &json!({
            "frames": 12,
            "frame_time": { "p50": 4.0, "p90": 7.5, "p95": 8.0, "p99": 11.0, "max": 16.0 },
            "refresh_period_ms": 16.67,
            "dropped": 0,
            "janky": 0,
            "views": views,
        }),
    );
    let output = child.wait_with_output().expect("flui perf views ends");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

/// The views an app reports are a table, or one event with `--json`; an app that built none is said
/// to have built none.
#[cfg(unix)]
#[test]
fn the_views_that_built_are_printed() {
    let views = json!([{
        "view": "Row", "type_name": "todo::Row", "builds": 40, "skips": 3, "ms": 1.5,
        "causes": [{ "cause": "parent_update", "builds": 40 }], "uncompared": "on_open",
    }]);
    let output = perf_views(&[], 20, &views);
    let table = String::from_utf8_lossy(&output.stdout);
    let row: Vec<&str> = table
        .lines()
        .find(|line| line.starts_with("Row"))
        .unwrap_or_else(|| panic!("no row: {table}"))
        .split_whitespace()
        .collect();
    assert_eq!(
        row,
        ["Row", "40", "3", "1.50", "parent_update", "40", "on_open"]
    );

    let output = perf_views(&["--top", "3"], 3, &json!([]));
    let said = [output.stdout, output.stderr].concat();
    let said = String::from_utf8_lossy(&said);
    assert!(said.contains("No view built"), "{said}");
    assert!(said.contains("12 frames"), "{said}");

    let output = perf_views(&["--json"], 20, &views);
    let events = String::from_utf8_lossy(&output.stdout);
    let event = events
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|event| event.to_string().contains("perf.views"))
        .unwrap_or_else(|| panic!("no event: {events}"));
    let said = event.to_string();
    assert!(
        said.contains("\"todo::Row\"") && said.contains("\"frames\":12"),
        "{said}"
    );
    assert!(!events.contains("Builds"), "no table: {events}");
}

/// `flui perf record` in `dir` against the stand-in agent there, appending to `records`.
#[cfg(unix)]
fn record_command(dir: &Path, records: &Path) -> std::process::Command {
    use std::process::Stdio;

    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_flui"));
    command
        .current_dir(dir)
        .env("FLUI_AGENT_ENDPOINT", dir.join("agent.sock"))
        .env("FLUI_AGENT_TOKEN", super::peer::TOKEN)
        .args(["perf", "record", "--scenario", "app_start"])
        .arg(records)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

/// The app refusing, or answering what is not an answer, at each request the recorder sends:
/// the command fails with the app's reason and appends nothing.
#[cfg(unix)]
#[test]
fn a_refusal_at_each_request_fails_the_recorder_with_its_reason() {
    use std::os::unix::net::UnixListener;

    use super::peer::Peer;

    let report = json!({
        "frames": 90,
        "frame_time": { "p50": 4.0, "p90": 7.5, "p95": 8.0, "p99": 11.0, "max": 16.0 }
    });
    // The request that fails, the app's answer (a refusal's message, or a result), what the
    // command says.
    let cases: [(&str, Result<Value, &str>, &str); 6] = [
        (
            "window.list",
            Ok(json!({ "windows": [] })),
            "the app shows no window",
        ),
        (
            "window.list",
            Err("no window yet"),
            "the app did not list its windows: busy: no window yet",
        ),
        (
            "window.list",
            Ok(json!({ "nope": 1 })),
            "did not list its windows: protocol: the answer to `window.list` does not read as its output",
        ),
        (
            "perf.start",
            Err("a span is running"),
            "the app did not start the span: busy: a span is running",
        ),
        (
            "perf.stop",
            Err("no span"),
            "the app did not stop the span: busy: no span",
        ),
        (
            "perf.stop",
            Ok(json!({ "frames": "many" })),
            "did not stop the span: protocol: the answer to `perf.stop` does not read as its output",
        ),
    ];
    for (failing, answer, said) in cases {
        let dir = TempDir::new().expect("temp dir");
        let listener = UnixListener::bind(dir.path().join("agent.sock")).expect("bind");
        let records = dir.path().join("frame-times.jsonl");
        let mut child = record_command(dir.path(), &records)
            .spawn()
            .expect("spawn flui perf record");
        let mut peer = Peer::serving(&listener, SERVED);
        for (method, normal) in [
            ("window.list", json!({ "windows": ["w1"] })),
            ("perf.start", json!({})),
            ("perf.stop", report.clone()),
        ] {
            if method == "perf.stop" {
                drop(child.stdin.take());
            }
            let (id, asked, _) = peer.request();
            assert_eq!(asked, method);
            if method == failing {
                match &answer {
                    Ok(result) => peer.answer(&id, result),
                    Err(message) => peer.refuse(&id, message),
                }
                break;
            }
            peer.answer(&id, &normal);
        }
        let output = child.wait_with_output().expect("flui perf record ends");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{failing}: {stderr}");
        assert!(
            stderr.contains(said) && !stderr.contains("panicked"),
            "{failing}: {stderr}"
        );
        assert!(!records.exists(), "{failing}: nothing is appended");
    }
}

/// A window that closed is named as the person did, with its run.
#[cfg(unix)]
#[test]
fn a_refused_span_names_its_window_with_the_run() {
    use std::os::unix::net::UnixListener;

    use super::peer::Peer;

    let dir = TempDir::new().expect("temp dir");
    let listener = UnixListener::bind(dir.path().join("agent.sock")).expect("bind");
    let child = record_command(dir.path(), &dir.path().join("frame-times.jsonl"))
        .args(["--window", "w9@0001"])
        .spawn()
        .expect("spawn flui perf record");
    let mut peer = Peer::serving(&listener, SERVED);
    let (id, _, params) = peer.request();
    assert_eq!(params["window"], "w9");
    let closed = json!({
        "code": "unknown_handle", "message": "it closed", "retry": "never",
        "kind": "window", "handle": "w9",
    });
    peer.refuse_with(&id, &closed);
    let output = child.wait_with_output().expect("the command ends");
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("w9@0001"), "{said}");
}

/// What the recorder refuses before it measures, or cannot keep after: a window handle that does
/// not parse, no app to connect to, a records file that cannot be written.
#[cfg(unix)]
#[test]
fn the_recorder_refuses_what_it_cannot_measure_or_keep() {
    use std::os::unix::net::UnixListener;

    use super::peer::Peer;

    let dir = TempDir::new().expect("temp dir");
    let records = dir.path().join("frame-times.jsonl");
    let output = record_command(dir.path(), &records)
        .args(["--window", "seven"])
        .output()
        .expect("flui runs");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success()
            && stderr.contains("`seven` is not a window handle")
            && !stderr.contains("panicked"),
        "{stderr}"
    );

    let output = record_command(dir.path(), &records)
        .env_remove("FLUI_AGENT_ENDPOINT")
        .env_remove("FLUI_AGENT_TOKEN")
        .output()
        .expect("flui runs");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success() && !stderr.contains("panicked"),
        "no session: {stderr}"
    );

    let listener = UnixListener::bind(dir.path().join("agent.sock")).expect("bind");
    let unwritable = dir.path().join("missing/frame-times.jsonl");
    let mut child = record_command(dir.path(), &unwritable)
        .args(["--window", "w1@0001"])
        .spawn()
        .expect("spawn flui perf record");
    let mut peer = Peer::serving(&listener, SERVED);
    let (id, method, _) = peer.request();
    assert_eq!(method, "perf.start");
    peer.answer(&id, &json!({}));
    drop(child.stdin.take());
    let (id, _, _) = peer.request();
    peer.answer(
        &id,
        &json!({
            "frames": 90,
            "frame_time": { "p50": 4.0, "p90": 7.5, "p95": 8.0, "p99": 11.0, "max": 16.0 }
        }),
    );
    let output = child.wait_with_output().expect("flui perf record ends");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success()
            && stderr.contains("could not write")
            && !stderr.contains("panicked"),
        "{stderr}"
    );
}
