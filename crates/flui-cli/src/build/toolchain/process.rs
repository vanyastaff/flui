//! Streaming execution of a platform build tool.
//!
//! Gradle, `wasm-pack`, `xcodebuild`, `cargo ndk` and `adb` print their own
//! progress; the builders let that output through to the terminal and only
//! care whether the tool succeeded; [`run_captured`] keeps a tool silent unless
//! it fails. Contrast [`crate::proc`], which captures
//! the output of short probes under a deadline, and [`super::cargo`], which
//! reads cargo's JSON protocol line by line.
//!
//! # What a cancelled build stops
//!
//! A build is cancelled two ways: its future is dropped, or the user presses
//! Ctrl-C.
//!
//! - **Windows.** The tool runs in a kill-on-close job, which it joins before
//!   its first instruction, so everything it starts is in the job. A dropped
//!   future, and `flui` ending however it ends, close the job and end the
//!   whole tree. A tool that exits on its own releases the job first, so what
//!   it left running for the next build (a Gradle daemon) keeps running.
//! - **Unix.** The tool stays in the terminal's foreground process group, so
//!   Ctrl-C reaches `flui`, the tool and everything the tool started at once.
//!   A dropped future kills the tool itself and leaves the processes it
//!   started. A process group of the tool's own would let a dropped future
//!   reach them, and would take the tool out of the foreground group Ctrl-C
//!   reaches, the cancellation that matters there. An iOS run asked to stop
//!   is the one production path that drops this future: after Ctrl-C, or
//!   `SIGTERM`, which reaches `flui` alone and leaves the processes the tool
//!   started to finish.

use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;

use crate::build::error::{BuildError, BuildResult};
use crate::build::toolchain::not_started;

/// Run `command` to completion with the terminal as its stdout and stderr.
///
/// What a cancellation stops is the [module's](self) contract.
///
/// # Errors
///
/// The tool is not there or cannot be started ([`not_started`]), or exits
/// with a non-zero status (`BuildError::CommandFailed`).
pub(crate) async fn run(command: &mut Command) -> BuildResult<()> {
    let std = command.as_std();
    let program = std.get_program().to_owned();
    let rendered = std::iter::once(std.get_program())
        .chain(std.get_args())
        .map(|part| part.to_string_lossy())
        .collect::<Vec<_>>()
        .join(" ");
    match std.get_current_dir() {
        Some(dir) => crate::ui::debug(format!("running in {}: {rendered}", dir.display())),
        None => crate::ui::debug(format!("running: {rendered}")),
    }
    let failed_to_start = |error: String| not_started(&program, rendered.clone(), error);

    command
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    #[cfg(windows)]
    let status = in_job::status(command.as_std_mut())
        .await
        .map_err(failed_to_start)?;
    #[cfg(not(windows))]
    let status = command
        .kill_on_drop(true)
        .status()
        .await
        .map_err(|error| failed_to_start(error.to_string()))?;

    if status.success() {
        Ok(())
    } else {
        Err(BuildError::CommandFailed {
            command: rendered,
            exit_code: status.code().unwrap_or(-1),
            stderr: "see the tool's output above".to_string(),
        })
    }
}

/// Run `program` with `args` under `deadline`, its output kept from the
/// terminal: a tool that reports nothing the user acts on, or on a stdout
/// `--json` owns. A failure is reported as `shown`, with what the tool
/// printed on either stream, `secret` cut from it wherever the tool echoed it.
///
/// # Errors
///
/// The tool is not there, cannot start or runs past the deadline
/// ([`not_started`]), or fails ([`BuildError::CommandFailed`]).
pub(crate) fn run_captured(
    program: &Path,
    args: &[OsString],
    shown: &str,
    secret: Option<&OsStr>,
    deadline: Duration,
) -> BuildResult<()> {
    crate::ui::debug(format!("running: {shown}"));
    let output =
        crate::proc::output_with_timeout(std::process::Command::new(program).args(args), deadline)
            .map_err(|error| not_started(program, shown, error))?;
    if output.status.success() {
        return Ok(());
    }
    let mut printed = [output.stdout, output.stderr]
        .iter()
        .map(|stream| String::from_utf8_lossy(stream).trim().to_owned())
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    if let Some(secret) = secret.map(OsStr::to_string_lossy)
        && !secret.is_empty()
    {
        printed = printed.replace(secret.as_ref(), "<password>");
    }
    Err(BuildError::CommandFailed {
        command: shown.to_owned(),
        exit_code: output.status.code().unwrap_or(-1),
        stderr: printed,
    })
}

/// `program` and `args` as one line, for a message.
pub(crate) fn rendered(program: &Path, args: &[OsString]) -> String {
    std::iter::once(program.as_os_str())
        .chain(args.iter().map(OsString::as_os_str))
        .map(OsStr::to_string_lossy)
        .collect::<Vec<_>>()
        .join(" ")
}

/// The Windows half of [`run`]: the tool in a kill-on-close job.
#[cfg(windows)]
mod in_job {
    use std::process::{Command, ExitStatus};

    use flui_driver::lane::windows::job::KillOnCloseJob;

    /// Start `command` in a fresh job and wait for it on a blocking thread.
    /// Dropped before the tool exits, the job closes and ends every process
    /// in it; after the tool exits, the job is released instead.
    pub(super) async fn status(command: &mut Command) -> Result<ExitStatus, String> {
        let job = KillOnCloseJob::try_new().map_err(|error| error.to_string())?;
        let mut child = job
            .spawn_suspended(command)
            .and_then(flui_driver::lane::windows::job::SuspendedChild::resume)
            .map_err(|error| error.to_string())?;
        let status = tokio::task::spawn_blocking(move || child.wait())
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())?;
        if let Err(error) = job.release() {
            crate::ui::debug(format!(
                "the build tool's job could not be released, so what it left running ended: {error}"
            ));
        }
        Ok(status)
    }
}

// Ported from the former flui-build crate (#1224). `/proc` makes this Linux
// only; on Unix a dropped future ends the direct child (`kill_on_drop`).
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    use std::fs;
    use std::path::Path;
    use std::time::{Duration, Instant};
    use tokio::task::JoinHandle;

    /// Writes its own PID to `$1`, then becomes a `sleep` the test can watch.
    const CHILD_PID_SCRIPT: &str = "printf '%s\\n' \"$$\" > \"$1\"; exec sleep 60";
    const POLL_INTERVAL: Duration = Duration::from_millis(10);
    const POLL_TIMEOUT: Duration = Duration::from_secs(2);

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct ProcessSnapshot {
        starttime_ticks: u64,
        state: char,
    }

    /// A tool that is not there is named as missing, and one that is there and
    /// does not start is told by the command as it was shown: neither holds
    /// the secret.
    #[test]
    fn a_tool_that_cannot_start_is_told_by_its_shown_command() {
        use std::os::unix::fs::PermissionsExt as _;

        let start = |tool: &Path| {
            run_captured(
                tool,
                &["hunter2".into()],
                "signer <password>",
                Some(OsStr::new("hunter2")),
                Duration::from_secs(5),
            )
            .expect_err("the tool does not start")
        };
        let missing = start(Path::new("/nonexistent/signer"));
        assert!(
            matches!(&missing, BuildError::ToolNotFound { tool, .. } if tool == "/nonexistent/signer"),
            "{missing:?}"
        );
        assert!(!missing.to_string().contains("hunter2"), "{missing}");

        let signer = tempfile::NamedTempFile::new()
            .expect("a tool")
            .into_temp_path();
        std::fs::write(&signer, "#!/nonexistent/interpreter\n").expect("its text");
        std::fs::set_permissions(&signer, std::fs::Permissions::from_mode(0o755))
            .expect("its mode");
        let refused = start(&signer);
        let BuildError::CommandFailed {
            command,
            exit_code: -1,
            stderr,
        } = refused
        else {
            panic!("the tool is there: {refused:?}");
        };
        assert_eq!(command, "signer <password>");
        assert!(!stderr.contains("hunter2"), "{stderr}");
    }

    /// A tool that fails is told with what it printed on either stream, the
    /// secret cut from it, and with its exit code.
    #[test]
    fn a_tool_that_fails_is_told_with_all_it_printed() {
        let refused = run_captured(
            Path::new("/bin/sh"),
            &[
                "-c".into(),
                "echo reading hunter2; echo refused >&2; exit 3".into(),
            ],
            "signer <password>",
            Some(OsStr::new("hunter2")),
            Duration::from_secs(5),
        );
        let Err(BuildError::CommandFailed {
            exit_code: 3,
            stderr,
            ..
        }) = refused
        else {
            panic!("the tool failed: {refused:?}");
        };
        assert_eq!(stderr, "reading <password>\nrefused");
    }

    #[tokio::test]
    async fn dropping_the_run_future_kills_the_child() {
        let temp_dir = tempfile::tempdir().expect("temporary directory");
        let pid_file = temp_dir.path().join("run.pid");
        let pid_file_arg = pid_file.to_string_lossy().into_owned();
        let mut task = tokio::spawn(async move {
            run(Command::new("sh").args(["-c", CHILD_PID_SCRIPT, "sh", &pid_file_arg])).await
        });

        let child_pid = wait_for_child_pid(&pid_file, &mut task).await;
        let before = process_snapshot(child_pid)
            .expect("child process disappeared before its cancellation could be observed");

        task.abort();
        let Err(join_error) = task.await else {
            panic!("the long-running command unexpectedly completed");
        };
        assert!(
            join_error.is_cancelled(),
            "cancelling the task must abort it"
        );

        let deadline = Instant::now() + POLL_TIMEOUT;
        loop {
            match process_snapshot(child_pid) {
                None => return,
                Some(now) if now.starttime_ticks != before.starttime_ticks || now.state == 'Z' => {
                    return;
                }
                Some(_) if Instant::now() >= deadline => {
                    cleanup_child(child_pid, before.starttime_ticks);
                    panic!("child process {child_pid} remained live after task cancellation");
                }
                Some(_) => tokio::time::sleep(POLL_INTERVAL).await,
            }
        }
    }

    async fn wait_for_child_pid<T: Send + 'static>(
        pid_file: &Path,
        task: &mut JoinHandle<T>,
    ) -> u32 {
        let deadline = Instant::now() + POLL_TIMEOUT;
        loop {
            if let Ok(contents) = fs::read_to_string(pid_file) {
                return contents
                    .trim()
                    .parse()
                    .expect("child PID file must contain a valid PID");
            }
            if Instant::now() >= deadline {
                task.abort();
                let _ = task.await;
                panic!("child process did not write its PID before the timeout");
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    fn process_snapshot(pid: u32) -> Option<ProcessSnapshot> {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let (_, fields) = stat.rsplit_once(')')?;
        let mut fields = fields.split_whitespace();
        let state = fields.next()?.chars().next()?;
        let starttime_ticks = fields.nth(18)?.parse().ok()?;
        Some(ProcessSnapshot {
            starttime_ticks,
            state,
        })
    }

    fn cleanup_child(pid: u32, expected_starttime_ticks: u64) {
        if process_snapshot(pid).is_some_and(|s| s.starttime_ticks == expected_starttime_ticks) {
            let _ = std::process::Command::new("kill")
                .args(["-KILL", &pid.to_string()])
                .status();
        }
    }
}

/// What a build tool started, on both sides of its end: a grandchild that
/// appends a line to a file every second, for fifteen seconds, shows whether
/// it still runs by whether the file grows.
#[cfg(all(test, any(unix, windows)))]
mod tree {
    use super::*;
    use crate::hold::hold_for;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    /// Longer than the grandchild's first beat takes on a loaded runner.
    const FIRST_BEAT: Duration = Duration::from_secs(10);
    /// Long enough for two beats.
    const WATCH: Duration = Duration::from_millis(2_500);

    /// A parent that starts the beating grandchild in the background, then
    /// exits at once (`linger` false) or waits a minute (`linger` true).
    fn parent(dir: &Path, beat: &Path, linger: bool) -> Command {
        #[cfg(unix)]
        {
            let _ = dir;
            let tail = if linger { "sleep 60" } else { "exit 0" };
            let script = format!(
                "(i=0; while [ $i -lt 15 ] && [ -e \"$1.run\" ]; do echo x >> \"$1\"; sleep 1; i=$((i+1)); done) & {tail}"
            );
            let mut command = Command::new("sh");
            command.args(["-c", &script, "sh"]).arg(beat);
            command
        }
        #[cfg(windows)]
        {
            let grandchild = dir.join("grandchild.cmd");
            fs::write(
                &grandchild,
                "@echo off\r\nfor /l %%i in (1,1,15) do (\r\n  if not exist \"%~1.run\" exit /b\r\n  echo x>>\"%~1\"\r\n  ping -n 2 127.0.0.1 >nul\r\n)\r\n",
            )
            .expect("grandchild script");
            let tail = if linger {
                "ping -n 60 127.0.0.1 >nul"
            } else {
                "exit /b 0"
            };
            let parent = dir.join("parent.cmd");
            fs::write(
                &parent,
                format!(
                    "@echo off\r\nstart \"\" /b cmd /c \"\"%~dp0grandchild.cmd\" \"%~1\"\"\r\n{tail}\r\n"
                ),
            )
            .expect("parent script");
            let mut command = Command::new("cmd");
            command.arg("/c").arg(&parent).arg(beat);
            command
        }
    }

    fn size(path: &Path) -> u64 {
        fs::metadata(path).map_or(0, |metadata| metadata.len())
    }

    async fn first_beat(beat: &Path) {
        let deadline = Instant::now() + FIRST_BEAT;
        while size(beat) == 0 {
            assert!(Instant::now() < deadline, "the grandchild never beat");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn still_beats(beat: &Path) -> bool {
        let before = size(beat);
        tokio::time::sleep(WATCH).await;
        size(beat) > before
    }

    /// The beat file, and its `.run` flag, which the grandchild checks before
    /// each beat: dropping the guard removes the flag, so a grandchild a
    /// test left running stops before its temporary directory goes.
    struct Beat {
        path: PathBuf,
        flag: PathBuf,
    }

    impl Beat {
        fn new(dir: &tempfile::TempDir) -> Self {
            let path = dir.path().join("beat");
            let flag = dir.path().join("beat.run");
            fs::write(&flag, b"").expect("run flag");
            Self { path, flag }
        }
    }

    impl Drop for Beat {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.flag);
            // One beat interval: a grandchild between its check and its
            // write finishes that write before the directory is removed.
            hold_for(Duration::from_millis(1_200));
        }
    }

    #[tokio::test]
    async fn a_tool_that_exits_leaves_what_it_started_running() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let beat = Beat::new(&dir);
        run(&mut parent(dir.path(), &beat.path, false))
            .await
            .expect("the parent exits 0");
        first_beat(&beat.path).await;
        assert!(
            still_beats(&beat.path).await,
            "a tool that finished must not take what it started with it"
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn cancelling_ends_what_the_tool_started() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let beat = Beat::new(&dir);
        let mut command = parent(dir.path(), &beat.path, true);
        let task = tokio::spawn(async move { run(&mut command).await });
        first_beat(&beat.path).await;
        task.abort();
        let Err(join_error) = task.await else {
            panic!("the lingering parent unexpectedly completed");
        };
        assert!(
            join_error.is_cancelled(),
            "cancelling the task must abort it"
        );
        // A beat already under way may still land after the job closed.
        tokio::time::sleep(Duration::from_millis(1_500)).await;
        assert!(
            !still_beats(&beat.path).await,
            "a cancelled build must end what its tool started"
        );
    }
}
