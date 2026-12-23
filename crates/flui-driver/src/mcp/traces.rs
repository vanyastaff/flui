//! The traces a server keeps of what a model did (ADR-0421 §7): one for each connection, since a
//! trace is of one application from its first command on.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use flui_protocol::session::ClientRole;

use super::Grant;
use crate::trace::TraceOptions;
use crate::{Driver, Result};

/// The name of a trace's directory is this, its number and [`END`].
const START: &str = "mcp-";

const END: &str = ".flui-trace";

/// How long a trace that starts holds out for the app's first window, whose input it records. An app
/// that starts answers before it has one.
const WINDOW_WAIT: Duration = Duration::from_secs(2);

/// Where the traces go, what they keep, and what is traced.
#[derive(Debug)]
pub(super) struct Traces {
    options: TraceOptions,
    /// The one connection every call is made over, so a trace has them all in their order.
    role: ClientRole,
}

impl Traces {
    /// The traces `grant` asks for.
    pub(super) fn of(grant: &Grant) -> Option<Self> {
        let mut options = grant.traces.clone()?;
        // Whoever is told of a trace may be in another directory.
        if let Ok(dir) = std::path::absolute(&options.dir) {
            options.dir = dir;
        }
        let role = if grant.read_only {
            ClientRole::Observer
        } else {
            ClientRole::Driver
        };
        Some(Self { options, role })
    }

    pub(super) const fn role(&self) -> ClientRole {
        self.role
    }

    /// Starts the trace of `connection`, which has made no call, and answers its directory.
    pub(super) fn start(&self, connection: &mut Driver) -> Result<PathBuf> {
        let mut options = self.options.clone();
        options.dir = next(&self.options.dir)?;
        let dir = options.dir.clone();
        connection.hold_out_for_a_window(WINDOW_WAIT);
        if let Err(error) = connection.start_trace(options) {
            // It holds nothing: the trace took back what it wrote.
            let _ = fs::remove_dir(dir);
            return Err(error);
        }
        Ok(dir)
    }
}

/// Makes the next trace's directory in `parent`, numbered one past the last there. Another server
/// that takes the number first leaves this one the number after.
fn next(parent: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(parent)?;
    let mut last = 0;
    for entry in fs::read_dir(parent)? {
        let name = entry?.file_name();
        last = last.max(name.to_str().and_then(number).unwrap_or(0));
    }
    loop {
        last = last
            .checked_add(1)
            .ok_or_else(|| io::Error::other("no number is left for a trace"))?;
        let dir = parent.join(format!("{START}{last}{END}"));
        match fs::create_dir(&dir) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            made => return made.map(|()| dir),
        }
    }
}

/// The number in the `name` of a trace's directory.
fn number(name: &str) -> Option<u64> {
    name.strip_prefix(START)?.strip_suffix(END)?.parse().ok()
}
