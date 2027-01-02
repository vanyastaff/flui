//! The `flui run --agent` that `flui mcp` starts for a model (`app.launch`, ADR-0421 §9): a process of
//! its own that builds the project's application, serves its reloads and ends with this one. What it
//! came to is read from the events it writes under `--json`.

use std::collections::VecDeque;
use std::fs;
use std::io::{self, BufRead as _, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::thread;
use std::time::{Duration, Instant};

use flui_driver::Interrupt;
use flui_driver::process_tree::{self, Tree};
use flui_foundation::sync::CrossThreadMutex;
use flui_protocol::error::{ErrorCode, ErrorObject, Retry};
use flui_protocol::session::LaunchParams;
use serde_json::Value;

use super::Credentials;

/// How often a wait for the run looks whether anybody still waits for it.
const LOOK: Duration = Duration::from_millis(50);

/// How long a run that is told to end has for it, before it is ended: longer than `adb` has to stop an
/// application (`FORCE_STOP_TIMEOUT`).
const TIDYING: Duration = Duration::from_secs(12);

/// How long the errors of a run that was ended are waited for.
const LAST_WORDS: Duration = Duration::from_millis(500);

/// The most a failed launch says of what the run and the compiler wrote, in bytes: the first errors,
/// which the others often follow from.
const SAID: usize = 8 * 1024;

/// How many of its last lines a run without an error line is told by.
const LAST_LINES: usize = 20;

/// The longest event a launch waits for, in bytes; what is longer is a line the application wrote.
const LONGEST_EVENT: u64 = 64 * 1024;

/// A run this process started. Dropped, it ends with its application.
#[derive(Debug)]
pub(crate) struct LaunchedRun {
    child: Child,
    /// `None` once it was ended.
    tree: Option<Tree>,
    /// The errors it wrote.
    errors: Arc<CrossThreadMutex<Vec<u8>>>,
    /// Its session file.
    session: Option<PathBuf>,
}

/// What the run came to.
#[derive(Debug, PartialEq, Eq)]
enum RunOutcome {
    /// It wrote its session file.
    Session(PathBuf),
    /// The application started.
    Started,
    /// Another run serves the project.
    Taken,
    /// The application was not started, for the reason the event gives, if it gives one.
    Failed(Option<String>),
}

impl LaunchedRun {
    /// Starts the run `params` ask for in the working directory, and waits until its application
    /// started: as long as the build takes, and no longer than `interrupt` is not raised.
    ///
    /// # Errors
    ///
    /// Why it did not start, with what the compiler wrote. Nothing is left running then.
    pub(crate) fn start(params: &LaunchParams, interrupt: &Interrupt) -> Result<Self, ErrorObject> {
        let flui =
            std::env::current_exe().map_err(|why| did_not_start(Some(&why.to_string()), ""))?;
        let mut command = Command::new(flui);
        command
            .args(["--json", "--non-interactive"])
            .args(["run", "--agent", "--for-model"])
            // The errors are read as text, whatever the terminal of the person shows.
            .envs([("CARGO_TERM_COLOR", "never"), ("NO_COLOR", "1")])
            // In one word, so that no target is read as a flag.
            .arg(format!("--device={}", params.target));
        Self::start_as(command, interrupt)
    }

    fn start_as(mut command: Command, interrupt: &Interrupt) -> Result<Self, ErrorObject> {
        // The protocol of this process is on its own input and output, and the run ends with its input.
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let not_started = |why: io::Error| did_not_start(Some(&why.to_string()), "");
        let (child, tree) =
            process_tree::spawn(&mut command).map_err(|why| not_started(why.into()))?;
        let errors = Arc::new(CrossThreadMutex::new(Vec::new()));
        let mut run = Self {
            child,
            tree: Some(tree),
            errors: Arc::clone(&errors),
            session: None,
        };
        let stdout = run.child.stdout.take().expect("BUG: it is piped");
        let stderr = run.child.stderr.take().expect("BUG: it is piped");
        let (run_outcome, events) = mpsc::sync_channel(4);
        thread::Builder::new()
            .name("flui-launched-run".to_owned())
            .spawn(move || hear(BufReader::new(stdout), &run_outcome))
            .map_err(not_started)?;
        let written = thread::Builder::new()
            .name("flui-launched-log".to_owned())
            .spawn({
                let errors = Arc::clone(&errors);
                move || keep_errors(stderr, &errors)
            })
            .map_err(not_started)?;
        match run.wait(&events, interrupt) {
            Ok(()) => Ok(run),
            Err(NotStarted::Taken) => Err(ErrorObject::new(
                ErrorCode::Busy,
                "a `flui run --agent` of this project runs already, though its app does not answer: it \
                 is a person's to end, and starts the app again once the sources build",
            )
            .retry(Retry::Never)),
            Err(NotStarted::Withdrawn) => Err(ErrorObject::new(
                ErrorCode::Timeout,
                "the application was still being built or started, and the run was ended",
            )),
            Err(NotStarted::Failed(why)) => {
                // Its end closes what the errors are read from, unless something that is not of its
                // tree holds that open.
                run.end();
                let until = Instant::now() + LAST_WORDS;
                while !written.is_finished() && Instant::now() < until {
                    #[expect(
                        clippy::disallowed_methods,
                        reason = "ADR-0634: std joins a thread without a limit or not at all"
                    )]
                    thread::sleep(LOOK / 5);
                }
                let errors = errors.lock();
                Err(did_not_start(
                    why.as_deref(),
                    &String::from_utf8_lossy(&errors),
                ))
            }
        }
    }

    /// Where its credentials are.
    pub(crate) fn session(&self) -> Option<&Path> {
        self.session.as_deref()
    }

    /// That the run ended by itself, with the errors it wrote; `None` while it lives.
    pub(crate) fn ended(&mut self) -> Option<ErrorObject> {
        if matches!(self.child.try_wait(), Ok(None)) {
            return None;
        }
        let errors = self.errors.lock();
        let mut message = "the run that `app_launch` started ended by itself".to_owned();
        if !errors.is_empty() {
            message.push('\n');
            message.push_str(String::from_utf8_lossy(&errors).trim_end());
        }
        Some(ErrorObject::new(ErrorCode::Gone, message).retry(Retry::Never))
    }

    fn wait(
        &mut self,
        events: &Receiver<RunOutcome>,
        interrupt: &Interrupt,
    ) -> Result<(), NotStarted> {
        loop {
            if interrupt.is_raised() {
                return Err(NotStarted::Withdrawn);
            }
            match events.recv_timeout(LOOK) {
                Ok(RunOutcome::Session(file)) => self.session = Some(file),
                Ok(RunOutcome::Started) => return Ok(()),
                Ok(RunOutcome::Taken) => return Err(NotStarted::Taken),
                Ok(RunOutcome::Failed(why)) => return Err(NotStarted::Failed(why)),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    let why = "`flui run` ended before the application started".to_owned();
                    return Err(NotStarted::Failed(Some(why)));
                }
            }
        }
    }

    fn end(&mut self) {
        let Some(tree) = self.tree.take() else {
            return;
        };
        // The end of its input tells the run to end: it ends the application, which on a device is no
        // process of its tree, and removes its session file and what it reached the application by.
        drop(self.child.stdin.take());
        let until = Instant::now() + TIDYING;
        while Instant::now() < until && matches!(self.child.try_wait(), Ok(None)) {
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0634: std waits for a process without a limit or not at all"
            )]
            thread::sleep(LOOK / 5);
        }
        let pid = self.child.id();
        tree.end(&mut self.child);
        if let Some(file) = &self.session
            && Credentials::is_of(file, pid)
        {
            let _ = fs::remove_file(file);
        }
    }
}

impl Drop for LaunchedRun {
    fn drop(&mut self) {
        self.end();
    }
}

/// Why [`LaunchedRun::wait`] gave up.
enum NotStarted {
    /// Nobody waits for it any more.
    Withdrawn,
    /// Another run serves the project.
    Taken,
    /// The run says why, where it does.
    Failed(Option<String>),
}

/// Reads the run's events to their end, so that it never waits for its reader, and tells of those a
/// launch waits for. What is no event, a build tool's own line perhaps, is passed by.
fn hear(events: impl io::BufRead, run_outcome: &SyncSender<RunOutcome>) {
    let mut events = events;
    let mut line = Vec::new();
    let mut is_whole = true;
    loop {
        let begins = is_whole;
        line.clear();
        let read_on = events
            .by_ref()
            .take(LONGEST_EVENT)
            .read_until(b'\n', &mut line);
        if !matches!(read_on, Ok(1..)) {
            return;
        }
        is_whole = line.ends_with(b"\n");
        if let Some(event) = std::str::from_utf8(&line)
            .ok()
            .filter(|_| begins)
            .and_then(read)
        {
            // Once it started nobody listens.
            let _ = run_outcome.try_send(event);
        }
    }
}

/// What an event of the run says of the launch.
fn read(line: &str) -> Option<RunOutcome> {
    let event: Value = serde_json::from_str(line).ok()?;
    match event["event"].as_str()? {
        "run.agent.ready" => Some(RunOutcome::Session(event["session"].as_str()?.into())),
        // A run on a device says so once the process that follows the application there started.
        "run.app.start" | "run.web.open" => Some(RunOutcome::Started),
        "run.agent.taken" => Some(RunOutcome::Taken),
        "run.build.done" if event["ok"] == false => Some(RunOutcome::Failed(None)),
        // Watching for a save before any start: a build whose output could not be used says no more.
        "run.watch" => Some(RunOutcome::Failed(None)),
        "error" => Some(RunOutcome::Failed(
            event["message"].as_str().map(str::to_owned),
        )),
        _ => None,
    }
}

/// Reads all of `written` and keeps its errors in `kept`: what stands from the first line that is
/// one on, no more than [`SAID`] of it. A linker or Gradle says it otherwise: without such a line the
/// last ones are kept.
fn keep_errors(written: impl Read, kept: &CrossThreadMutex<Vec<u8>>) {
    let mut written = BufReader::new(written);
    let mut line = Vec::new();
    let mut last_lines = VecDeque::new();
    loop {
        line.clear();
        // A line longer than that is read in pieces.
        let read = written
            .by_ref()
            .take(SAID as u64)
            .read_until(b'\n', &mut line);
        let mut kept = kept.lock();
        if !matches!(read, Ok(1..)) {
            if kept.is_empty() {
                *kept = last_lines.make_contiguous().concat();
                let cut = kept.len().saturating_sub(SAID);
                kept.drain(..cut);
            }
            return;
        }
        if !kept.is_empty() || line.starts_with(b"error") {
            let room = SAID.saturating_sub(kept.len()).min(line.len());
            kept.extend_from_slice(&line[..room]);
        } else {
            if last_lines.len() == LAST_LINES {
                last_lines.pop_front();
            }
            last_lines.push_back(line.clone());
        }
    }
}

/// The refusal of a launch that failed for `why`, with the `errors` the run wrote.
fn did_not_start(why: Option<&str>, errors: &str) -> ErrorObject {
    let errors = errors.trim_end();
    // The run writes the reason it ends for where the compiler writes its errors.
    let why = match why {
        Some(why) if errors.contains(why) => None,
        None if errors.is_empty() => Some("the project does not build"),
        why => why,
    };
    let mut message = "the application was not started".to_owned();
    for (before, part) in [(": ", why.unwrap_or_default()), ("\n", errors)] {
        if !part.is_empty() {
            message.push_str(before);
            message.push_str(part);
        }
    }
    ErrorObject::new(ErrorCode::Platform, message)
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use flui_foundation::testing::{eventually, try_eventually};
    use std::mem;

    use super::*;

    #[test]
    fn a_run_says_when_its_application_started_and_when_it_did_not() {
        for (line, heard) in [
            (
                r#"{"event":"run.agent.ready","endpoint":"e","session":"target/flui-agent.json"}"#,
                Some(RunOutcome::Session("target/flui-agent.json".into())),
            ),
            (
                r#"{"event":"run.app.start","pid":7}"#,
                Some(RunOutcome::Started),
            ),
            (
                r#"{"event":"run.web.open","browser":"browser:chrome","url":"u"}"#,
                Some(RunOutcome::Started),
            ),
            (r#"{"event":"run.build.done","ok":true}"#, None),
            (
                r#"{"event":"run.build.done","ok":false}"#,
                Some(RunOutcome::Failed(None)),
            ),
            (
                r#"{"event":"error","message":"no such device","code":2}"#,
                Some(RunOutcome::Failed(Some("no such device".to_owned()))),
            ),
            (r#"{"event":"run.app.log","line":"error"}"#, None),
            (
                r#"{"event":"run.agent.taken","session":"s"}"#,
                Some(RunOutcome::Taken),
            ),
            (
                r#"{"event":"run.watch","paths":[]}"#,
                Some(RunOutcome::Failed(None)),
            ),
            ("not an event", None),
        ] {
            assert_eq!(read(line), heard, "{line}");
        }
    }

    /// A build tool may write to the same pipe, in the code page of its system, and an application a
    /// line of any length.
    #[test]
    fn what_is_no_event_is_passed_by() {
        let long = "x".repeat(usize::try_from(LONGEST_EVENT).expect("it fits"));
        let started = "{\"event\":\"run.app.start\",\"pid\":7}\n";
        let written = [
            b"\xcf\xf0\xe8\n".as_slice(),
            long.as_bytes(),
            started.as_bytes(),
        ]
        .concat();
        let (run_outcome, events) = mpsc::sync_channel(4);
        hear(written.as_slice(), &run_outcome);
        assert_eq!(
            events.try_recv().ok(),
            None,
            "it is the end of the long line"
        );
        hear(
            [&written, started.as_bytes()].concat().as_slice(),
            &run_outcome,
        );
        assert_eq!(events.try_recv(), Ok(RunOutcome::Started));
    }

    #[test]
    fn a_failed_launch_answers_the_errors_and_not_the_warnings_before_them() {
        let kept = |written: &str| {
            let kept = CrossThreadMutex::new(Vec::new());
            keep_errors(written.as_bytes(), &kept);
            String::from_utf8(mem::take(&mut *kept.lock())).expect("UTF-8")
        };
        let errors = kept("warning: unused\n --> a.rs\nerror[E0425]: no `x`\n --> b.rs:3\n");
        assert_eq!(
            did_not_start(None, &errors).message,
            "the application was not started\nerror[E0425]: no `x`\n --> b.rs:3"
        );
        // A run that ends with an error writes it both as an event and as text.
        assert_eq!(
            did_not_start(Some("no such device"), &kept("error: no such device\n")).message,
            "the application was not started\nerror: no such device"
        );
        assert_eq!(
            did_not_start(None, &kept("")).message,
            "the application was not started: the project does not build"
        );
        // Gradle and a linker have words of their own.
        let gradle = format!("{}FAILURE: Build failed\n", "> Task\n".repeat(100));
        let said = &did_not_start(None, &kept(&gradle)).message;
        assert!(said.ends_with("FAILURE: Build failed"), "{said}");
        assert!(said.lines().count() <= LAST_LINES + 1, "{said}");
        let long = format!(
            "{}\nerror: {}\nmore\n",
            "w".repeat(3 * SAID),
            "e".repeat(3 * SAID)
        );
        assert_eq!(kept(&long).len(), SAID);
    }

    /// The run and what it started are gone once the launch is answered, whatever holds its output.
    #[cfg(unix)]
    #[test]
    fn a_launch_that_fails_or_is_withdrawn_leaves_nothing_running() {
        use crate::process_tree::tests::is_alive;

        let script = |script: String| {
            let mut command = Command::new("sh");
            command.args(["-c", &script]);
            command
        };
        let dir = tempfile::tempdir().expect("a temporary directory");
        let pid = dir.path().join("pid");
        let starts_a_child = format!("sleep 60 & echo $! > '{}';", pid.display());
        let is_gone = || {
            let pid = fs::read_to_string(&pid).expect("the child's id");
            try_eventually(LOOK * 100, || (!is_alive(pid.trim())).then_some(())).is_ok()
        };

        let failed = LaunchedRun::start_as(
            script(format!(
                "{starts_a_child} echo 'error: broken' >&2; \
                 echo '{{\"event\":\"run.build.done\",\"ok\":false}}'; cat > /dev/null"
            )),
            &Interrupt::new(),
        )
        .expect_err("the build failed");
        assert_eq!(
            failed.message,
            "the application was not started\nerror: broken"
        );
        assert!(is_gone());

        fs::remove_file(&pid).expect("the file was written");
        let interrupt = Interrupt::new();
        let raised = interrupt.clone();
        let written = pid.clone();
        let raising = thread::spawn(move || {
            eventually("the child is started", Duration::from_secs(20), || {
                fs::read_to_string(&written)
                    .is_ok_and(|pid| pid.ends_with('\n'))
                    .then_some(())
            });
            raised.raise();
        });
        let withdrawn = LaunchedRun::start_as(
            script(format!("{starts_a_child} cat > /dev/null")),
            &interrupt,
        );
        std::assert_matches!(withdrawn, Err(error) if error.code == ErrorCode::Timeout);
        raising.join().expect("raised");
        assert!(is_gone());
    }
}
