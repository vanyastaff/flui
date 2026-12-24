//! A command started with everything it starts in its turn, which end together: when the
//! [`Tree`] drops, and when the process goes without dropping it, killed included.
//!
//! - **Windows** puts them in a kill-on-close job, whose handle the system closes with the
//!   process that started them.
//! - **Unix** has no such object, and a parent-death signal, which Linux alone has, reaches the
//!   child and nothing it started. So a small process of the system's shell, the *keeper*, leads a
//!   group of its own that the child joins, and waits for the end of a pipe only this process holds
//!   the other end of. The system closes that end with this process, and the keeper then
//!   kills its group.
//!
//! The group's id is the keeper's, which no other process can have while the keeper is not reaped:
//! a signal to the group reaches nothing but the group, whether or not the child still runs. The
//! keeper is started first, so no moment is left at which a child runs with nobody to end it. A
//! process that leaves the group (a daemon in a session of its own, as `adb`'s server) is let go.
//! A keeper that something else killed no longer ends the group with this process, and
//! [`Tree::end`] still does while the child runs.

use std::io;
use std::process::{Child, Command};

/// What a started process and its descendants are held by: see the [module docs](self). Dropped, it
/// ends them.
#[derive(Debug)]
#[must_use = "a tree that is dropped ends what it holds"]
pub struct Tree {
    #[cfg(windows)]
    job: crate::lane::windows::job::KillOnCloseJob,
    /// `None` once the tree was ended or let go.
    #[cfg(unix)]
    keeper: Option<Child>,
}

/// Why [`spawn`] left nothing running.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum NotStarted {
    /// The program cannot be started: it is not installed, or not on the `PATH`.
    #[error("the program could not be started: {0}")]
    Program(#[source] io::Error),
    /// Nothing would have ended it with this process, so it was not left to run. It may have begun.
    #[error("nothing would end the program with this process: {0}")]
    Kept(#[source] io::Error),
}

impl From<NotStarted> for io::Error {
    fn from(why: NotStarted) -> Self {
        match why {
            NotStarted::Program(error) | NotStarted::Kept(error) => error,
        }
    }
}

/// Start `command` in a tree of its own, which replaces the process group (Unix) and the creation
/// flags (Windows) `command` was given. The child is the caller's to wait for, as any other. A target
/// that is neither Unix nor Windows has nothing to hold a tree by, and there only the child is started.
///
/// # Errors
///
/// When it cannot be started, or nothing would end it with this process.
pub fn spawn(command: &mut Command) -> Result<(Child, Tree), NotStarted> {
    #[cfg(windows)]
    {
        use crate::error::Error;
        use crate::lane::windows::job::{KillOnCloseJob, SuspendedChild};

        let io = |error| match error {
            Error::Io(error) => error,
            other => io::Error::other(other),
        };
        // The process joins the job before its first instruction: nothing it starts escapes.
        let job = KillOnCloseJob::try_new().map_err(|error| NotStarted::Kept(io(error)))?;
        let child = job
            .spawn_suspended(command)
            .and_then(SuspendedChild::resume)
            .map_err(|error| NotStarted::Program(io(error)))?;
        Ok((child, Tree { job }))
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;

        let keeper = start_keeper().map_err(NotStarted::Kept)?;
        let group = rustix::process::Pid::from_child(&keeper);
        let mut tree = Tree {
            keeper: Some(keeper),
        };
        let mut child = command
            .process_group(group.as_raw_nonzero().get())
            .spawn()
            .map_err(NotStarted::Program)?;
        if !tree.is_kept() {
            // A group whose leader ended can still be joined.
            let _ = child.kill();
            let _ = child.wait();
            return Err(NotStarted::Kept(io::Error::other(
                "/bin/sh ended as it started, and it ends a command with this process",
            )));
        }
        Ok((child, tree))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let child = command.spawn().map_err(NotStarted::Program)?;
        Ok((child, Tree {}))
    }
}

impl Tree {
    /// End the tree and `child`, the one it was started with, and reap `child`.
    pub fn end(self, child: &mut Child) {
        #[cfg(unix)]
        self.end_group_of(child);
        drop(self);
        // Itself too: it may have left its group. One the process reaped by itself, as it does with
        // `SIGCHLD` ignored, left its id for others to take, and is not killed.
        if matches!(child.try_wait(), Ok(None)) {
            let _ = child.kill();
        }
        let _ = child.wait();
    }

    /// Let what is left of the tree go on without this process: a tool that finished its work leaves
    /// what it started for the next call.
    pub fn release(self) {
        #[cfg(windows)]
        if let Err(error) = self.job.release() {
            tracing::debug!(%error, "what the command left behind ends with it");
        }
        #[cfg(unix)]
        {
            let mut tree = self;
            if let Some(mut keeper) = tree.keeper.take() {
                let _ = keeper.kill();
                let _ = keeper.wait();
            }
        }
    }
}

#[cfg(unix)]
impl Tree {
    /// End the group while `child` is in it, whether or not the keeper runs: a child that is not
    /// reaped holds the group's id.
    fn end_group_of(&self, child: &mut Child) {
        use rustix::process::{Pid, Signal, getpgid, kill_process_group};

        let Some(keeper) = &self.keeper else {
            return;
        };
        let group = Pid::from_child(keeper);
        if matches!(child.try_wait(), Ok(None))
            && getpgid(Some(Pid::from_child(child))) == Ok(group)
        {
            let _ = kill_process_group(group, Signal::KILL);
        }
    }

    /// Whether the keeper runs. One that something else ended, or reaped, left the group's id for
    /// others to take.
    fn is_kept(&mut self) -> bool {
        self.keeper
            .as_mut()
            .is_some_and(|keeper| matches!(keeper.try_wait(), Ok(None)))
    }
}

#[cfg(unix)]
impl Drop for Tree {
    fn drop(&mut self) {
        let is_kept = self.is_kept();
        let Some(mut keeper) = self.keeper.take() else {
            return;
        };
        if is_kept {
            let group = rustix::process::Pid::from_child(&keeper);
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        }
        let _ = keeper.wait();
    }
}

/// Start the keeper, which leads a process group of its own.
#[cfg(unix)]
fn start_keeper() -> io::Result<Child> {
    use std::os::unix::process::CommandExt as _;
    use std::process::Stdio;

    /// It reads to the pipe's end, then kills its group and itself, deaf to what a terminal or a
    /// member of the group (`kill 0`) sends to all of it.
    const KEEP: &str = "trap '' HUP INT QUIT PIPE ALRM TERM USR1 USR2 TSTP TTIN TTOU; \
                        while read -r _; do :; done; kill -KILL 0";

    Command::new("/bin/sh")
        .args(["-c", KEEP])
        .env_clear()
        // It outlives directories the driver removes.
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|error| {
            io::Error::other(
                format!("could not start /bin/sh, which ends a command with this process: {error}"),
            )
        })
}
