//! `flui perf trend`, end to end over records files on disk: what it prints, warns and appends
//! for tonight's records against a history directory laid out as a workflow downloads it.

use std::fs;
use std::path::Path;

use assert_cmd::cargo::cargo_bin_cmd;
use serde_json::{Value, json};
use tempfile::TempDir;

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
    let lines = [
        record(21, "app_scroll_notes", 19.5).to_string(),
        record(21, "app_start", 29.0).to_string(),
        record(21, "app_open_note", 8.0).to_string(),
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
        stderr.contains("broken") && stderr.contains("left out"),
        "the unreadable history file is named: {stderr}"
    );
    let appended = fs::read_to_string(&summary).expect("the summary was written");
    assert!(
        appended.contains("| linux-x11 | app_scroll_notes | 120 | 9.75 | 19.50 | 29.25 | 19.00 | **slower**, over 20 runs |"),
        "{appended}"
    );
}

#[test]
fn tonight_records_that_cannot_be_read_fail_the_command() {
    let dir = TempDir::new().expect("temp dir");
    let tonight = dir.path().join("tonight.jsonl");
    fs::write(&tonight, "{\"run\": 1}\n").expect("tonight's records");
    let output = cargo_bin_cmd!("flui")
        .args(["perf", "trend", "--history"])
        .arg(dir.path().join("no-history"))
        .arg(&tonight)
        .output()
        .expect("flui runs");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("cannot read tonight's records") && stderr.contains("line 1"),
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

    use super::cli_record::{Peer, TOKEN};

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
    let mut peer = Peer::accept(&listener);
    assert!(peer.hello.contains("\"observer\""), "{}", peer.hello);
    let (id, method, _) = peer.request();
    assert_eq!(method, "windows.list");
    peer.answer(&id, &json!({ "windows": ["w1"] }));
    let (id, method, params) = peer.request();
    assert_eq!(
        (method.as_str(), &params["window"]),
        ("perf.start", &json!("w1"))
    );
    peer.answer(&id, &json!({}));
    // The steps are done: the end of input stops the span.
    drop(child.stdin.take());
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
        "janky": 0
    });
    peer.answer(&id, &report);
    let output = child.wait_with_output().expect("flui perf record ends");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = fs::read_to_string(&records).expect("the records file");
    let lines: Vec<&str> = text.lines().collect();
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
