//! One `perf.start` span on a running app, held open until standard input gives a line or ends:
//! a person presses Enter, a script closes the pipe once its steps are done.
//!
//! The command connects as an observer, so it measures beside a `flui mcp` that drives the app.

use std::io::{self, BufRead};
use std::path::PathBuf;
use std::time::Duration;

use flui_protocol::perf::{PerfReport, PerfStartParams};
use flui_protocol::session::{ClientRole, WindowParams};
use flui_protocol::tree::WindowId;
use flui_protocol::window::Windows;

use crate::agent::Credentials;
use crate::agent::client::{Connection, Failure};
use crate::error::{CliError, CliResult};
use crate::ui;

/// How long the command waits for the app to accept it: it may still be building.
const CONNECT_WAIT: Duration = Duration::from_secs(10);

/// The window a span measures.
#[derive(Debug)]
pub(crate) struct SpanTarget {
    /// The window, as the protocol spells it (`w3`); the app's only window when absent.
    pub(crate) window: Option<String>,
    /// The session file to connect with.
    pub(crate) session: Option<PathBuf>,
}

/// Measures `subject` from now until standard input gives a line or ends, and answers with what
/// the window reports, its `views` costliest views included.
///
/// # Errors
///
/// The window handle does not parse; the app cannot be reached or refuses the span.
pub(super) fn measure(target: &SpanTarget, subject: &str, views: u32) -> CliResult<PerfReport> {
    let window = target
        .window
        .as_deref()
        .map(|window| {
            window.parse::<WindowId>().map_err(|_| {
                CliError::Usage(format!(
                    "`{window}` is not a window handle; `flui drive window list` names them (`w3`)"
                ))
            })
        })
        .transpose()?;
    let credentials = Credentials::find(target.session.as_deref()).map_err(CliError::Missing)?;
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
    let mut start = PerfStartParams::new(window);
    start.views = Some(views);
    let start = serde_json::to_value(start).expect("BUG: the span's parameters serialize");
    connection
        .request("perf.start", start, Duration::ZERO)
        .map_err(|failure| refused("start the span", &failure))?;
    ui::step(format!(
        "Measuring {subject} on {window}; Enter or the end of input stops"
    ))?;
    // Any input stops the span, text or not; the bytes before the line's end are dropped as
    // they arrive, so a stream with no line break holds no memory.
    wait_for_a_line(&mut io::stdin().lock())?;
    let stop = serde_json::to_value(WindowParams::new(window))
        .expect("BUG: the window's parameters serialize");
    let answer = connection
        .request("perf.stop", stop, Duration::ZERO)
        .map_err(|failure| refused("stop the span", &failure))?;
    serde_json::from_value::<PerfReport>(answer).map_err(|error| {
        CliError::Missing(format!(
            "the app's perf.stop answer is not a report: {error}"
        ))
    })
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
