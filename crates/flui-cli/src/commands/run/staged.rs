//! The copies of a built executable a process runs from (ADR-0393 §2).
//!
//! A process never runs from the file its build writes: each one runs from a copy staged
//! under `flui-run/<digest>/` beside the profile's output, named by the executable's content.
//! The next build then writes `target/<profile>/<name>` while the process keeps running from
//! its copy, which Windows needs (it refuses to replace an executable a process has mapped), and
//! a build of the same content stages to the copy that already exists, so a process restart
//! knows the build it runs without reading any timestamp.
//!
//! The copy keeps the executable's file name: a Linux window's class and the name the system
//! shows are the executable's stem. On Linux and macOS the copy is a hard link, since a build
//! replaces its output rather than writing into it; on Windows, or where a link fails, it is a
//! copy.

use std::io::Read as _;
use std::path::{Path, PathBuf};

use sha2::{Digest as _, Sha256};

/// The directory under the profile's output that holds the staged copies.
const STAGING: &str = "flui-run";

/// Hex digits of the content digest that name a copy's directory: 128 bits.
const NAME_DIGITS: usize = 32;

/// A built executable staged for a process to run from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StagedExecutable {
    /// The copy the process runs.
    pub(super) path: PathBuf,
    /// What its directory is named by: the content's digest, in hex.
    pub(super) digest: String,
}

impl StagedExecutable {
    /// Stages `built`, the executable a build wrote in the profile's `output`, and answers the
    /// copy to run. A copy of the same content that is already staged is answered as it is.
    ///
    /// # Errors
    ///
    /// `built` cannot be read, or the copy cannot be written.
    pub(super) fn stage(built: &Path, output: &Path) -> std::io::Result<Self> {
        let digest = content_digest(built)?;
        let name = built.file_name().ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("{} names no file", built.display()),
            )
        })?;
        let directory = output.join(STAGING).join(&digest);
        let path = directory.join(name);
        if !path.is_file() {
            std::fs::create_dir_all(&directory)?;
            // Written beside the copy under a name of this process's, then renamed: a copy that
            // exists is whole.
            let partial = directory.join(format!(".partial-{}", std::process::id()));
            let _ = std::fs::remove_file(&partial);
            let linked = cfg!(unix) && std::fs::hard_link(built, &partial).is_ok();
            if !linked {
                std::fs::copy(built, &partial)?;
            }
            std::fs::rename(&partial, &path)?;
        }
        Ok(Self { path, digest })
    }

    /// Removes every other staged copy beside this one, once the process that ran it has
    /// stopped. A copy a process still runs, which Windows does not let go, stays until a later
    /// stage removes it.
    pub(super) fn remove_others(&self) {
        let Some(staging) = self.path.parent().and_then(Path::parent) else {
            return;
        };
        let Ok(entries) = std::fs::read_dir(staging) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let staged = name.len() == NAME_DIGITS && name.bytes().all(|b| b.is_ascii_hexdigit());
            if staged && name != self.digest {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
}

/// The hex digest of `path`'s content, cut to [`NAME_DIGITS`].
fn content_digest(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 1 << 20];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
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
    use super::StagedExecutable;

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

        let first = StagedExecutable::stage(&built, &output).expect("staged");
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
        let again = StagedExecutable::stage(&built, &output).expect("staged again");
        assert_eq!(again, first, "one content, one copy");

        // The next build replaces its output, as a linker does.
        let next = output.join(".next");
        std::fs::write(&next, b"second build").expect("the next build");
        std::fs::rename(&next, &built).expect("the build replaces its output");
        let second = StagedExecutable::stage(&built, &output).expect("staged");
        assert_ne!(second.digest, first.digest);
        assert_eq!(
            std::fs::read(&first.path).expect("the first copy"),
            b"first build",
            "the running copy is not written by the next build"
        );

        second.remove_others();
        assert!(
            !first.path.exists(),
            "an older copy goes once its process stopped"
        );
        assert_eq!(
            std::fs::read(&second.path).expect("the second copy"),
            b"second build"
        );
    }
}
