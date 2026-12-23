//! `flui perf`: frame times of a running app, and their trend across runs (ADR-0396 §4).
//!
//! `flui perf record` appends one scenario's frame times to a records file (see [`record`]).
//! `flui perf trend` judges tonight's records file against a directory of earlier ones, one per
//! run, as a workflow downloads them: it prints a Markdown table of every record with its
//! verdict, appends it to `--summary` when given, and warns for each scenario slower than its
//! limit, as a workflow command with `--github`. A frame time never fails the command: it fails
//! only when tonight's file cannot be read or its output (the terminal, the summary) cannot be
//! written.

mod record;
mod span;
mod trend;
mod views;

pub(crate) use record::{RecordArgs, execute_record};
pub(crate) use span::SpanTarget;
pub(crate) use views::{ViewsArgs, execute_views};

use std::fmt::Write as _;
use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

use crate::error::{CliError, CliResult};
use crate::ui;
use trend::{FrameTimes, HISTORY_RUNS, MIN_HISTORY_RUNS, Verdict, judge};

/// The largest records file read: a run records a few scenarios on a few platforms, a few
/// kilobytes; anything near this is not a records file.
const MAX_FILE_BYTES: u64 = 1 << 20;

/// The most history files read: a run's artifact holds one file, and the history is thirty runs.
const MAX_HISTORY_FILES: usize = 64;

/// What `flui perf trend` was asked for.
#[derive(Debug)]
pub(crate) struct TrendArgs {
    /// Tonight's records.
    pub(crate) tonight: PathBuf,
    /// The directory of earlier runs' records files, searched two levels deep.
    pub(crate) history: PathBuf,
    /// A file the table is appended to (a workflow's `GITHUB_STEP_SUMMARY`).
    pub(crate) summary: Option<PathBuf>,
    /// Print each warning as a GitHub workflow command too.
    pub(crate) github: bool,
}

/// Judges each of tonight's records and reports the verdicts.
///
/// # Errors
///
/// Tonight's file is missing, too large or not records; the table, a warning or the summary
/// cannot be written.
pub(crate) fn execute_trend(args: TrendArgs) -> CliResult<()> {
    let tonight = read_records(&args.tonight).map_err(|reason| {
        CliError::Usage(format!(
            "cannot read tonight's records {}: {reason}",
            args.tonight.display()
        ))
    })?;
    let (history, skipped) = read_history(&args.history);
    for (path, reason) in &skipped {
        ui::warning(format!(
            "history file {} left out: {reason}",
            path.display()
        ))?;
    }
    let judged: Vec<(&FrameTimes, Verdict)> = tonight
        .iter()
        .map(|record| (record, judge(record, &history)))
        .collect();
    let table = table(&judged);
    std::io::stdout().write_all(table.as_bytes())?;
    if let Some(summary) = &args.summary {
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(summary)?
            .write_all(table.as_bytes())?;
    }
    for (record, verdict) in &judged {
        let Verdict::Slower { limit_ms, runs } = *verdict else {
            continue;
        };
        let message = format!(
            "{}: the 90th-percentile frame time, {:.2} ms, is over {limit_ms:.2} ms, the 95th \
             percentile of its last {runs} runs",
            record.scenario, record.report.frame_time.p90
        );
        ui::warning(format!("{} on {}", message, record.platform))?;
        if args.github {
            writeln!(
                std::io::stdout(),
                "::warning title=Frame time on {}::{}",
                workflow_property(&record.platform),
                workflow_data(&message)
            )?;
        }
    }
    Ok(())
}

/// The records of one file, one per line; a blank line is skipped.
fn read_records(path: &Path) -> Result<Vec<FrameTimes>, String> {
    // The read itself is bounded, so a file that grows after it is opened, or a pipe, stops at
    // the limit too.
    let file = fs::File::open(path).map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(format!(
            "over the {MAX_FILE_BYTES} bytes a records file may have"
        ));
    }
    let text = String::from_utf8(bytes).map_err(|error| error.to_string())?;
    text.lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .map(|(index, line)| {
            serde_json::from_str::<FrameTimes>(line)
                .map_err(|error| format!("line {}: {error}", index + 1))
        })
        .collect()
}

/// Every `*.jsonl` file in `dir` and its subdirectories, each one run's records. A file that
/// cannot be read is left out whole, with its reason, and the others still count: a run's
/// records are judged together or not at all. A missing history directory is an empty history;
/// a directory or entry that cannot be listed is left out with its reason.
fn read_history(dir: &Path) -> (Vec<FrameTimes>, Vec<(PathBuf, String)>) {
    let mut files = Vec::new();
    let mut skipped = Vec::new();
    let mut dirs = vec![(dir.to_path_buf(), 0_u8)];
    while let Some((dir, depth)) = dirs.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if depth == 0 && error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                skipped.push((dir, error.to_string()));
                continue;
            }
        };
        for entry in entries {
            let path = match entry {
                Ok(entry) => entry.path(),
                Err(error) => {
                    skipped.push((dir.clone(), error.to_string()));
                    continue;
                }
            };
            if path.is_dir() {
                if depth < 1 {
                    dirs.push((path, depth + 1));
                }
            } else if path
                .extension()
                .is_some_and(|extension| extension == "jsonl")
            {
                if files.len() == MAX_HISTORY_FILES {
                    skipped.push((path, format!("past the first {MAX_HISTORY_FILES} files")));
                } else {
                    files.push(path);
                }
            }
        }
    }
    files.sort();
    let mut history = Vec::new();
    for path in files {
        match read_records(&path) {
            Ok(records) => history.extend(records),
            Err(reason) => skipped.push((path, reason)),
        }
    }
    (history, skipped)
}

/// The Markdown table of tonight's records and their verdicts.
fn table(judged: &[(&FrameTimes, Verdict)]) -> String {
    let mut table = String::from(
        "| Platform | Scenario | Frames | p50 ms | p90 ms | p99 ms | Limit ms | Verdict |\n\
         |---|---|---:|---:|---:|---:|---:|---|\n",
    );
    for (record, verdict) in judged {
        let times = record.report.frame_time;
        let (limit, said) = match *verdict {
            Verdict::NoFrames => (String::from("-"), String::from("no frame presented")),
            Verdict::Recorded { runs } => (
                String::from("-"),
                format!("recorded; {runs} of the {MIN_HISTORY_RUNS} runs a limit needs"),
            ),
            Verdict::Within { limit_ms, runs } => (
                format!("{limit_ms:.2}"),
                format!("within, over {runs} runs"),
            ),
            Verdict::Slower { limit_ms, runs } => (
                format!("{limit_ms:.2}"),
                format!("**slower**, over {runs} runs"),
            ),
        };
        let _ = writeln!(
            table,
            "| {} | {} | {} | {:.2} | {:.2} | {:.2} | {limit} | {said} |",
            table_cell(&record.platform),
            table_cell(&record.scenario),
            record.report.frames,
            times.p50,
            times.p90,
            times.p99
        );
    }
    let _ = writeln!(
        table,
        "\nThe limit is the 95th percentile of the scenario's 90th-percentile frame time over \
         its last {HISTORY_RUNS} earlier runs on the platform (ADR-0396 §4)."
    );
    table
}

/// `text` as the message of a GitHub workflow command: `%`, CR and LF are escaped, so a
/// message cannot end the command or start another.
fn workflow_data(text: &str) -> String {
    text.replace('%', "%25")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

/// `text` as a property of a GitHub workflow command (`title=`): the message's escapes, and
/// `:` and `,`, which end a property.
fn workflow_property(text: &str) -> String {
    workflow_data(text).replace(':', "%3A").replace(',', "%2C")
}

/// `text` as one cell of a Markdown table: a `|` would end the cell and a line break the row,
/// and a line that starts a workflow command would run it.
fn table_cell(text: &str) -> String {
    text.replace('|', "\\|").replace(['\r', '\n'], " ")
}

#[cfg(test)]
mod tests {
    use super::{table_cell, workflow_data, workflow_property};

    #[test]
    fn a_workflow_message_escapes_what_ends_a_command() {
        assert_eq!(workflow_data("50%\r\n::x: a, b"), "50%25%0D%0A::x: a, b");
        assert_eq!(
            workflow_property("50%\r\n::x: a, b"),
            "50%25%0D%0A%3A%3Ax%3A a%2C b"
        );
    }

    #[test]
    fn a_table_cell_escapes_bars_and_line_breaks() {
        assert_eq!(table_cell("a|b\r\nc\rd"), "a\\|b  c d");
    }
}
