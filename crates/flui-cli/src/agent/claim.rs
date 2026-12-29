//! Which `flui run --agent` a project has. One a person started holds a lock beside the session file
//! for as long as it lives, shared with any other of theirs, and one a model asked for
//! (`flui run --for-model`) takes it alone or does not start: it would write its session over the
//! person's. The operating system lets the lock go with the process.

use std::fs::{self, File, TryLockError};
use std::io;
use std::path::Path;

/// The run's hold on its project, let go with it.
#[derive(Debug)]
pub(crate) struct Claim {
    _lock: File,
}

impl Claim {
    /// For a run a person starts, whatever else runs: `None` where a model's run holds the project.
    pub(crate) fn beside_others(session_file: &Path) -> io::Result<Option<Self>> {
        Self::take(session_file, File::try_lock_shared)
    }

    /// For a run a model asked for: `None` where any other runs.
    pub(crate) fn alone(session_file: &Path) -> io::Result<Option<Self>> {
        Self::take(session_file, File::try_lock)
    }

    fn take(
        session_file: &Path,
        lock: impl FnOnce(&File) -> Result<(), TryLockError>,
    ) -> io::Result<Option<Self>> {
        if let Some(parent) = session_file.parent() {
            fs::create_dir_all(parent)?;
        }
        // Left behind: one that is removed would be locked by one run and made anew by another.
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(session_file.with_extension("lock"))?;
        match lock(&file) {
            Ok(()) => Ok(Some(Self { _lock: file })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_models_run_starts_alone_and_a_persons_whatever_runs() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let session = dir.path().join("target/flui-agent.json");
        let person = Claim::beside_others(&session).expect("the lock is there");
        assert!(person.is_some());
        let second = Claim::beside_others(&session).expect("the lock is there");
        assert!(second.is_some(), "a person may start two");
        assert!(Claim::alone(&session).expect("the lock is there").is_none());
        drop(person);
        assert!(Claim::alone(&session).expect("the lock is there").is_none());
        drop(second);
        let model = Claim::alone(&session).expect("the lock is there");
        assert!(model.is_some());
        assert!(Claim::alone(&session).expect("the lock is there").is_none());
        let person = Claim::beside_others(&session).expect("no error stops a person's run");
        assert!(person.is_none());
    }
}
