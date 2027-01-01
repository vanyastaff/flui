//! Building an artifact in a scratch directory beside its output and
//! publishing it there by rename, so a build that fails, is cancelled or is
//! killed leaves the earlier output whole and never a half-made one at the
//! output path. The iOS packagers, the macOS bundle and the Linux packages
//! build through a [`Publication`]: the tools they run ([`ToolRunner`])
//! write into its scratch, a [`CancelToken`] stops the running tool, and
//! [`Publication::publish`] moves the staged artifact over the output. One
//! rename replaces a file; a directory takes two, the earlier output kept in
//! the scratch between them.
//!
//! A build killed between those two leaves no output and the earlier one in
//! its scratch. Each scratch has a lock file beside it that its build holds
//! while it lives, so the next build of the same output tells an ended
//! build's scratch from a running one's: it puts the earlier output back when
//! none is at the output path, and removes the ended scratch.

use std::ffi::OsString;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use crate::build::error::{BuildError, BuildResult};
use crate::build::toolchain::not_started;

/// A [`CancelToken`]'s state: still running.
const RUNNING: u8 = 0;
/// Cancelled before publication: the next tool or the publication refuses.
const CANCELLED: u8 = 1;
/// Publishing: a cancellation no longer applies.
const PUBLISHING: u8 = 2;

/// How long one tool may run.
const TOOL_DEADLINE: Duration = Duration::from_secs(300);

/// What every scratch directory's name starts with, before the 16 hex
/// digits of its build and the file name of its output.
const SCRATCH_PREFIX: &str = ".flui-stage-";

/// A file in `parent` with the permissions a file made there gets, which a
/// file renamed over an output keeps: a temporary file is its owner's alone.
pub(crate) fn staged_file(parent: &Path) -> std::io::Result<tempfile::NamedTempFile> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o666))
            .tempfile_in(parent)
    }
    #[cfg(not(unix))]
    {
        tempfile::NamedTempFile::new_in(parent)
    }
}

/// The hex digits that tell one build's scratch from another's.
const BUILD_DIGITS: usize = 16;

/// The extension of the file a build holds locked beside its scratch.
const LOCK: &str = "lock";

/// The extension of that file before it is locked.
const PENDING: &str = "pending";

/// Where the earlier output waits in the scratch while the staged one
/// takes its place.
const PREVIOUS_OUTPUT: &str = "previous-output";

fn invalid(reason: impl Into<String>) -> BuildError {
    BuildError::invalid_config("staging", reason.into())
}

fn cancelled() -> BuildError {
    invalid("packaging cancelled before publication")
}

/// The cancellation a build shares with the async waiter that started it:
/// cancelled before the publication begins, it stops the running tool and
/// refuses the next one and the publication; once the publication begins,
/// a cancellation no longer applies.
#[derive(Debug, Clone, Default)]
pub(crate) struct CancelToken(Arc<AtomicU8>);

impl CancelToken {
    /// Cancel the build, unless its publication has begun.
    fn cancel(&self) {
        let _ = self
            .0
            .compare_exchange(RUNNING, CANCELLED, Ordering::AcqRel, Ordering::Acquire);
    }

    /// A guard that cancels the build when it is dropped: held by the async
    /// waiter, so a dropped build cancels its worker.
    pub(crate) fn cancel_on_drop(&self) -> CancelOnDrop {
        CancelOnDrop(self.clone())
    }

    fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire) == CANCELLED
    }

    /// Begin the publication: `false` when the build was cancelled first.
    fn begin_publication(&self) -> bool {
        self.0
            .compare_exchange(RUNNING, PUBLISHING, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
}

/// Cancels its [`CancelToken`] when dropped ([`CancelToken::cancel_on_drop`]).
#[must_use]
pub(crate) struct CancelOnDrop(CancelToken);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// Runs a tool with its arguments, as [`ToolRunner::run`] does: its standard
/// output, or the tool's own output as the error when it fails.
pub(crate) type RunTool<'a> = dyn FnMut(&str, &[OsString]) -> BuildResult<Vec<u8>> + 'a;

/// Runs a tool in a [`Publication`]'s keeping, as [`Publication::run`]
/// does: a test answers in its place.
pub(crate) type StagedTool<'a> =
    dyn FnMut(&mut Publication, &str, &[OsString]) -> BuildResult<Vec<u8>> + 'a;

/// Runs tools one at a time under [`TOOL_DEADLINE`], their output written
/// to files in a directory so neither pipe can fill, and stops the one
/// running when its [`CancelToken`] is cancelled or it is dropped.
pub(crate) struct ToolRunner {
    dir: PathBuf,
    child: Option<Child>,
    serial: usize,
    cancel: Option<CancelToken>,
    deadline: Duration,
}

impl ToolRunner {
    /// A runner writing the tools' output in `dir`, cancelled by `cancel`.
    pub(crate) fn new(dir: &Path, cancel: Option<CancelToken>) -> Self {
        Self {
            dir: dir.to_path_buf(),
            child: None,
            serial: 0,
            cancel,
            deadline: TOOL_DEADLINE,
        }
    }

    fn check_cancel(&self) -> BuildResult<()> {
        if self.cancel.as_ref().is_some_and(CancelToken::is_cancelled) {
            Err(cancelled())
        } else {
            Ok(())
        }
    }

    /// Stop the running tool: `Ok` once it is seen to have exited.
    fn stop(&mut self) -> BuildResult<()> {
        let Some(child) = self.child.as_mut() else {
            return Ok(());
        };
        if child.try_wait()?.is_none() {
            // Even a failed kill can race normal exit. Only successful wait
            // proves the child no longer accesses the directory.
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

    /// Run `program` with `args`: its standard output, or
    /// [`BuildError::CommandFailed`] with what it wrote to standard error
    /// and then to standard output.
    ///
    /// # Errors
    ///
    /// The build was cancelled, the tool cannot start, fails or exceeds its
    /// deadline.
    pub(crate) fn run(&mut self, program: &str, args: &[OsString]) -> BuildResult<Vec<u8>> {
        self.check_cancel()?;
        self.serial += 1;
        let out = self.dir.join(format!("stdout-{}", self.serial));
        let err = self.dir.join(format!("stderr-{}", self.serial));
        self.child = Some(
            Command::new(program)
                .args(args)
                .stdin(Stdio::null())
                .stdout(File::create(&out)?)
                .stderr(File::create(&err)?)
                .spawn()
                .map_err(|error| not_started(program, command_line(program, args), error))?,
        );
        let started = Instant::now();
        let status = loop {
            if let Some(status) = self
                .child
                .as_mut()
                .expect("BUG: the child is installed until it is reaped")
                .try_wait()?
            {
                break status;
            }
            let cancelled = self.check_cancel().is_err();
            if cancelled || started.elapsed() >= self.deadline {
                self.stop()?;
                return Err(if cancelled {
                    cancelled_tool(program)
                } else {
                    invalid(format!(
                        "{program} ran past its deadline of {} s and was stopped",
                        self.deadline.as_secs()
                    ))
                });
            }
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0634: std waits for a process without a limit or not at all"
            )]
            std::thread::sleep(Duration::from_millis(20));
        };
        self.child = None;
        let stdout = fs::read(out)?;
        if !status.success() {
            let mut written = String::from_utf8_lossy(&fs::read(err)?).into_owned();
            written.push_str(&String::from_utf8_lossy(&stdout));
            return Err(BuildError::CommandFailed {
                command: command_line(program, args),
                exit_code: status.code().unwrap_or(-1),
                stderr: written,
            });
        }
        self.check_cancel()?;
        Ok(stdout)
    }
}

fn cancelled_tool(program: &str) -> BuildError {
    invalid(format!(
        "packaging cancelled before publication: {program} was stopped"
    ))
}

impl Drop for ToolRunner {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

/// `program` and `args` as one line, for an error.
fn command_line(program: &str, args: &[OsString]) -> String {
    std::iter::once(program.to_owned())
        .chain(args.iter().map(|arg| arg.to_string_lossy().into_owned()))
        .collect::<Vec<String>>()
        .join(" ")
}

/// What a publication puts at its output path, and so what it may replace
/// there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutputKind {
    /// A bundle or a framework.
    Directory,
    /// A package.
    File,
}

/// The publication of one output: a scratch directory beside it, the lock
/// that marks the scratch as this live build's, the tool running in it, and
/// the cancellation the build shares with its waiter. Dropped before it is
/// published, it removes the scratch, unless a tool it could not stop may
/// still use it.
pub(crate) struct Publication {
    scratch: Option<tempfile::TempDir>,
    /// The lock file beside the scratch, held while the build lives.
    lock: PathBuf,
    _held: File,
    runner: ToolRunner,
    cancel: Option<CancelToken>,
    destination: PathBuf,
    kind: OutputKind,
    /// What the publication told the person, for the tests.
    #[cfg(test)]
    told: Vec<String>,
}

impl Publication {
    /// Begin publishing the directory `file_name` in `parent`:
    /// refuse an output that is a link or a file, put back the earlier
    /// output a killed build left in its scratch when none is at the output
    /// path, remove the scratch directories ended builds of this output
    /// left, and make this build's scratch beside the output. `cancel` is
    /// the token the build's waiter cancels; `None` for a build nothing can
    /// cancel but a signal that ends the process.
    ///
    /// # Errors
    ///
    /// The output is a link or a file, or the scratch or its lock cannot be
    /// made.
    pub(crate) fn begin(
        parent: &Path,
        file_name: &str,
        cancel: Option<CancelToken>,
    ) -> BuildResult<Self> {
        Self::begin_output(parent, file_name, OutputKind::Directory, cancel)
    }

    /// Begin publishing the file `file_name` in `parent`, as
    /// [`Self::begin`] does a directory: it replaces a file or nothing.
    ///
    /// # Errors
    ///
    /// The output is a link or a directory, or the scratch or its lock cannot
    /// be made.
    pub(crate) fn begin_file(
        parent: &Path,
        file_name: &str,
        cancel: Option<CancelToken>,
    ) -> BuildResult<Self> {
        Self::begin_output(parent, file_name, OutputKind::File, cancel)
    }

    /// Refuse `output` as [`Self::begin_file`] would, before the build that
    /// makes the file: nothing is made, and the directory need not exist.
    ///
    /// # Errors
    ///
    /// The output is a link or a directory, or cannot be inspected.
    pub(crate) fn check_file(output: &Path) -> BuildResult<()> {
        check_destination(output, OutputKind::File)
    }

    fn begin_output(
        parent: &Path,
        file_name: &str,
        kind: OutputKind,
        cancel: Option<CancelToken>,
    ) -> BuildResult<Self> {
        let destination = parent.join(file_name);
        check_destination(&destination, kind)?;
        let since_epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let build = (u64::from(std::process::id()) << 32)
            ^ u64::try_from(since_epoch.as_nanos() & u128::from(u64::MAX))
                .expect("BUG: masked to 64 bits");
        let name = format!("{SCRATCH_PREFIX}{build:0BUILD_DIGITS$x}-{file_name}");
        // The lock comes first, under a name no other build reads, so a lock
        // file under its own name is always held by the build that made it
        // until that build ends.
        let pending = parent.join(format!("{name}.{PENDING}"));
        let held = File::create_new(&pending)?;
        held.lock()?;
        let lock = parent.join(format!("{name}.{LOCK}"));
        fs::rename(&pending, &lock)?;
        #[cfg(test)]
        let mut told = Vec::new();
        recover_ended_builds(parent, file_name, &destination, &mut |notice| {
            tell(&notice);
            #[cfg(test)]
            told.push(notice);
        });
        let scratch = tempfile::Builder::new()
            .prefix(&name)
            .rand_bytes(0)
            .tempdir_in(parent)?;
        let runner = ToolRunner::new(scratch.path(), cancel.clone());
        Ok(Self {
            scratch: Some(scratch),
            lock,
            _held: held,
            runner,
            cancel,
            destination,
            kind,
            #[cfg(test)]
            told,
        })
    }

    /// The scratch directory.
    pub(crate) fn path(&self) -> &Path {
        self.scratch
            .as_ref()
            .expect("BUG: the publication owns its scratch until it ends")
            .path()
    }

    /// Run `program` with `args` in the scratch's keeping
    /// ([`ToolRunner::run`]).
    ///
    /// # Errors
    ///
    /// The build was cancelled, the tool cannot start, fails or exceeds its
    /// deadline.
    pub(crate) fn run(&mut self, program: &str, args: &[OsString]) -> BuildResult<Vec<u8>> {
        self.runner.run(program, args)
    }

    /// Give each tool run from now on up to `deadline`: one that waits for a
    /// service, or compresses the whole application, outlasts
    /// [`TOOL_DEADLINE`].
    pub(crate) fn allow(&mut self, deadline: Duration) {
        self.runner.deadline = deadline;
    }

    /// How long the next tool may run.
    #[cfg(test)]
    pub(crate) fn deadline(&self) -> Duration {
        self.runner.deadline
    }

    fn check_cancel(&self) -> BuildResult<()> {
        if self.cancel.as_ref().is_some_and(CancelToken::is_cancelled) {
            Err(cancelled())
        } else {
            Ok(())
        }
    }

    /// Publish `staged` at the output by rename, unless the build was
    /// cancelled first; once it begins, no cancellation applies. The
    /// scratch is removed after, and one that cannot be is reported.
    ///
    /// # Errors
    ///
    /// The build was cancelled, the output became what [`Self::begin`] or
    /// [`Self::begin_file`] refuses, or a rename fails (the earlier output is put back, or kept in the scratch
    /// when that fails too, where the next build of this output finds it).
    pub(crate) fn publish(mut self, staged: &Path) -> BuildResult<()> {
        self.check_cancel()?;
        check_destination(&self.destination, self.kind)?;
        if self
            .cancel
            .as_ref()
            .is_some_and(|cancel| !cancel.begin_publication())
        {
            return Err(cancelled());
        }
        // No cancellation point after the publication begins.
        self.swap(staged, |from, to| fs::rename(from, to))?;
        self.end(tempfile::TempDir::close);
        Ok(())
    }

    /// Move `staged` to the output with `rename`: over an earlier file in one
    /// step, while an earlier directory, which no rename replaces, is moved
    /// aside into the scratch first and put back when the second move fails.
    fn swap(
        &mut self,
        staged: &Path,
        mut rename: impl FnMut(&Path, &Path) -> std::io::Result<()>,
    ) -> BuildResult<()> {
        let backup = self.path().join(PREVIOUS_OUTPUT);
        let existed =
            self.kind == OutputKind::Directory && fs::symlink_metadata(&self.destination).is_ok();
        if existed {
            rename(&self.destination, &backup)?;
        }
        if let Err(error) = rename(staged, &self.destination) {
            if existed && let Err(rollback) = rename(&backup, &self.destination) {
                let retained = self.retain();
                return Err(invalid(format!(
                    "publication failed: {error}; rollback failed: {rollback}; previous output \
                     retained at {}, where the next build of {} puts it back",
                    retained.join(PREVIOUS_OUTPUT).display(),
                    self.destination.display()
                )));
            }
            return Err(error.into());
        }
        Ok(())
    }

    /// Keep the scratch on disk, with its lock file, for the next build of
    /// this output to find once this one has ended.
    fn retain(&mut self) -> PathBuf {
        self.scratch
            .take()
            .expect("BUG: the scratch is retained once")
            .keep()
    }

    /// Remove the scratch with `remove`, then its lock file; a scratch that
    /// cannot be removed is reported and left, with its lock file, for the
    /// next build of this output.
    fn end(&mut self, remove: impl FnOnce(tempfile::TempDir) -> std::io::Result<()>) {
        let Some(scratch) = self.scratch.take() else {
            return;
        };
        let path = scratch.path().to_path_buf();
        match remove(scratch) {
            Ok(()) => {
                let _ = fs::remove_file(&self.lock);
            }
            Err(error) => {
                let notice = format!(
                    "the scratch directory {} could not be removed ({error}); the next build of \
                     {} removes it",
                    path.display(),
                    self.destination.display()
                );
                tell(&notice);
                #[cfg(test)]
                self.told.push(notice);
            }
        }
    }
}

impl Drop for Publication {
    fn drop(&mut self) {
        if self.scratch.is_none() {
            return;
        }
        if self.runner.stop().is_err() {
            // A tool that may still use the scratch keeps it: cleanup
            // uncertainty never deletes files a surviving child can reach.
            let path = self.retain();
            tell(&format!(
                "child termination unconfirmed; retained the staging scratch at {}",
                path.display()
            ));
            return;
        }
        self.end(tempfile::TempDir::close);
    }
}

/// Tell the person `notice`, from a drop or a worker as from anywhere: the
/// terminal's own failure, or a panic in writing to it, is contained.
fn tell(notice: &str) {
    #[expect(
        clippy::disallowed_methods,
        reason = "ADR-0287: a notice from Publication::drop is written without unwinding further"
    )]
    if let Err(payload) = std::panic::catch_unwind(|| {
        let _ = crate::ui::warning(notice);
    }) {
        // Destroyed under containment, as `flui_foundation::panic::
        // discard_payload` does (ADR-0281).
        let mut pending = Some(payload);
        while let Some(payload) = pending.take() {
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0287: a payload's drop runs contained inside a staging notice"
            )]
            if let Err(next) =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(payload)))
            {
                pending = Some(next);
            }
        }
    }
}

/// The name of the scratch of `file_name` whose lock file `entry` is, when
/// it is one: the prefix, 16 hex digits, a dash, then `file_name` exactly,
/// so the scratch of `Notes.app` is never taken for that of `x-Notes.app`.
fn scratch_of<'a>(entry: &'a str, file_name: &str) -> Option<&'a str> {
    let name = entry.strip_suffix(LOCK)?.strip_suffix('.')?;
    let rest = name.strip_prefix(SCRATCH_PREFIX)?;
    let (build, output) = rest.split_at_checked(BUILD_DIGITS)?;
    (build.bytes().all(|byte| byte.is_ascii_hexdigit())
        && output.strip_prefix('-') == Some(file_name))
    .then_some(name)
}

/// Under `parent`, for each scratch of `file_name` whose lock no live build
/// holds: put back the earlier output it holds when nothing is at
/// `destination`, then remove it and its lock. What it does is told through
/// `notify`. A lock file whose scratch cannot be removed stays, so a later
/// build tries again.
fn recover_ended_builds(
    parent: &Path,
    file_name: &str,
    destination: &Path,
    notify: &mut dyn FnMut(String),
) {
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let entry_name = entry.file_name();
        let Some(entry_name) = entry_name.to_str() else {
            continue;
        };
        let Some(name) = scratch_of(entry_name, file_name) else {
            continue;
        };
        let lock_path = entry.path();
        let Ok(lock) = File::open(&lock_path) else {
            continue;
        };
        if lock.try_lock().is_err() {
            // A live build's.
            continue;
        }
        let scratch = parent.join(name);
        let previous = scratch.join(PREVIOUS_OUTPUT);
        let nothing_published = matches!(
            fs::symlink_metadata(destination),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound
        );
        if nothing_published && fs::symlink_metadata(&previous).is_ok_and(|meta| meta.is_dir()) {
            match fs::rename(&previous, destination) {
                Ok(()) => notify(format!(
                    "an earlier build was stopped while it published {}: the output it replaced \
                     is put back from {}",
                    destination.display(),
                    previous.display()
                )),
                Err(error) => {
                    notify(format!(
                        "an earlier build was stopped while it published {}, and the output it \
                         replaced cannot be put back from {} ({error}); it is left there",
                        destination.display(),
                        previous.display()
                    ));
                    continue;
                }
            }
        }
        match fs::remove_dir_all(&scratch) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                notify(format!(
                    "the scratch directory {} an earlier build left cannot be removed ({error})",
                    scratch.display()
                ));
                continue;
            }
        }
        drop(lock);
        let _ = fs::remove_file(&lock_path);
    }
}

/// Refuse an output path that holds something else than a `kind` or nothing:
/// a symbolic link, or the other kind.
///
/// # Errors
///
/// The output is such, or cannot be inspected.
fn check_destination(path: &Path, kind: OutputKind) -> BuildResult<()> {
    let refuse = |what: &str| {
        Err(invalid(format!(
            "the existing output {} is not a {what}",
            path.display()
        )))
    };
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(invalid(format!(
            "the output {} must not be a symbolic link",
            path.display()
        ))),
        Ok(meta) => match kind {
            OutputKind::Directory if !meta.is_dir() => refuse("directory"),
            OutputKind::File if !meta.is_file() => refuse("file"),
            OutputKind::Directory | OutputKind::File => Ok(()),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// The bytes of the files under `root`, a staged output. A symbolic link
/// is counted as itself and not followed; one whose target is absolute or
/// leaves `root` is refused, while one inside it (a framework's
/// `Versions/Current -> A`) is how a bundle shares its contents.
///
/// # Errors
///
/// A link out of `root`, or an entry that cannot be read.
pub(crate) fn tree_bytes(root: &Path) -> BuildResult<u64> {
    fn walk(root: &Path, path: &Path) -> BuildResult<u64> {
        let metadata = fs::symlink_metadata(path)?;
        if metadata.file_type().is_symlink() {
            let target = fs::read_link(path)?;
            if !link_stays_inside(root, path, &target) {
                return Err(invalid(format!(
                    "the staged output holds a symbolic link at {} to {}, outside it",
                    path.display(),
                    target.display()
                )));
            }
            return Ok(0);
        }
        if metadata.is_file() {
            return Ok(metadata.len());
        }
        fs::read_dir(path)?.try_fold(0u64, |total, entry| {
            let bytes = walk(root, &entry?.path())?;
            total
                .checked_add(bytes)
                .ok_or_else(|| invalid("the staged output is larger than 2^64 bytes"))
        })
    }
    walk(root, root)
}

/// Whether the link at `link`, under `root`, to the relative `target`
/// names a path inside `root`, read without following any link.
fn link_stays_inside(root: &Path, link: &Path, target: &Path) -> bool {
    use std::path::Component;
    let Ok(from_root) = link.parent().unwrap_or(root).strip_prefix(root) else {
        return false;
    };
    let mut depth: Vec<&std::ffi::OsStr> = from_root
        .components()
        .filter_map(|part| match part {
            Component::Normal(name) => Some(name),
            _ => None,
        })
        .collect();
    for part in target.components() {
        match part {
            Component::Normal(name) => depth.push(name),
            Component::CurDir => {}
            Component::ParentDir => {
                if depth.pop().is_none() {
                    return false;
                }
            }
            Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    true
}

#[cfg(test)]
mod tests;
