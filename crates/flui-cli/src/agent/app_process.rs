//! What `flui run --agent` keeps of the app's process for `app.process`: whether it runs, how it
//! ended and the tail of its standard error, served at the run endpoint (`agent::supervisor`)
//! after the process and its own endpoint are gone.
//!
//! The run's loop starts a process; a watcher thread notes its exit as soon as it happens, also
//! while the loop builds and polls nothing; the threads that forward its standard error add its
//! lines and say when the stream ended; the endpoint's thread reads the state. Each process the
//! run starts gets a [`ProcessRecord`] of its own and becomes the current one, so a forwarder of
//! an earlier process, left reading a pipe a child of that process still holds, writes only into
//! its own record, which nobody reads any more.

use std::process::ExitStatus;
use std::sync::Arc;
use std::time::{Duration, Instant};

use flui_foundation::sync::CrossThreadMutex;
use flui_protocol::process::ProcessState;

/// How long an exited process is still reported running while its standard error is open: the
/// pipe keeps the last lines the process wrote, and an ended state is read as complete. A
/// process the app left behind can hold the pipe open forever, so past this bound the exit is
/// reported with the lines read so far.
pub(crate) const OUTPUT_GRACE: Duration = Duration::from_secs(2);

/// The run's processes: the record of the current one, if one was started.
#[derive(Clone, Default)]
pub(crate) struct AppProcesses(Arc<CrossThreadMutex<Option<ProcessRecord>>>);

impl AppProcesses {
    /// Records a process that started now; it replaces the one before as the current one.
    pub(crate) fn started(&self) -> ProcessRecord {
        let record = ProcessRecord(Arc::new(CrossThreadMutex::new(Record {
            state: ProcessState::running(),
            exit: None,
            output_open: true,
            partial: None,
        })));
        *self.0.lock() = Some(record.clone());
        record
    }

    /// The current process's state; `None` before the run started one.
    pub(crate) fn current(&self) -> Option<ProcessState> {
        let record = self.0.lock().clone()?;
        Some(record.state(Instant::now()))
    }
}

/// One process's state, which its watcher, its forwarder and the run's loop write.
#[derive(Clone)]
pub(crate) struct ProcessRecord(Arc<CrossThreadMutex<Record>>);

struct Record {
    state: ProcessState,
    /// The exit, once seen, and when; it reaches `state` once the output closed or
    /// [`OUTPUT_GRACE`] passed.
    exit: Option<(Option<i32>, Option<i32>, Instant)>,
    /// Whether the process's standard error may still deliver lines.
    output_open: bool,
    /// The start of a line no ending has closed yet: the state takes it as its last line when it
    /// ends while a process the app left behind holds the pipe open, so a panic message the app
    /// printed without a final newline is not lost.
    partial: Option<String>,
}

impl Record {
    /// Whether the state takes no more output seen `at`: it was already read as ended, or the
    /// grace after the exit passed by `at`. A line read before the deadline but appended after a
    /// read ended the state is refused, so two reads of an ended state agree.
    fn complete_at(&self, at: Instant) -> bool {
        !self.state.running
            || self
                .exit
                .is_some_and(|(_, _, exited)| at >= exited + OUTPUT_GRACE)
    }
}

impl ProcessRecord {
    /// Adds a line the process wrote to its standard error, seen `at`, unless the state is
    /// complete by then: an ended state is complete, so a process the app left behind holding the
    /// pipe adds nothing to it. The line closes any start of it [`partial`](Self::partial) noted.
    pub(crate) fn line(&self, line: &str, at: Instant) {
        let mut record = self.0.lock();
        if !record.complete_at(at) {
            record.partial = None;
            record.state.push_stderr(line);
        }
    }

    /// Notes the start of a line the stream has not ended yet, seen `at`, or that none is under
    /// way (`""`), unless the state is complete by then.
    pub(crate) fn partial(&self, start: &str, at: Instant) {
        let mut record = self.0.lock();
        if !record.complete_at(at) {
            record.partial = (!start.is_empty()).then(|| start.to_owned());
        }
    }

    /// Records that the process's standard error reached its end.
    pub(crate) fn output_closed(&self) {
        self.0.lock().output_open = false;
    }

    /// Records how the process ended, as seen `at`; the first exit recorded stands.
    pub(crate) fn exited(&self, status: ExitStatus, at: Instant) {
        #[cfg(unix)]
        let signal = std::os::unix::process::ExitStatusExt::signal(&status);
        #[cfg(not(unix))]
        let signal = None;
        let mut record = self.0.lock();
        if record.exit.is_none() {
            record.exit = Some((status.code(), signal, at));
        }
    }

    /// The state as of `now`: an exit counts once the output closed or [`OUTPUT_GRACE`] passed,
    /// with the line still under way as its last line.
    pub(crate) fn state(&self, now: Instant) -> ProcessState {
        let mut record = self.0.lock();
        if let Some((code, signal, at)) = record.exit
            && record.state.running
            && (!record.output_open || now >= at + OUTPUT_GRACE)
        {
            if let Some(start) = record.partial.take() {
                record.state.push_stderr(&start);
            }
            record.state.end(code, signal);
        }
        record.state.clone()
    }
}

/// The status of a process that exited with `code`.
#[cfg(test)]
pub(crate) fn exited_with(code: i32) -> ExitStatus {
    #[cfg(unix)]
    let status = std::os::unix::process::ExitStatusExt::from_raw(code << 8);
    #[cfg(windows)]
    let status = std::os::windows::process::ExitStatusExt::from_raw(
        u32::try_from(code).expect("a test's code is not negative"),
    );
    status
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::{AppProcesses, OUTPUT_GRACE, exited_with};

    #[test]
    fn a_later_process_replaces_the_state_and_an_earlier_ones_lines_stay_its_own() {
        let processes = AppProcesses::default();
        assert_eq!(processes.current(), None, "nothing started yet");

        let first = processes.started();
        let now = Instant::now();
        first.line("first process", now);
        let second = processes.started();
        first.line("late line of the first process", now);
        second.line("second process", now);

        let current = processes.current().expect("a process started");
        assert!(current.running);
        assert_eq!(current.stderr, ["second process"]);
    }

    #[test]
    fn an_exit_is_reported_once_the_output_closed_or_the_grace_passed() {
        let processes = AppProcesses::default();
        let record = processes.started();
        let at = Instant::now();
        record.exited(exited_with(3), at);
        assert!(
            record.state(at).running,
            "the pipe may still hold the last lines"
        );
        let late = record.state(at + OUTPUT_GRACE);
        assert!(!late.running, "an output held open does not hide the exit");
        assert_eq!(late.code, Some(3));

        let record = processes.started();
        record.exited(exited_with(4), at);
        record.line("last words", at);
        record.output_closed();
        let state = record.state(at);
        assert!(!state.running);
        assert_eq!(state.code, Some(4));
        assert_eq!(state.stderr, ["last words"]);
    }

    #[test]
    fn the_first_exit_stands_and_its_time_starts_the_grace() {
        let processes = AppProcesses::default();
        let record = processes.started();
        let at = Instant::now();
        record.exited(exited_with(4), at);
        // The loop's reap after the watcher's: a later time and, here, another code.
        record.exited(exited_with(5), at + OUTPUT_GRACE);
        let state = record.state(at + OUTPUT_GRACE);
        assert!(!state.running, "the grace runs from the first exit");
        assert_eq!(state.code, Some(4));
    }

    /// An ended state is complete: a line a process the app left behind writes once the grace
    /// passed is not added, so two reads of the ended state agree.
    #[test]
    fn an_ended_state_takes_no_more_lines() {
        let record = AppProcesses::default().started();
        let at = Instant::now();
        record.exited(exited_with(2), at);
        record.line("within the grace", at);
        record.line("past the grace", at + OUTPUT_GRACE);
        let ended = record.state(at + OUTPUT_GRACE);
        assert!(!ended.running);
        assert_eq!(ended.stderr, ["within the grace"]);
        record.line("after the read", at + OUTPUT_GRACE * 2);
        assert_eq!(record.state(at + OUTPUT_GRACE * 2), ended);
    }

    /// A line the forwarder read before the grace ran out but appends after a read already
    /// reported the state ended is refused, so the ended state stays as it was read.
    #[test]
    fn a_line_appended_after_a_read_ended_the_state_is_refused() {
        let record = AppProcesses::default().started();
        let at = Instant::now();
        record.exited(exited_with(1), at);
        let ended = record.state(at + OUTPUT_GRACE);
        assert!(!ended.running);
        record.line("read before the deadline", at);
        record.partial("started before the deadline", at);
        assert_eq!(record.state(at + OUTPUT_GRACE), ended);
    }

    /// A state that ends at the grace while the pipe is held open takes the line still under way
    /// as its last line, once; a line that closes it replaces it.
    #[test]
    fn the_line_under_way_is_the_last_line_of_a_state_that_ends_at_the_grace() {
        let processes = AppProcesses::default();
        let record = processes.started();
        let at = Instant::now();
        record.partial("fatal: no newline", at);
        record.exited(exited_with(1), at);
        let ended = record.state(at + OUTPUT_GRACE);
        assert_eq!(ended.stderr, ["fatal: no newline"]);
        assert_eq!(
            record.state(at + OUTPUT_GRACE * 2),
            ended,
            "the line goes in once"
        );

        let record = processes.started();
        record.partial("fat", at);
        record.line("fatal", at);
        record.exited(exited_with(1), at);
        assert_eq!(record.state(at + OUTPUT_GRACE).stderr, ["fatal"]);
    }
}
