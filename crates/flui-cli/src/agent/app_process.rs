//! What `flui run --agent` keeps of the app's process for `app.process`: whether it runs, how it
//! ended and the tail of its standard error, served at the run endpoint (`agent::supervisor`)
//! after the process and its own endpoint are gone.
//!
//! The run's loop starts a process and reaps it; the threads that forward its standard error
//! add its lines; the endpoint's thread reads the state. Each process the run starts gets a
//! [`ProcessRecord`] of its own and becomes the current one, so a forwarder of an earlier
//! process, left reading a pipe a child of that process still holds, writes only into its own
//! record, which nobody reads any more.

use std::process::ExitStatus;
use std::sync::Arc;

use flui_foundation::sync::CrossThreadMutex;
use flui_protocol::process::ProcessState;

/// The run's processes: the record of the current one, if one was started.
#[derive(Clone, Default)]
pub(crate) struct AppProcesses(Arc<CrossThreadMutex<Option<ProcessRecord>>>);

impl AppProcesses {
    /// Records a process that started now; it replaces the one before as the current one.
    pub(crate) fn started(&self) -> ProcessRecord {
        let record = ProcessRecord(Arc::new(CrossThreadMutex::new(ProcessState::running())));
        *self.0.lock() = Some(record.clone());
        record
    }

    /// The current process's state; `None` before the run started one.
    pub(crate) fn current(&self) -> Option<ProcessState> {
        let record = self.0.lock().clone()?;
        Some(record.0.lock().clone())
    }
}

/// One process's state, which its forwarders and the run's loop write.
#[derive(Clone)]
pub(crate) struct ProcessRecord(Arc<CrossThreadMutex<ProcessState>>);

impl ProcessRecord {
    /// Adds a line the process wrote to its standard error.
    pub(crate) fn line(&self, line: &str) {
        self.0.lock().push_stderr(line);
    }

    /// Records how the process ended.
    pub(crate) fn ended(&self, status: ExitStatus) {
        #[cfg(unix)]
        let signal = std::os::unix::process::ExitStatusExt::signal(&status);
        #[cfg(not(unix))]
        let signal = None;
        self.0.lock().end(status.code(), signal);
    }
}

#[cfg(test)]
mod tests {
    use super::AppProcesses;

    #[test]
    fn a_later_process_replaces_the_state_and_an_earlier_ones_lines_stay_its_own() {
        let processes = AppProcesses::default();
        assert_eq!(processes.current(), None, "nothing started yet");

        let first = processes.started();
        first.line("first process");
        let second = processes.started();
        first.line("late line of the first process");
        second.line("second process");

        let current = processes.current().expect("a process started");
        assert!(current.running);
        assert_eq!(current.stderr, ["second process"]);
    }
}
