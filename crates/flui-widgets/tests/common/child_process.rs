//! Runs table rows in child processes of the current test binary, for rows
//! whose failure mode is a process abort or a deadlock rather than a panic.

use std::io::Read;
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

/// Names the row a child process runs.
const CASE: &str = "FLUI_CHILD_CASE";

/// The exit code a child reports after its row passed. It differs from the
/// harness's own success code, so a filter that selects no test cannot pass.
const PASSED: i32 = 86;

/// How long a row may run before it counts as deadlocked.
const LIMIT: Duration = Duration::from_secs(10);

/// The row this process runs, when it is a child.
pub(crate) fn selected_case() -> Option<String> {
    std::env::var(CASE).ok()
}

/// Reports the selected row as passed and ends the child process.
pub(crate) fn pass() -> ! {
    std::process::exit(PASSED)
}

/// Runs `cases` as rows of `test` (its exact path inside this binary), each in
/// its own child process, then panics once naming every row that failed,
/// aborted or ran past the time limit. When it is called from a row of a contract
/// table (`cases::run_cases`), each child runs that row alone.
pub(crate) fn run_rows(test: &str, cases: &[&str]) {
    let mut failures = Vec::new();
    for case in cases {
        let (status, output) = run_child(test, case);
        if status.code() != Some(PASSED) {
            failures.push(format!("{case}: {status}\n{output}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn run_child(test: &str, case: &str) -> (ExitStatus, String) {
    let mut command = Command::new(std::env::current_exe().expect("test executable"));
    command
        .args(["--exact", test, "--nocapture"])
        .env(CASE, case)
        .env("RUST_BACKTRACE", "0")
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    // A row of a contract table names itself, so the child runs it alone.
    if let Some(row) = crate::common::cases::current_row() {
        command.env(crate::common::cases::CHILD_ROW, row);
    }
    let mut child = command.spawn().expect("child test process");
    let mut stderr = child.stderr.take().expect("child stderr");
    // Drained on its own thread so a full pipe cannot stall the child.
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        stderr.read_to_string(&mut text).expect("child stderr");
        text
    });
    let started = Instant::now();
    let mut stalled = false;
    while child.try_wait().expect("child status").is_none() {
        if started.elapsed() > LIMIT {
            child.kill().expect("kill stalled child");
            stalled = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let status = child.wait().expect("child exit");
    let mut output = reader.join().expect("stderr reader");
    if stalled {
        output.insert_str(0, &format!("killed after {LIMIT:?} without exiting\n"));
    }
    (status, output)
}
