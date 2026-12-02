//! The copies of a built executable a process runs from (ADR-0393 §2).
//!
//! A process never runs from the file its build writes: each one runs from a copy staged under
//! `flui-run/<run>/<digest>/` beside the profile's output, named by the executable's content.
//! The next build then writes `target/<profile>/<name>` while the process keeps running from its
//! copy, which Windows needs (it refuses to replace an executable a process has mapped), and a
//! build of the same content stages to the copy that already exists, so a process restart knows
//! the build it runs without reading any timestamp.
//!
//! Each `flui run` stages into a directory of its own, `<run>`, beside a `<run>.lock` file it
//! holds locked while it lives: two runs on one target directory never remove each other's
//! copies, and a run removes the directories of runs whose lock nobody holds any more.
//!
//! The copy keeps the executable's file name: a Linux window's class and the name the system
//! shows are the executable's stem. On Linux and macOS the copy is a hard link, since a build
//! replaces its output rather than writing into it; on Windows, or where a link fails, it is a
//! copy.

use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use sha2::{Digest as _, Sha256};

/// The directory under the profile's output that holds the runs' staging directories.
const STAGING: &str = "flui-run";

/// The extension of the file a run holds locked beside its directory.
const LOCK: &str = "lock";

/// The extension of a run's lock file before it is locked.
const PENDING: &str = "pending";

/// Hex digits of the content digest that name a copy's directory: 128 bits.
const NAME_DIGITS: usize = 32;

/// One run's staging directory under a profile's output, held for the run's life.
#[derive(Debug)]
pub(super) struct Staging {
    /// `flui-run/<run>`: this run's copies.
    directory: PathBuf,
    /// `flui-run/<run>.lock`, locked while the run lives.
    lock: PathBuf,
    _held: File,
}

/// A built executable staged for a process to run from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StagedExecutable {
    /// The copy the process runs.
    pub(super) path: PathBuf,
    /// What its directory is named by: the content's digest, in hex.
    pub(super) digest: String,
}

impl Staging {
    /// Opens a staging directory of this run's own under the profile's `output`, and removes the
    /// directories of the runs that have ended.
    ///
    /// # Errors
    ///
    /// The staging directory or its lock cannot be made.
    pub(super) fn open(output: &Path) -> std::io::Result<Self> {
        let root = output.join(STAGING);
        std::fs::create_dir_all(&root)?;
        let since_epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let run = format!("{}-{:x}", std::process::id(), since_epoch.as_nanos());
        // The lock comes first, so a directory whose lock is free belongs to no live run, and it
        // is locked under a name no other run reads before it takes its own: a lock file under
        // its name is always held by the run that made it, until that run ends.
        let lock = root.join(format!("{run}.{LOCK}"));
        let pending = root.join(format!("{run}.{PENDING}"));
        let held = File::create_new(&pending)?;
        held.lock()?;
        std::fs::rename(&pending, &lock)?;
        remove_ended_runs(&root);
        let directory = root.join(&run);
        std::fs::create_dir(&directory)?;
        Ok(Self {
            directory,
            lock,
            _held: held,
        })
    }

    /// Stages `built`, the executable a build wrote, and answers the copy to run. A copy of the
    /// same content this run staged before is answered as it is.
    ///
    /// # Errors
    ///
    /// `built` cannot be read, or the copy cannot be written.
    pub(super) fn stage(&self, built: &Path) -> std::io::Result<StagedExecutable> {
        self.stage_with(built, &[])
    }

    /// [`stage`](Self::stage) `built` with the dynamic libraries `beside` it, which its process
    /// loads, in one directory named by all of their contents: the loader searches the
    /// executable's own directory first ([`launch::command`](super::launch::command)), so the
    /// process maps the copies and a build may write the libraries while it runs. Each copy keeps
    /// its file name, which the executable's imports name it by.
    ///
    /// # Errors
    ///
    /// A file cannot be read, two share a name, or a copy cannot be written.
    pub(super) fn stage_with(
        &self,
        built: &Path,
        beside: &[&Path],
    ) -> std::io::Result<StagedExecutable> {
        let files: Vec<&Path> = std::iter::once(built)
            .chain(beside.iter().copied())
            .collect();
        let named = |file: &Path| {
            file.file_name().map(ToOwned::to_owned).ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("{} names no file", file.display()),
                )
            })
        };
        let names = files
            .iter()
            .map(|file| named(file))
            .collect::<std::io::Result<Vec<std::ffi::OsString>>>()?;
        if let Some(twice) = names
            .iter()
            .enumerate()
            .find_map(|(nth, name)| names[..nth].contains(name).then_some(name))
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("two staged files are named {}", twice.to_string_lossy()),
            ));
        }
        let digest = content_digest(&files)?;
        let directory = self.directory.join(&digest);
        for (file, name) in files.iter().zip(&names) {
            let path = directory.join(name);
            if path.is_file() {
                continue;
            }
            std::fs::create_dir_all(&directory)?;
            // Written under another name, then renamed: a copy that exists is whole.
            let partial = directory.join(".partial");
            let _ = std::fs::remove_file(&partial);
            let linked = cfg!(unix) && std::fs::hard_link(file, &partial).is_ok();
            if !linked {
                std::fs::copy(file, &partial)?;
            }
            std::fs::rename(&partial, &path)?;
        }
        Ok(StagedExecutable {
            path: directory.join(&names[0]),
            digest,
        })
    }

    /// This run's directory, which holds its copies and what the run writes beside them for the
    /// app it starts, such as an image's build manifest.
    pub(super) fn directory(&self) -> &Path {
        &self.directory
    }

    /// Removes every copy this run staged but those `kept`, once the processes that ran the
    /// others have stopped. A copy a process still runs, which Windows does not let go, stays until
    /// a later call.
    pub(super) fn remove_others(&self, kept: &[&StagedExecutable]) {
        let Ok(entries) = std::fs::read_dir(&self.directory) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if name
                .to_str()
                .is_some_and(|name| is_digest(name) && kept.iter().all(|kept| name != kept.digest))
            {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
}

impl Drop for Staging {
    /// The run has ended and stopped its app: its copies go, then its lock. A copy Windows still
    /// holds stays for a later run to remove.
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
        if !self.directory.exists() {
            let _ = std::fs::remove_file(&self.lock);
        }
    }
}

/// Removes, under `root`, each run's directory whose lock no run holds, then its lock: a lock stays
/// while its directory does, so a copy Windows still held is removed by a later run.
fn remove_ended_runs(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|extension| extension == LOCK) {
            let Ok(lock) = File::open(&path) else {
                continue;
            };
            if lock.try_lock().is_err() {
                continue;
            }
            let directory = path.with_extension("");
            let _ = std::fs::remove_dir_all(&directory);
            drop(lock);
            if !directory.exists() {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

fn is_digest(name: &str) -> bool {
    name.len() == NAME_DIGITS && name.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// The hex digest of the contents of `paths`, in order, cut to [`NAME_DIGITS`]. Each content is
/// preceded by its length, so two sets whose concatenations agree are still told apart.
fn content_digest(paths: &[&Path]) -> std::io::Result<String> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 1 << 20];
    for path in paths {
        let mut file = File::open(path)?;
        hasher.update(file.metadata()?.len().to_le_bytes());
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
        }
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(NAME_DIGITS);
    for byte in &digest[..NAME_DIGITS / 2] {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    Ok(hex)
}

#[cfg(test)]
mod tests {
    use super::Staging;

    /// A build is staged under its content: the same content stages to the copy already there,
    /// a rebuild that changed it to another, and the copy keeps the executable's name. Writing the
    /// built file afterwards, as the next build does, leaves the staged copy as it was. Fails if a
    /// process would run from the file a build writes, or if one content gets two copies.
    #[test]
    fn a_process_runs_from_staged_copies() {
        let temp = tempfile::tempdir().expect("fixture dir");
        let output = temp.path().join("target/debug");
        std::fs::create_dir_all(&output).expect("the profile's output");
        let built = output.join("app");
        std::fs::write(&built, b"first build").expect("a build");
        let staging = Staging::open(&output).expect("a staging directory");

        let first = staging.stage(&built).expect("staged");
        assert_ne!(
            first.path, built,
            "the process never runs the build's own file"
        );
        assert_eq!(
            first.path.file_name(),
            built.file_name(),
            "the copy keeps its name"
        );
        assert!(first.path.starts_with(output.join("flui-run")));
        let again = staging.stage(&built).expect("staged again");
        assert_eq!(again, first, "one content, one copy");

        // The next build replaces its output, as a linker does.
        let next = output.join(".next");
        std::fs::write(&next, b"second build").expect("the next build");
        std::fs::rename(&next, &built).expect("the build replaces its output");
        let second = staging.stage(&built).expect("staged");
        assert_ne!(second.digest, first.digest);
        assert_eq!(
            std::fs::read(&first.path).expect("the first copy"),
            b"first build",
            "the running copy is not written by the next build"
        );

        staging.remove_others(&[&second]);
        assert!(
            !first.path.exists(),
            "an older copy goes once its process stopped"
        );
        assert_eq!(
            std::fs::read(&second.path).expect("the second copy"),
            b"second build"
        );
        drop(staging);
        assert!(!second.path.exists(), "a run's copies go when it ends");
    }

    /// An executable staged with the library it loads gets one directory holding both under their
    /// own names, named by both contents: a build of the library alone stages to another
    /// directory, and the running copies stay as they were. Fails if the library is staged apart
    /// from the executable, if a changed library reuses the executable's directory, or if two
    /// files of one name are staged over each other.
    #[test]
    fn an_executable_is_staged_with_the_libraries_it_loads() {
        let temp = tempfile::tempdir().expect("fixture dir");
        let output = temp.path().join("target/debug");
        std::fs::create_dir_all(output.join("deps")).expect("the profile's output");
        let launcher = output.join("launcher");
        let library = output.join("deps/libdev.so");
        std::fs::write(&launcher, b"a launcher").expect("a build");
        std::fs::write(&library, b"a library").expect("a build");
        let staging = Staging::open(&output).expect("a staging directory");

        let first = staging.stage_with(&launcher, &[&library]).expect("staged");
        let directory = first.path.parent().expect("the copies' directory");
        assert_eq!(first.path.file_name(), launcher.file_name());
        assert_eq!(
            std::fs::read(directory.join("libdev.so")).expect("the library's copy"),
            b"a library",
            "the library is staged beside the executable, under its own name"
        );
        assert_eq!(
            staging.stage_with(&launcher, &[&library]).expect("again"),
            first,
            "one content, one copy"
        );

        // The library alone is rebuilt, its output replaced as a linker replaces it.
        let next = output.join("deps/.next");
        std::fs::write(&next, b"a rebuilt library").expect("the next build");
        std::fs::rename(&next, &library).expect("the build replaces its output");
        let second = staging.stage_with(&launcher, &[&library]).expect("staged");
        assert_ne!(
            second.digest, first.digest,
            "the library's content names it"
        );
        assert_eq!(
            std::fs::read(directory.join("libdev.so")).expect("the running copy"),
            b"a library",
            "the running library is not written by the next build"
        );
        assert_ne!(
            staging.stage(&launcher).expect("alone").digest,
            first.digest,
            "the executable alone is another set"
        );

        // Two sets whose contents run together alike are two sets.
        let (a, b) = (output.join("a"), output.join("b"));
        std::fs::write(&a, b"ab").expect("a file");
        std::fs::write(&b, b"c").expect("a file");
        let joined_late = staging.stage_with(&a, &[&b]).expect("staged").digest;
        std::fs::write(&a, b"a").expect("a file");
        std::fs::write(&b, b"bc").expect("a file");
        assert_ne!(
            staging.stage_with(&a, &[&b]).expect("staged").digest,
            joined_late,
            "each content is named apart"
        );

        let same_name = temp.path().join("launcher");
        std::fs::write(&same_name, b"another file").expect("a file");
        assert!(
            staging.stage_with(&launcher, &[&same_name]).is_err(),
            "two files of one name are refused"
        );
    }

    /// Two runs on one target directory keep each other's copies, and a run removes the copies
    /// of a run that ended without removing them. Fails if a run's removal of its older copies,
    /// or its start, removes a live run's copy.
    #[test]
    fn a_run_never_removes_the_copies_of_another_run() {
        let temp = tempfile::tempdir().expect("fixture dir");
        let output = temp.path().join("target/debug");
        std::fs::create_dir_all(&output).expect("the profile's output");
        let built = output.join("app");
        std::fs::write(&built, b"a build").expect("a build");

        let one = Staging::open(&output).expect("one run");
        let other = Staging::open(&output).expect("another run");
        let theirs = other.stage(&built).expect("the other run's copy");
        std::fs::write(&built, b"a later build").expect("a later build");
        let mine = one.stage(&built).expect("this run's copy");
        one.remove_others(&[&mine]);
        drop(Staging::open(&output).expect("a third run, which removes ended runs"));
        assert!(
            theirs.path.is_file(),
            "the other run's copy stays while it lives"
        );

        // A run that died: its lock is free and its copy was left behind.
        let staging = output.join("flui-run");
        let died = staging.join("1-dead");
        std::fs::create_dir_all(died.join("0".repeat(32))).expect("a dead run's copy");
        std::fs::write(staging.join("1-dead.lock"), b"").expect("its free lock");
        drop(Staging::open(&output).expect("a later run"));
        assert!(!died.exists(), "an ended run's copies go");
        assert!(!staging.join("1-dead.lock").exists(), "and its lock");
        assert!(mine.path.is_file(), "a live run's copy stays");
        assert!(theirs.path.is_file(), "a live run's copy stays");
    }
}
