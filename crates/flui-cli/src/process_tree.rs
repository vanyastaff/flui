//! Runs a command together with what it starts: a run that is stopped, past its limit or by the
//! user, ends the command and every process the command started.
//!
//! What a command starts is held by [`flui_driver::process_tree`]: a kill-on-close job on Windows, and on
//! Unix a process group that a small shell process ends once `flui` is gone, killed included. The group
//! is out of the terminal's foreground group: Ctrl-C reaches it through
//! this process, which listens for one ([`interrupt::listen`]). A command that may ask the user
//! something ([`follow_stdout`]) stays in the foreground group there, where the terminal sends
//! Ctrl-C to all it started; stopped by `SIGTERM`, it alone ends. One that something else than the
//! user may stop ([`Stop::supersedable`]) is in a group of its own even so, or what it started would
//! outlive it.
//!
//! A command that ends by itself leaves what it started running, as it would in a shell. One in the
//! foreground group runs on when `flui` is killed.

use std::io::{self, ErrorKind, PipeReader, Read as _};
use std::process::{Child, Command, ExitStatus};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use flui_driver::process_tree::{self, Tree};

use crate::interrupt::{self, Stop};
use crate::output_lines::READ_CHUNK;

/// How often a run looks at its command.
const EXIT_POLL: Duration = Duration::from_millis(50);

/// How long a run whose command ended waits for more of its output, while a process the command
/// left behind holds the pipe open.
const OUTPUT_GRACE: Duration = Duration::from_secs(1);

/// How many chunks of output wait to be read before the command waits for its reader.
const CHUNKS_WAITING: usize = 16;

/// The most output a command that ended can have left unread: the chunks waiting and the largest
/// pipe a system gives (1 MiB, Linux's `pipe-max-size`).
const OUTPUT_IN_FLIGHT: usize = CHUNKS_WAITING * READ_CHUNK + (1 << 20);

/// The code Windows ends a process with that Ctrl-C reached (`STATUS_CONTROL_C_EXIT`).
#[cfg(windows)]
const CONTROL_C_EXIT: i32 = 0xC000_013A_u32.cast_signed();

/// How a run came to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum End {
    /// The command ended by itself.
    Ended(ExitStatus),
    /// It ran past its limit and was stopped.
    OverTime,
    /// The word to stop came, from the user or from a newer run, and it was stopped with it.
    Interrupted,
}

/// The Unix process group a command runs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Group {
    /// One of its own, which ends as a whole.
    Own,
    /// The terminal's foreground group, this process's: the command may read the terminal, and what
    /// it started outlives it when it is stopped.
    Foreground,
}

/// A command that runs, with what it started. Dropped while it runs, it is stopped.
#[derive(Debug)]
pub(crate) struct ProcessTree {
    child: Child,
    is_running: bool,
    /// What ends all of it, also with a `flui` that is killed. `None` in [`Group::Foreground`] on Unix,
    /// and once the command ended.
    tree: Option<Tree>,
    /// When it is stopped; never for one without a limit, or with one past what the clock holds.
    deadline: Option<Instant>,
    stop: Stop,
}

impl ProcessTree {
    /// Starts `command`, which may run for `limit` and until `stop`.
    pub(crate) fn spawn(
        command: Command,
        limit: Option<Duration>,
        stop: &Stop,
    ) -> io::Result<Self> {
        Self::spawn_in(Group::Own, command, limit, stop)
    }

    fn spawn_in(
        group: Group,
        mut command: Command,
        limit: Option<Duration>,
        stop: &Stop,
    ) -> io::Result<Self> {
        interrupt::listen();
        let deadline = limit.and_then(|limit| Instant::now().checked_add(limit));
        let (child, tree) = if cfg!(unix) && group == Group::Foreground {
            (command.spawn()?, None)
        } else {
            let (child, tree) = process_tree::spawn(&mut command)?;
            (child, Some(tree))
        };
        Ok(Self {
            child,
            is_running: true,
            tree,
            deadline,
            stop: stop.clone(),
        })
    }

    /// How the run ended, or `None` while it goes on. One that is to be stopped is stopped here.
    pub(crate) fn end(&mut self) -> io::Result<Option<End>> {
        if let Some(status) = self.child.try_wait()? {
            self.is_running = false;
            if let Some(tree) = self.tree.take() {
                tree.release();
            }
            if is_of_ctrl_c(status) {
                return Ok(Some(End::Interrupted));
            }
            return Ok(Some(End::Ended(status)));
        }
        #[cfg(unix)]
        if self.tree.is_some() && self.wants_terminal() {
            self.stop();
            return Err(io::Error::other(
                "it asked for the terminal, which is not its own, and was stopped",
            ));
        }
        let end = if self.stop.is_set() {
            End::Interrupted
        } else if self.left() == Some(Duration::ZERO) {
            End::OverTime
        } else {
            return Ok(None);
        };
        self.stop();
        Ok(Some(end))
    }

    /// Whether the command waits for the terminal: the system stopped it for reading or setting the
    /// one its group is in the background of, and nothing would start it again.
    #[cfg(unix)]
    fn wants_terminal(&self) -> bool {
        use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, waitid};

        // It is left to be waited for: only its end is this run's. One that ended since the last look
        // is no child that could be stopped, which the system answers with an error.
        let options = WaitIdOptions::STOPPED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
        let stopped = waitid(WaitId::Pid(Pid::from_child(&self.child)), options)
            .ok()
            .flatten();
        let signal = stopped.and_then(|status| status.stopping_signal());
        [Signal::TTIN, Signal::TTOU]
            .iter()
            .any(|of| signal == Some(of.as_raw()))
    }

    /// Waits for the run's end.
    pub(crate) fn wait(mut self) -> io::Result<End> {
        /// How long the first pause between two looks is; each is twice the one before.
        const FIRST_PAUSE: Duration = Duration::from_millis(1);

        let mut pause = FIRST_PAUSE;
        loop {
            if let Some(end) = self.end()? {
                return Ok(end);
            }
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0634: std waits for a process without a limit or not at all"
            )]
            std::thread::sleep(pause.min(self.until_next_look()));
            pause = (pause * 2).min(EXIT_POLL);
        }
    }

    /// What is left of its limit.
    fn left(&self) -> Option<Duration> {
        self.deadline
            .map(|deadline| deadline.saturating_duration_since(Instant::now()))
    }

    /// How long to wait before the next [`Self::end`].
    fn until_next_look(&self) -> Duration {
        self.left().map_or(EXIT_POLL, |left| left.min(EXIT_POLL))
    }

    /// Ends the command and what it started.
    fn stop(&mut self) {
        if let Some(tree) = self.tree.take() {
            tree.end(&mut self.child);
        } else {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        self.is_running = false;
    }
}

/// Whether the Ctrl-C the user stops this process by ended a command with `status`: it reaches every
/// process of a terminal, and this one may hear of it after the command's end.
fn is_of_ctrl_c(status: ExitStatus) -> bool {
    /// How long this process has to hear of it.
    const HEARD_WITHIN: Duration = Duration::from_millis(200);

    #[cfg(unix)]
    let is_its_end = std::os::unix::process::ExitStatusExt::signal(&status)
        == Some(rustix::process::Signal::INT.as_raw());
    #[cfg(windows)]
    let is_its_end = status.code() == Some(CONTROL_C_EXIT);
    let since = Instant::now();
    while is_its_end && !interrupt::is_set() && since.elapsed() < HEARD_WITHIN {
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0634: a signal that ended the command may come here later, and nothing says that none will"
        )]
        std::thread::sleep(Duration::from_millis(5));
    }
    is_its_end && interrupt::is_set()
}

impl Drop for ProcessTree {
    fn drop(&mut self) {
        if self.is_running {
            self.stop();
        }
    }
}

/// Runs `command`, handing `each` what it and what it starts write, standard output and error
/// merged in the order they were written, and stops it once it has run for `limit` or `stop` says so.
///
/// A process the command left behind, which holds its output open, holds the run for
/// [`OUTPUT_GRACE`] at most.
pub(crate) fn follow(
    mut command: Command,
    limit: Option<Duration>,
    stop: &Stop,
    each: impl FnMut(&[u8]),
) -> io::Result<End> {
    let (output, input) = io::pipe()?;
    // The command goes with the write end it holds once it is started: the pipe ends once the
    // processes that write to it did.
    command.stdout(input.try_clone()?).stderr(input);
    follow_pipe(ProcessTree::spawn(command, limit, stop)?, output, each)
}

/// Runs `command` until `stop`, handing `each` its standard output; its standard error goes where
/// this process's does, so a cargo that builds shows its progress.
///
/// It is of the terminal's foreground group, where it may ask for a password. One that newer work may
/// take the place of is not: all it started must be gone before the next one starts, or a compiler
/// left behind writes over what the next one made.
pub(crate) fn follow_stdout(
    mut command: Command,
    stop: &Stop,
    each: impl FnMut(&[u8]),
) -> io::Result<End> {
    let (output, input) = io::pipe()?;
    command.stdout(input);
    let group = if stop.is_supersedable() {
        Group::Own
    } else {
        Group::Foreground
    };
    let tree = ProcessTree::spawn_in(group, command, None, stop)?;
    follow_pipe(tree, output, each)
}

/// Reads `output`, which `tree` alone writes to, until the run's end.
fn follow_pipe(
    mut tree: ProcessTree,
    output: PipeReader,
    mut each: impl FnMut(&[u8]),
) -> io::Result<End> {
    let chunks = read_chunks(output)?;
    let mut ended: Option<(End, Instant)> = None;
    let mut after_end = 0;
    loop {
        if ended.is_none() {
            ended = tree.end()?.map(|end| (end, Instant::now() + OUTPUT_GRACE));
        }
        let wait = match &ended {
            Some((_, grace)) => grace.saturating_duration_since(Instant::now()),
            None => tree.until_next_look(),
        };
        match chunks.recv_timeout(wait) {
            Ok(chunk) => {
                each(&chunk);
                if ended.is_some() {
                    after_end += chunk.len();
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) if ended.is_some() => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
        // A process the command left behind may write without end: the run ends without it, once
        // what the command itself wrote is read.
        if after_end > OUTPUT_IN_FLIGHT {
            break;
        }
    }
    // The pipe ends before its command does where the command closes its output.
    ended.map_or_else(|| tree.wait(), |(end, _)| Ok(end))
}

/// Read `output` on a thread of its own, which ends with the pipe or once nobody takes its chunks.
fn read_chunks(mut output: PipeReader) -> io::Result<Receiver<Vec<u8>>> {
    let (sender, chunks) = mpsc::sync_channel(CHUNKS_WAITING);
    std::thread::Builder::new()
        .name("flui-command-output".to_owned())
        .spawn(move || {
            let mut chunk = [0_u8; READ_CHUNK];
            loop {
                match output.read(&mut chunk) {
                    Err(error) if error.kind() == ErrorKind::Interrupted => {}
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        if sender.send(chunk[..read].to_vec()).is_err() {
                            break;
                        }
                    }
                }
            }
        })?;
    Ok(chunks)
}

#[cfg(all(test, unix))]
pub(crate) mod tests {
    use super::{Command, Duration, End, Instant, ProcessTree, Stop, follow, follow_stdout};

    fn shell(script: &str) -> Command {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        command
    }

    /// Whether `process` runs: one that ended and nobody reaped, as in a container whose first process
    /// reaps none, does not.
    pub(crate) fn is_alive(process: &str) -> bool {
        let state = if cfg!(target_os = "linux") {
            // A slim container has no `ps`.
            let stat = std::fs::read_to_string(format!("/proc/{process}/stat")).unwrap_or_default();
            stat.rsplit_once(") ").map(|(_, state)| state.to_owned())
        } else {
            let listed = Command::new("ps")
                .args(["-o", "stat=", "-p", process])
                .output();
            let listed = listed.expect("the processes are listed").stdout;
            Some(String::from_utf8_lossy(&listed).trim().to_owned())
        };
        // `Z` waits to be reaped, and `X` is being reaped.
        state.is_some_and(|state| !state.is_empty() && !state.starts_with(['Z', 'X']))
    }

    /// A command past its limit ends with the process it started, and what both wrote before is
    /// read; one that ends by itself leaves its process running.
    #[test]
    fn a_stopped_command_takes_what_it_started_with_it() {
        for (script, limit, is_left) in [
            (
                "sleep 60 & echo $!; wait",
                Duration::from_millis(300),
                false,
            ),
            (
                "sleep 60 > /dev/null 2>&1 & echo $!",
                Duration::from_secs(60),
                true,
            ),
        ] {
            let started = Instant::now();
            let mut wrote = Vec::new();
            let end = follow(shell(script), Some(limit), &Stop::default(), |chunk| {
                wrote.extend(chunk);
            })
            .expect("the shell runs");
            assert!(started.elapsed() < Duration::from_secs(20), "{script}");
            assert_eq!(matches!(end, End::Ended(_)), is_left, "{script}: {end:?}");
            let process = String::from_utf8(wrote).expect("a process id");
            let process = process.trim();
            // A killed process is gone once init reaped it.
            let deadline = Instant::now() + Duration::from_secs(10);
            while !is_left && is_alive(process) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(is_alive(process), is_left, "{script}: process {process}");
            if is_left {
                let _ = Command::new("kill").arg(process).status();
            }
        }
    }

    /// A command that ended between two looks is not taken for one the terminal stopped, nor for a
    /// failure to look: its end is what the run tells.
    #[test]
    fn a_command_that_ended_since_the_last_look_wants_no_terminal() {
        let mut tree = ProcessTree::spawn(Command::new("true"), None, &Stop::default())
            .expect("BUG: `true` starts");
        tree.child.wait().expect("BUG: a child is waited for");

        assert!(!tree.wants_terminal());
        assert!(matches!(tree.wait(), Ok(End::Ended(status)) if status.success()));
    }

    /// A command the terminal stopped is ended, not waited for; one that ends by the signal Ctrl-C
    /// sends, where the user sent none, ended by itself.
    #[test]
    fn a_signal_the_user_did_not_send_does_not_end_the_run() {
        let run = |script: &str| {
            let started = Instant::now();
            let end = follow(
                shell(script),
                Some(Duration::from_secs(60)),
                &Stop::default(),
                |_| {},
            );
            assert!(started.elapsed() < Duration::from_secs(20), "{script}");
            end
        };
        for signal in ["TTIN", "TTOU"] {
            let end = run(&format!("kill -{signal} $$; sleep 60"));
            assert!(end.is_err(), "{signal}: {end:?}");
        }
        let end = run("kill -INT $$; sleep 60").expect("the shell runs");
        assert!(
            matches!(end, End::Ended(status) if !status.success()),
            "{end:?}"
        );
    }

    /// A build that newer work takes the place of ends with the compilers it started: one left behind
    /// would write over what the next build makes.
    #[test]
    fn a_superseded_build_takes_what_it_started_with_it() {
        let stop = Stop::supersedable();
        let mut started = Vec::new();
        let end = follow_stdout(shell("sleep 60 & echo $!; wait"), &stop, |chunk| {
            started.extend(chunk);
            stop.raise();
        })
        .expect("the shell runs");
        assert_eq!(end, End::Interrupted);
        let process = String::from_utf8(started).expect("a process id");
        let deadline = Instant::now() + Duration::from_secs(10);
        while is_alive(process.trim()) {
            assert!(Instant::now() < deadline, "process {process} is left");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// A command that closes its output and runs on is still stopped at its limit.
    #[test]
    fn a_limit_holds_for_a_command_that_closed_its_output() {
        let started = Instant::now();
        let end = follow(
            shell("exec > /dev/null 2>&1; sleep 60"),
            Some(Duration::from_millis(300)),
            &Stop::default(),
            |_| {},
        )
        .expect("the shell runs");
        assert_eq!(end, End::OverTime);
        assert!(started.elapsed() < Duration::from_secs(20));
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::{Command, Duration, End, Instant, Stop, follow};

    /// A command ends as it ended, with all it wrote; one past its limit is stopped.
    #[test]
    fn a_command_ends_by_itself_or_at_its_limit() {
        for (line, limit, is_stopped) in [
            ("echo written& exit 3", Duration::from_secs(60), false),
            (
                "echo written& ping -n 60 127.0.0.1 > nul",
                Duration::from_secs(1),
                true,
            ),
        ] {
            let started = Instant::now();
            let mut command = Command::new("cmd");
            command.args(["/d", "/c", line]);
            let mut wrote: Vec<u8> = Vec::new();
            let end = follow(command, Some(limit), &Stop::default(), |chunk| {
                wrote.extend(chunk);
            })
            .expect("cmd runs");
            assert!(started.elapsed() < Duration::from_secs(20), "{line}");
            assert_eq!(wrote, b"written\r\n", "{line}");
            match end {
                End::OverTime => assert!(is_stopped, "{line}"),
                End::Ended(status) => {
                    assert_eq!((status.code(), is_stopped), (Some(3), false), "{line}");
                }
                End::Interrupted => panic!("{line}: nobody interrupted it"),
            }
        }
    }
}
