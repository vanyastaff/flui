//! `flui perf record`: one scenario's frame times on a running app, as a records line.
//!
//! The report of a [`span`](super::span) goes to the records file as one [`FrameTimes`] line,
//! appended, which `flui perf trend` reads. The span times no view's builds: a trend judges
//! frames, and the line stays small.

use std::fs::OpenOptions;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use super::span::{SpanTarget, measure};
use super::trend::FrameTimes;
use crate::error::{CliError, CliResult};
use crate::ui;

/// What `flui perf record` was asked for.
#[derive(Debug)]
pub(crate) struct RecordArgs {
    /// The records file the line is appended to.
    pub(crate) output: PathBuf,
    /// The scenario, named as its perf baseline file is.
    pub(crate) scenario: String,
    /// The window measured.
    pub(crate) target: SpanTarget,
    /// The run's number, which orders the history.
    pub(crate) run: u64,
    /// Where it runs.
    pub(crate) platform: String,
    /// The commit the app was built from.
    pub(crate) commit: String,
}

/// Measures from now until standard input gives a line or ends, and appends the record.
///
/// # Errors
///
/// The window handle does not parse or is of another run of the app; the app cannot be reached or
/// refuses the span; the
/// records file cannot be written.
pub(crate) fn execute_record(args: RecordArgs) -> CliResult<()> {
    let report = measure(&args.target, &args.scenario, 0)?;
    let frames = report.frames;
    let p90 = report.frame_time.p90;
    let ticks = report.track_ticks.map_or_else(String::new, |ticks| {
        format!(
            ", {} more drawn from motion tracks alone ({} passed over)",
            ticks.shown, ticks.passed_over
        )
    });
    let record = FrameTimes {
        run: args.run,
        platform: args.platform,
        commit: args.commit,
        scenario: args.scenario,
        report,
    };
    let mut line = serde_json::to_string(&record).expect("BUG: a record serializes");
    line.push('\n');
    append_line(&args.output, &line).map_err(|error| {
        CliError::context(error, format!("could not write {}", args.output.display()))
    })?;
    ui::success(format!(
        "{} frames, 90th percentile {p90:.2} ms{ticks}, appended to {}",
        frames,
        args.output.display()
    ))?;
    Ok(())
}

/// Append `line` to the records file at `path`. A write that fails part way is cut back to
/// the file's length before it, so the next record does not join a partial line, which the
/// trend would refuse along with the whole file. One recorder writes a file at a time.
fn append_line(path: &Path, line: &str) -> io::Result<()> {
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    let before = file.metadata()?.len();
    file.write_all(line.as_bytes()).inspect_err(|_| {
        // The write's own error is the one to report; a failed cut leaves the partial line.
        let _: io::Result<()> = file.set_len(before);
    })
}
