//! A process the driver started with everything it starts in its turn, which end together: when the
//! [`Tree`] drops, and when the driver's process goes without dropping it, killed included.
//!
//! - **Windows** puts them in a kill-on-close job, whose handle the system closes with the
//!   driver's process.
//! - **Unix** has no such object, and a parent-death signal, which Linux alone has, reaches the
//!   child and nothing it started. So a small process of the system's shell, the *keeper*, leads a
//!   group of its own that the child joins, and waits for the end of a pipe only the driver holds
//!   the other end of. The system closes that end with the driver's process, and the keeper then
//!   kills its group.
//!
//! The group's id is the keeper's, which no other process can have while the keeper is not reaped:
//! a signal to the group reaches nothing but the group, whether or not the child still runs. The
//! keeper is started first, so no moment is left at which a child runs with nobody to end it. A
//! process that leaves the group (a daemon in a session of its own, as `adb`'s server) is let go.

use std::io;
use std::process::{Child, Command};

/// What a started process and its descendants are held by: see the [module docs](self).
#[derive(Debug)]
pub(crate) struct Tree {
    #[cfg(windows)]
    job: crate::lane::windows::job::KillOnCloseJob,
    /// `None` once the tree was ended or let go.
    #[cfg(unix)]
    keeper: Option<Child>,
}

/// Why [`spawn`] left nothing running.
#[derive(Debug)]
pub(crate) enum NotStarted {
    /// The program cannot be started: it is not installed, or not on the `PATH`.
    Program(io::Error),
    /// Nothing would have ended it with the driver, so it was not left to run. It may have begun.
    Kept(io::Error),
}

impl From<NotStarted> for io::Error {
    fn from(why: NotStarted) -> Self {
        match why {
            NotStarted::Program(error) | NotStarted::Kept(error) => error,
        }
    }
}

/// Start `command` in a tree of its own.
///
/// # Errors
///
/// When it cannot be started, or nothing would end it with the driver.
pub(crate) fn spawn(command: &mut Command) -> Result<(Child, Tree), NotStarted> {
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
                "/bin/sh ended as it started, and it ends an app with its driver",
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
    /// Let what is left of the tree go on without the driver: a tool that finished its work leaves
    /// what it started for the next call.
    pub(crate) fn release(self) {
        #[cfg(windows)]
        // Refused, the tree ends as its handle closes, which is all a caller could do.
        let _ = self.job.release();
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
                format!("could not start /bin/sh, which ends an app with its driver: {error}"),
            )
        })
}
