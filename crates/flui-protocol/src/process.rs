//! The application's process as the tool that started it sees it (`app.process`): whether it
//! runs, how it ended, and the last lines it wrote to its standard error.
//!
//! The app's own endpoint serves its log journal (`window.log`), so an abort, a panic outside
//! the UI runtime or a signal ends the journal with the process, and a client sees only a broken
//! connection. `flui run --agent` keeps the process's exit status and the tail of its standard
//! error, and serves them at the run endpoint its session file names, beside `run.reload`
//! (ADR-0401), where they outlive the process.
//!
//! The state describes the app's current process, or the last one once it ended: a process the
//! run starts begins a new state, running and with no lines.

use std::collections::VecDeque;

/// The most lines of standard error a [`ProcessState`] holds; the older ones are counted in
/// [`ProcessState::dropped`]. The tool that started the process may hand a very long line on in
/// pieces, and each piece counts as a line.
pub const MAX_STDERR_LINES: usize = 100;

/// The most bytes of one line a [`ProcessState`] holds: a longer line is cut at the last
/// character boundary at or below it.
pub const MAX_LINE_BYTES: usize = 1024;

/// `app.process`: the app's current or last process.
///
/// `{"running": false, "signal": 6, "stderr": ["thread 'main' panicked at src/main.rs:4:5:", "count overflowed"]}`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ProcessState {
    /// Whether the process still runs; `code` and `signal` are then absent.
    pub running: bool,
    /// The code the process exited with, when it returned one.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub code: Option<i32>,
    /// The signal that ended the process, where the operating system names one (Unix).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub signal: Option<i32>,
    /// The last lines the process wrote to its standard error, oldest first: at most
    /// [`MAX_STDERR_LINES`], each at most [`MAX_LINE_BYTES`] long, without its line ending.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "VecDeque::is_empty")
    )]
    pub stderr: VecDeque<String>,
    /// How many lines the process wrote before `stderr`'s first.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub dropped: u64,
}

impl ProcessState {
    /// A process that runs and has written nothing to its standard error yet.
    #[must_use]
    pub const fn running() -> Self {
        Self {
            running: true,
            code: None,
            signal: None,
            stderr: VecDeque::new(),
            dropped: 0,
        }
    }

    /// Records that the process ended, with `code` or by `signal`.
    pub const fn end(&mut self, code: Option<i32>, signal: Option<i32>) {
        self.running = false;
        self.code = code;
        self.signal = signal;
    }

    /// Adds `line` as the newest line of `stderr`, cut to [`MAX_LINE_BYTES`]; once
    /// [`MAX_STDERR_LINES`] are held, the oldest goes and is counted in `dropped`.
    pub fn push_stderr(&mut self, line: &str) {
        let mut end = line.len().min(MAX_LINE_BYTES);
        while !line.is_char_boundary(end) {
            end -= 1;
        }
        if self.stderr.len() >= MAX_STDERR_LINES {
            self.stderr.pop_front();
            self.dropped = self.dropped.saturating_add(1);
        }
        self.stderr.push_back(line[..end].to_owned());
    }
}
