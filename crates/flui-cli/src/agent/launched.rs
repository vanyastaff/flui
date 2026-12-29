//! The `flui run --agent` that `flui mcp` starts for a model (`app.launch`, ADR-0421 §9): a process of
//! its own that builds the project's application, serves its reloads and ends with this one. What it
//! came to is read from the events it writes under `--json`.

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
use flui_protocol::error::{ErrorCode, ErrorObject};
use flui_protocol::session::LaunchParams;
use serde_json::Value;

use super::Credentials;

/// How often a wait for the run looks whether anybody still waits for it.
const LOOK: Duration = Duration::from_millis(50);

/// How long a run that is told to end has to remove what it wrote, before it is ended.
#[cfg(unix)]
const TIDYING: Duration = Duration::from_millis(1000);

/// How long the errors of a run that was ended are waited for.
const LAST_WORDS: Duration = Duration::from_millis(500);

/// The most a failed launch says of what the run and the compiler wrote, in bytes: the first errors,
/// which the others often follow from.
const SAID: usize = 8 * 1024;

/// A run this process started. Dropped, it ends with its application.
#[derive(Debug)]
pub(crate) struct LaunchedRun {
    child: Child,
    /// `None` once it was ended.
    tree: Option<Tree>,
    /// Its session file.
    session: Option<PathBuf>,
}

/// What the run came to.
#[derive(Debug, PartialEq, Eq)]
enum Heard {
    /// It wrote its session file.
    Session(PathBuf),
    /// The application started.
    Started,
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
            .args(["--json", "--non-interactive", "run", "--agent"])
            // In one word, so that no target is read as a flag.
            .arg(format!("--device={}", params.target));
        Self::start_as(command, interrupt)
    }

    fn start_as(mut command: Command, interrupt: &Interrupt) -> Result<Self, ErrorObject> {
        // The protocol of this process is on its own input and output.
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let not_started = |why: io::Error| did_not_start(Some(&why.to_string()), "");
        let (child, tree) =
            process_tree::spawn(&mut command).map_err(|why| not_started(why.into()))?;
        let mut run = Self {
            child,
            tree: Some(tree),
            session: None,
        };
        let stdout = run.child.stdout.take().expect("BUG: it is piped");
        let stderr = run.child.stderr.take().expect("BUG: it is piped");
        let errors = Arc::new(CrossThreadMutex::new(Vec::new()));
        let (heard, events) = mpsc::sync_channel(4);
        thread::Builder::new()
            .name("flui-launched-run".to_owned())
            .spawn(move || hear(BufReader::new(stdout), &heard))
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

    fn wait(&mut self, events: &Receiver<Heard>, interrupt: &Interrupt) -> Result<(), NotStarted> {
        loop {
            if interrupt.is_raised() {
                return Err(NotStarted::Withdrawn);
            }
            match events.recv_timeout(LOOK) {
                Ok(Heard::Session(file)) => self.session = Some(file),
                Ok(Heard::Started) => return Ok(()),
                Ok(Heard::Failed(why)) => return Err(NotStarted::Failed(why)),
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
        // The run removes its session file and its socket itself where it is told to end.
        #[cfg(unix)]
        self.tell_to_end();
        let pid = self.child.id();
        tree.end(&mut self.child);
        if let Some(file) = &self.session
            && Credentials::is_of(file, pid)
        {
            let _ = fs::remove_file(file);
        }
    }

    #[cfg(unix)]
    fn tell_to_end(&mut self) {
        let pid = rustix::process::Pid::from_child(&self.child);
        if !matches!(self.child.try_wait(), Ok(None))
            || rustix::process::kill_process(pid, rustix::process::Signal::TERM).is_err()
        {
            return;
        }
        let until = Instant::now() + TIDYING;
        while Instant::now() < until && matches!(self.child.try_wait(), Ok(None)) {
            thread::sleep(LOOK / 5);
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
    /// The run says why, where it does.
    Failed(Option<String>),
}

/// Reads the run's events to their end, so that it never waits for its reader, and tells of those a
/// launch waits for.
fn hear(events: impl io::BufRead, heard: &SyncSender<Heard>) {
    for line in events.lines() {
        let Ok(line) = line else { return };
        if let Some(event) = read(&line) {
            // Once it started nobody listens.
            let _ = heard.try_send(event);
        }
    }
}

/// What an event of the run says of the launch.
fn read(line: &str) -> Option<Heard> {
    let event: Value = serde_json::from_str(line).ok()?;
    match event["event"].as_str()? {
        "run.agent.ready" => Some(Heard::Session(event["session"].as_str()?.into())),
        // On a phone, the process that reads its log starts once the application did.
        "run.app.start" | "run.web.open" => Some(Heard::Started),
        "run.build.done" if event["ok"] == false => Some(Heard::Failed(None)),
        "error" => Some(Heard::Failed(event["message"].as_str().map(str::to_owned))),
        _ => None,
    }
}

/// Reads all of `written` and keeps its errors in `kept`: what stands from the first line that is
/// one on, no more than [`SAID`] of it.
fn keep_errors(written: impl Read, kept: &CrossThreadMutex<Vec<u8>>) {
    let mut written = BufReader::new(written);
    let mut line = Vec::new();
    loop {
        line.clear();
        // A line longer than that is read in pieces.
        let read = written
            .by_ref()
            .take(SAID as u64)
            .read_until(b'\n', &mut line);
        if !matches!(read, Ok(1..)) {
            return;
        }
        let mut kept = kept.lock();
        if !kept.is_empty() || line.starts_with(b"error") {
            let room = SAID.saturating_sub(kept.len()).min(line.len());
            kept.extend_from_slice(&line[..room]);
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
    use std::assert_matches;
    use std::mem;

    use super::*;

    #[test]
    fn a_run_says_when_its_application_started_and_when_it_did_not() {
        for (line, heard) in [
            (
                r#"{"event":"run.agent.ready","endpoint":"e","session":"target/flui-agent.json"}"#,
                Some(Heard::Session("target/flui-agent.json".into())),
            ),
            (r#"{"event":"run.app.start","pid":7}"#, Some(Heard::Started)),
            (
                r#"{"event":"run.web.open","browser":"browser:chrome","url":"u"}"#,
                Some(Heard::Started),
            ),
            (r#"{"event":"run.build.done","ok":true}"#, None),
            (
                r#"{"event":"run.build.done","ok":false}"#,
                Some(Heard::Failed(None)),
            ),
            (
                r#"{"event":"error","message":"no such device","code":2}"#,
                Some(Heard::Failed(Some("no such device".to_owned()))),
            ),
            (r#"{"event":"run.app.log","line":"error"}"#, None),
            ("not an event", None),
        ] {
            assert_eq!(read(line), heard, "{line}");
        }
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
            did_not_start(None, &kept("warning: unused\n")).message,
            "the application was not started: the project does not build"
        );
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
            let pid = rustix::process::Pid::from_raw(pid.trim().parse().expect("a process id"));
            // One that ended and was not waited for yet still has its id.
            (0..100).any(|_| {
                let gone = rustix::process::test_kill_process(pid.expect("not zero")).is_err();
                if !gone {
                    thread::sleep(LOOK);
                }
                gone
            })
        };

        let failed = LaunchedRun::start_as(
            script(format!(
                "{starts_a_child} echo 'error: broken' >&2; \
                 echo '{{\"event\":\"run.build.done\",\"ok\":false}}'; sleep 60"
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
            while !fs::read_to_string(&written).is_ok_and(|pid| pid.ends_with('\n')) {
                thread::sleep(LOOK / 5);
            }
            raised.raise();
        });
        let withdrawn =
            LaunchedRun::start_as(script(format!("{starts_a_child} sleep 60")), &interrupt);
        assert_matches!(withdrawn, Err(error) if error.code == ErrorCode::Timeout);
        raising.join().expect("raised");
        assert!(is_gone());
    }
}
