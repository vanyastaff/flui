//! Staging an artifact in a scratch directory beside its output and
//! publishing it there by rename, so a build that fails, is cancelled or is
//! killed before the rename leaves the earlier output whole and never a
//! half-made one at the output path. The iOS packagers and the macOS bundle
//! stage through [`Staging`]: the tools they run write into its scratch, a
//! cancellation stops the running tool, and [`commit`] moves the staged
//! artifact over the output, keeping the earlier one until the move is done.

use std::ffi::OsString;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use crate::build::error::{BuildError, BuildResult};

/// The state of a [`Staging`]'s cancellation token: still running.
pub(crate) const RUNNING: u8 = 0;
/// Cancelled before publication: the next tool or [`commit`] refuses.
pub(crate) const CANCELLED: u8 = 1;
/// Publishing: a cancellation no longer applies.
pub(crate) const COMMITTING: u8 = 2;
/// How long one tool may run.
const TOOL_TIMEOUT: Duration = Duration::from_secs(300);

fn invalid(reason: impl Into<String>) -> BuildError {
    BuildError::invalid_config("staging", reason.into())
}

/// Cancels the token it holds when dropped, unless publication has begun:
/// held by the async waiter, so a dropped build cancels its worker.
pub(crate) struct CancelOnDrop(pub(crate) Arc<AtomicU8>);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        let _ = self
            .0
            .compare_exchange(RUNNING, CANCELLED, Ordering::AcqRel, Ordering::Acquire);
    }
}
/// Runs a tool in a [`Staging`]'s keeping, as [`Staging::command`] does: a
/// test answers in its place.
// Only the macOS bundle publication takes a tool this way.
#[cfg(any(target_os = "macos", test))]
pub(crate) type StagedTool<'a> =
    dyn FnMut(&mut Staging, &str, &[OsString]) -> BuildResult<Vec<u8>> + 'a;

/// A scratch directory beside an output, the tool running in it, and the
/// cancellation token the build shares with its waiter. Dropped, it removes
/// the scratch, unless a tool it could not stop may still use it.
pub(crate) struct Staging {
    scratch: Option<tempfile::TempDir>,
    child: Option<Child>,
    cancel: Arc<AtomicU8>,
    serial: usize,
}
impl Staging {
    /// A scratch directory in `parent`, the directory of the output.
    pub(crate) fn new(parent: &Path, cancel: Arc<AtomicU8>) -> BuildResult<Self> {
        Ok(Self {
            scratch: Some(
                tempfile::Builder::new()
                    .prefix(".flui-stage-")
                    .tempdir_in(parent)?,
            ),
            child: None,
            cancel,
            serial: 0,
        })
    }
    /// The scratch directory.
    pub(crate) fn path(&self) -> &Path {
        self.scratch
            .as_ref()
            .expect("BUG: work owns scratch until preservation")
            .path()
    }
    fn preserve(&mut self) -> PathBuf {
        self.scratch
            .take()
            .expect("BUG: preserve scratch once")
            .keep()
    }
    fn check_cancel(&self) -> BuildResult<()> {
        if self.cancel.load(Ordering::Acquire) == CANCELLED {
            Err(invalid("packaging cancelled before publication"))
        } else {
            Ok(())
        }
    }
    fn stop(&mut self) -> BuildResult<()> {
        let Some(child) = self.child.as_mut() else {
            return Ok(());
        };
        if child.try_wait()?.is_none() {
            // Even a failed kill can race normal exit. Only successful wait
            // proves the child no longer accesses scratch.
            if let Err(error) = child.kill() {
                if child.try_wait()?.is_none() {
                    return Err(error.into());
                }
            } else {
                child.wait()?;
            }
        }
        self.child = None;
        Ok(())
    }
    /// Run `program` with `args` in the scratch's keeping: its standard output,
    /// or [`BuildError::CommandFailed`] with what it wrote to standard error.
    ///
    /// # Errors
    ///
    /// The build was cancelled, the tool cannot start, fails or exceeds its
    /// deadline.
    pub(crate) fn command(&mut self, program: &str, args: &[OsString]) -> BuildResult<Vec<u8>> {
        self.command_with_timeout(program, args, TOOL_TIMEOUT)
    }
    fn command_with_timeout(
        &mut self,
        program: &str,
        args: &[OsString],
        timeout: Duration,
    ) -> BuildResult<Vec<u8>> {
        self.check_cancel()?;
        self.serial += 1;
        let out = self.path().join(format!("stdout-{}", self.serial));
        let err = self.path().join(format!("stderr-{}", self.serial));
        self.child = Some(
            Command::new(program)
                .args(args)
                .stdin(Stdio::null())
                .stdout(File::create(&out)?)
                .stderr(File::create(&err)?)
                .spawn()?,
        );
        let started = Instant::now();
        let status = loop {
            if let Some(status) = self
                .child
                .as_mut()
                .expect("BUG: child installed")
                .try_wait()?
            {
                break status;
            }
            if self.cancel.load(Ordering::Acquire) == CANCELLED || started.elapsed() >= timeout {
                self.stop()?;
                return Err(invalid(format!(
                    "{program} cancelled or exceeded tool deadline"
                )));
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        self.child = None;
        if !status.success() {
            return Err(BuildError::CommandFailed {
                command: program.into(),
                exit_code: status.code().unwrap_or(-1),
                stderr: String::from_utf8_lossy(&fs::read(err)?).into_owned(),
            });
        }
        self.check_cancel()?;
        Ok(fs::read(out)?)
    }
}
impl Drop for Staging {
    fn drop(&mut self) {
        if self.child.is_some() && self.stop().is_err() {
            let path = self.preserve();
            // Cleanup uncertainty must never delete files a surviving child can
            // still access, including when the worker itself unwinds.
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0287: Staging::drop reports unconfirmed cleanup without unwinding further"
            )]
            if let Err(payload) = std::panic::catch_unwind(|| {
                let _ = crate::ui::error(format!(
                    "child termination unconfirmed; retained the staging scratch at {}",
                    path.display()
                ));
            }) {
                // Destroyed under containment, as `flui_foundation::panic::
                // discard_payload` does (ADR-0281).
                let mut pending = Some(payload);
                while let Some(payload) = pending.take() {
                    #[expect(
                        clippy::disallowed_methods,
                        reason = "ADR-0287: a payload's drop runs contained inside Staging::drop"
                    )]
                    if let Err(next) =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(payload)))
                    {
                        pending = Some(next);
                    }
                }
            }
        }
    }
}
/// Refuse an output path that is a symbolic link or a file: what is published
/// there replaces a directory or nothing.
pub(crate) fn no_symlink_destination(path: &Path) -> BuildResult<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(invalid(format!(
            "the output {} must not be a symbolic link",
            path.display()
        ))),
        Ok(meta) if !meta.is_dir() => Err(invalid(format!(
            "the existing output {} is not a directory",
            path.display()
        ))),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}
/// Publish `staged` at `final_path` by rename, unless the build was
/// cancelled first; once it begins, no cancellation applies.
///
/// # Errors
///
/// The build was cancelled, `final_path` is a link or a file, or a rename
/// fails (the earlier output is put back, or kept in the scratch when that
/// fails too).
pub(crate) fn commit(work: &mut Staging, staged: &Path, final_path: &Path) -> BuildResult<()> {
    work.check_cancel()?;
    no_symlink_destination(final_path)?;
    work.cancel
        .compare_exchange(RUNNING, COMMITTING, Ordering::AcqRel, Ordering::Acquire)
        .map_err(|_| invalid("packaging cancelled before publication"))?;
    // No await/cancellation point after commit wins.
    publish(work, staged, final_path, |from, to| fs::rename(from, to))
}
fn publish(
    work: &mut Staging,
    staged: &Path,
    destination: &Path,
    mut rename: impl FnMut(&Path, &Path) -> std::io::Result<()>,
) -> BuildResult<()> {
    let backup = work.path().join("previous-output");
    let existed = destination.exists();
    if existed {
        rename(destination, &backup)?;
    }
    if let Err(error) = rename(staged, destination) {
        if existed && let Err(rollback) = rename(&backup, destination) {
            let retained = work.preserve();
            return Err(invalid(format!(
                "publication failed: {error}; rollback failed: {rollback}; previous output retained at {}",
                retained.join("previous-output").display()
            )));
        }
        return Err(error.into());
    }
    Ok(())
}
/// The bytes of every file under `path`, refused when it holds a symbolic
/// link.
///
/// # Errors
///
/// A link under `path`, or an entry that cannot be read.
pub(crate) fn size(path: &Path) -> BuildResult<u64> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() {
        return Err(invalid(format!(
            "the staged output holds a symbolic link at {}",
            path.display()
        )));
    }
    if metadata.is_file() {
        return Ok(metadata.len());
    }
    fs::read_dir(path)?.try_fold(0u64, |total, entry| Ok(total + size(&entry?.path())?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token() -> Arc<AtomicU8> {
        Arc::new(AtomicU8::new(RUNNING))
    }

    #[test]
    fn publication_rolls_back_and_retains_backup_when_rollback_fails() {
        for rollback_fails in [false, true] {
            let dir = tempfile::tempdir().expect("temp");
            let output = dir.path().join("flui.xcframework");
            fs::create_dir(&output).expect("old");
            fs::write(output.join("sentinel"), "old").expect("sentinel");
            let mut work = Staging::new(dir.path(), token()).expect("work");
            let scratch = work.path().to_path_buf();
            let staged = scratch.join("new");
            fs::create_dir(&staged).expect("new");
            let mut calls = 0;
            let error = publish(&mut work, &staged, &output, |from, to| {
                calls += 1;
                if calls == 2 || (calls == 3 && rollback_fails) {
                    Err(std::io::Error::other("injected rename failure"))
                } else {
                    fs::rename(from, to)
                }
            })
            .expect_err("publication failure");
            drop(work);
            if rollback_fails {
                assert!(error.to_string().contains(scratch.to_str().expect("path")));
                assert_eq!(
                    fs::read(scratch.join("previous-output/sentinel")).expect("retained backup"),
                    b"old"
                );
                fs::remove_dir_all(scratch).expect("test cleanup");
            } else {
                assert_eq!(
                    fs::read(output.join("sentinel")).expect("restored old"),
                    b"old"
                );
                assert!(!scratch.exists());
            }
        }
    }
    #[test]
    fn cancelled_before_commit_preserves_destination() {
        let dir = tempfile::tempdir().expect("temp");
        let output = dir.path().join("flui.xcframework");
        fs::create_dir(&output).expect("output");
        fs::write(output.join("sentinel"), "old").expect("sentinel");
        let state = token();
        let mut work = Staging::new(dir.path(), Arc::clone(&state)).expect("work");
        let staged = work.path().join("new");
        fs::create_dir(&staged).expect("new");
        drop(CancelOnDrop(state));
        assert!(commit(&mut work, &staged, &output).is_err());
        assert_eq!(
            fs::read(output.join("sentinel")).expect("old output"),
            b"old"
        );
        let state = token();
        state.store(COMMITTING, Ordering::Release);
        drop(CancelOnDrop(Arc::clone(&state)));
        assert_eq!(state.load(Ordering::Acquire), COMMITTING);
    }
}
