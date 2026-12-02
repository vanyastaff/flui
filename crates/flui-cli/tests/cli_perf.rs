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
    for run in 1..=12_u32 {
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
    // A file that is not records is left out with its reason; the twelve runs still count.
    write_run(&history, "broken", &[json!({ "not": "a record" })]);
    let tonight = dir.path().join("tonight.jsonl");
    let lines = [
        record(13, "app_scroll_notes", 12.5).to_string(),
        record(13, "app_start", 29.0).to_string(),
        record(13, "app_open_note", 8.0).to_string(),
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
    // The nearest-rank 95th percentile of 1..=12 is the 12th value, 12.
    assert!(
        stdout.contains(
            "::warning title=Frame time on linux-x11::app_scroll_notes: the 90th-percentile frame \
             time, 12.50 ms, is over 12.00 ms, the 95th percentile of its last 12 runs"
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
            "| linux-x11 | app_start | 120 | 14.50 | 29.00 | 43.50 | 30.00 | within, over 12 runs |"
        ),
        "{stdout}"
    );
    assert!(
        stdout.contains("| app_open_note | 120 |")
            && stdout.contains("recorded; 0 of the 10 runs a limit needs"),
        "a scenario with no history is recorded: {stdout}"
    );
    assert!(
        stderr.contains("broken") && stderr.contains("left out"),
        "the unreadable history file is named: {stderr}"
    );
    let appended = fs::read_to_string(&summary).expect("the summary was written");
    assert!(
        appended.contains("| linux-x11 | app_scroll_notes | 120 | 6.25 | 12.50 | 18.75 | 12.00 | **slower**, over 12 runs |"),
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
