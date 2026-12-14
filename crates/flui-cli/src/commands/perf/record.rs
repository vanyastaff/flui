//! `flui perf record`: one scenario's frame times on a running app, as a records line.
//!
//! The command connects as an observer, so it measures beside a `flui mcp` that drives the app,
//! and starts a `perf.start` span on the window. It stops the span when its standard input
//! gives a line or ends: a person presses Enter, a script closes the pipe once its steps are
//! done. The span's `perf.stop` report goes to the records file as one [`FrameTimes`] line,
//! appended, which `flui perf trend` reads.

use std::fs::OpenOptions;
use std::io::{self, BufRead, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use flui_protocol::perf::{PerfReport, PerfStartParams};
use flui_protocol::session::{ClientRole, WindowParams};
use flui_protocol::tree::WindowId;
use flui_protocol::window::Windows;

use super::trend::FrameTimes;
use crate::agent::Credentials;
use crate::agent::client::{Connection, Failure};
use crate::error::{CliError, CliResult};
use crate::ui;

/// How long the command waits for the app to accept it: it may still be building.
const CONNECT_WAIT: Duration = Duration::from_secs(10);

/// What `flui perf record` was asked for.
#[derive(Debug)]
pub(crate) struct RecordArgs {
    /// The records file the line is appended to.
    pub(crate) output: PathBuf,
    /// The scenario, named as its perf baseline file is.
    pub(crate) scenario: String,
    /// The window measured, as the protocol spells it (`w3`); the app's only window when absent.
    pub(crate) window: Option<String>,
    /// The run's number, which orders the history.
    pub(crate) run: u64,
    /// Where it runs.
    pub(crate) platform: String,
    /// The commit the app was built from.
    pub(crate) commit: String,
    /// The session file to connect with.
    pub(crate) session: Option<PathBuf>,
}

/// Measures from now until standard input gives a line or ends, and appends the record.
///
/// # Errors
///
/// The window handle does not parse; the app cannot be reached or refuses the span; the
/// records file cannot be written.
pub(crate) fn execute_record(args: RecordArgs) -> CliResult<()> {
    let window = args
        .window
        .as_deref()
        .map(|window| {
            window.parse::<WindowId>().map_err(|_| {
                CliError::Usage(format!(
                    "`{window}` is not a window handle; `flui mcp`'s flui_windows names them (`w3`)"
                ))
            })
        })
        .transpose()?;
    let credentials = Credentials::find(args.session.as_deref()).map_err(CliError::Missing)?;
    let mut connection = Connection::connect(&credentials, ClientRole::Observer, CONNECT_WAIT)
        .map_err(|why| {
            CliError::Missing(format!(
                "{why}. Is the app running? Start it with `flui run --agent`."
            ))
        })?;
    let window = match window {
        Some(window) => window,
        None => only_window(&mut connection)?,
    };
    let start = serde_json::to_value(PerfStartParams::new(window))
        .expect("BUG: the span's parameters serialize");
    connection
        .request("perf.start", start, Duration::ZERO)
        .map_err(|failure| refused("start the span", &failure))?;
    ui::step(format!(
        "Measuring {} on {window}; Enter or the end of input stops",
        args.scenario
    ))?;
    // Any input stops the span, text or not; the bytes before the line's end are dropped as
    // they arrive, so a stream with no line break holds no memory.
    wait_for_a_line(&mut io::stdin().lock())?;
    let stop = serde_json::to_value(WindowParams::new(window))
        .expect("BUG: the window's parameters serialize");
    let answer = connection
        .request("perf.stop", stop, Duration::ZERO)
        .map_err(|failure| refused("stop the span", &failure))?;
    let report = serde_json::from_value::<PerfReport>(answer).map_err(|error| {
        CliError::Missing(format!(
            "the app's perf.stop answer is not a report: {error}"
        ))
    })?;
    let frames = report.frames;
    let p90 = report.frame_time.p90;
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
        "{} frames, 90th percentile {p90:.2} ms, appended to {}",
        frames,
        args.output.display()
    ))?;
    Ok(())
}

/// Read `input` up to its first line break or its end, keeping none of it.
fn wait_for_a_line(input: &mut impl BufRead) -> io::Result<()> {
    loop {
        let buffer = match input.fill_buf() {
            Ok(buffer) => buffer,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if buffer.is_empty() {
            return Ok(());
        }
        if let Some(end) = buffer.iter().position(|&byte| byte == b'\n') {
            input.consume(end + 1);
            return Ok(());
        }
        let read = buffer.len();
        input.consume(read);
    }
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

/// The app's one window; an app with none or several needs `--window`.
fn only_window(connection: &mut Connection) -> CliResult<WindowId> {
    let answer = connection
        .request("window.list", serde_json::json!({}), Duration::ZERO)
        .map_err(|failure| refused("list its windows", &failure))?;
    let list = serde_json::from_value::<Windows>(answer).map_err(|error| {
        CliError::Missing(format!("the app's window list did not parse: {error}"))
    })?;
    match list.windows.as_slice() {
        [window] => Ok(*window),
        windows => Err(CliError::Usage(format!(
            "the app has {} windows; name one with --window",
            windows.len()
        ))),
    }
}

/// The error for a request the app refused or never answered.
fn refused(what: &str, failure: &Failure) -> CliError {
    let why = match failure {
        Failure::Wire(error) => error
            .get("message")
            .and_then(serde_json::Value::as_str)
            .map_or_else(|| error.to_string(), str::to_owned),
        Failure::Transport(why) | Failure::Unsent(why) => why.clone(),
    };
    CliError::Missing(format!("the app did not {what}: {why}"))
}
