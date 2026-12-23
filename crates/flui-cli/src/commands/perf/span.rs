//! One `perf.start` span on a running app, held open until standard input gives a line or ends:
//! a person presses Enter, a script closes the pipe once its steps are done.
//!
//! The command connects as an observer, so it measures beside a `flui mcp` that drives the app.

use std::io::{self, BufRead};
use std::path::PathBuf;

use flui_driver::{Driver, Error};
use flui_protocol::method::{PerfStart, PerfStop};
use flui_protocol::perf::{PerfReport, PerfStartParams};
use flui_protocol::session::WindowParams;
use flui_protocol::tree::WindowId;

use crate::agent::observe_app;
use crate::error::{CliError, CliResult};
use crate::ui;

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
    let mut app = observe_app(target.session.as_deref())?;
    let window = match window {
        Some(window) => window,
        None => only_window(&mut app)?,
    };
    let mut start = PerfStartParams::new(window);
    start.views = Some(views);
    app.call::<PerfStart>(start)
        .map_err(|error| refused("start the span", &error))?;
    ui::step(format!(
        "Measuring {subject} on {window}; Enter or the end of input stops"
    ))?;
    // Any input stops the span, text or not; the bytes before the line's end are dropped as
    // they arrive, so a stream with no line break holds no memory.
    wait_for_a_line(&mut io::stdin().lock())?;
    app.call::<PerfStop>(WindowParams::new(window))
        .map_err(|error| refused("stop the span", &error))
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
fn only_window(app: &mut Driver) -> CliResult<WindowId> {
    let windows = app
        .windows()
        .map_err(|error| refused("list its windows", &error))?;
    match windows.as_slice() {
        [window] => Ok(*window),
        windows => Err(CliError::Usage(format!(
            "the app has {} windows; name one with --window",
            windows.len()
        ))),
    }
}

/// The error for a request the app refused or never answered.
fn refused(what: &str, error: &Error) -> CliError {
    CliError::Missing(format!("the app did not {what}: {error}"))
}
