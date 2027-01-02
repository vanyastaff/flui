//! A workspace whose tests leave changed references, for tests of what reads them.

use std::path::{Path, PathBuf};

use flui_foundation::testing::references::{Candidate, PENDING, ReferenceRun};
use tempfile::TempDir;

use crate::references::{Change, Pending, store};

/// A workspace `app` and cargo's directory `target` side by side in a temporary directory, with the store
/// as the holds of tests leave it.
#[derive(Debug)]
pub struct Scene {
    directory: TempDir,
}

/// What a test holds a text against: the bytes it read, and those it draws.
#[derive(Debug, Clone, Copy)]
#[expect(
    clippy::exhaustive_structs,
    reason = "a test writes the fields its case is of over those of `ReferenceCase::MOVED`"
)]
pub struct ReferenceCase<'a> {
    /// What it read; `None` where there is no file yet.
    pub before: Option<&'a str>,
    /// What it draws.
    pub now: &'a str,
    /// The numbers it says of the two.
    pub summary: &'a str,
}

impl ReferenceCase<'_> {
    /// `new` where it read `old`.
    pub const MOVED: Self = Self {
        before: Some("old"),
        now: "new",
        summary: "it moved 8 down",
    };
}

impl Default for Scene {
    fn default() -> Self {
        Self::new()
    }
}

impl Scene {
    /// An empty workspace of which nothing waits.
    ///
    /// # Panics
    ///
    /// Where no directory can be made.
    #[must_use]
    pub fn new() -> Self {
        let directory = tempfile::tempdir().expect("a scratch directory");
        std::fs::create_dir_all(directory.path().join("app")).expect("a workspace");
        Self { directory }
    }

    /// The file or directory `name` beside the workspace.
    ///
    /// # Panics
    ///
    /// Where the temporary directory is gone.
    #[must_use]
    pub fn path(&self, name: &str) -> PathBuf {
        let directory = std::fs::canonicalize(self.directory.path()).expect("it is there");
        name.split('/')
            .fold(directory, |path, part| path.join(part))
    }

    /// The file `name` of the workspace.
    #[must_use]
    pub fn file(&self, name: &str) -> PathBuf {
        self.path(&format!("app/{name}"))
    }

    /// Writes `contents` to the file `name` of the workspace.
    ///
    /// # Panics
    ///
    /// Where it cannot be written.
    pub fn write(&self, name: &str, contents: impl AsRef<[u8]>) -> PathBuf {
        let file = self.file(name);
        std::fs::create_dir_all(file.parent().expect("a directory")).expect("its directory");
        std::fs::write(&file, contents).expect("a file");
        file
    }

    /// What waits, as a reader has it whose machine is not under CI, whatever this one is.
    ///
    /// # Panics
    ///
    /// Where the workspace is gone.
    #[must_use]
    pub fn pending(&self) -> Pending {
        Pending::try_of(&self.path("target"), &self.path("app"))
            .expect("the workspace")
            .as_if_under_ci(false)
    }

    /// A run of tests whose changes wait here.
    #[must_use]
    pub fn run(&self) -> ReferenceRun {
        ReferenceRun::from_vars(|name| match name {
            PENDING => Some(store(&self.path("target")).into()),
            _ => None,
        })
    }

    /// Has the test `test` leave `candidate`.
    ///
    /// # Panics
    ///
    /// Where the store does not take it.
    pub fn leaves(&self, test: &str, candidate: &Candidate<'_>) {
        as_test(test, || {
            let said = self.run().differs(candidate);
            let said = said.expect("the run has a store");
            assert!(said.starts_with("It waits"), "{said}");
        });
    }

    /// Has the test `test` hold `drawn` against the layout `reference`, which differs.
    pub fn differs(&self, test: &str, reference: &Path, drawn: ReferenceCase<'_>) {
        self.differs_beside(test, reference, drawn, &[]);
    }

    /// [`Self::differs`], right only beside the files `depends_on` as they were read.
    pub fn differs_beside(
        &self,
        test: &str,
        reference: &Path,
        drawn: ReferenceCase<'_>,
        depends_on: &[(&Path, &[u8])],
    ) {
        self.leaves(
            test,
            &Candidate {
                kind: "layout",
                reference,
                before: drawn.before.map(str::as_bytes),
                bytes: drawn.now.as_bytes(),
                difference: Some(b"a picture"),
                summary: drawn.summary,
                depends_on,
            },
        );
    }

    /// What waits for the files of the workspace.
    ///
    /// # Panics
    ///
    /// Where a slot of the store cannot be read.
    #[must_use]
    pub fn waiting(&self) -> Vec<Change> {
        let changes = self.pending().changes().expect("the store reads");
        assert!(changes.unreadable.is_empty(), "{changes:?}");
        changes.waiting
    }

    /// The one change that waits.
    ///
    /// # Panics
    ///
    /// Where another number of them does.
    #[must_use]
    pub fn only(&self) -> Change {
        let mut waiting = self.waiting();
        assert_eq!(waiting.len(), 1, "{waiting:?}");
        waiting.remove(0)
    }
}

/// Runs `hold` on a thread named as the harness names the one of the test `name`.
///
/// # Panics
///
/// As `hold` does.
pub fn as_test(name: &str, hold: impl FnOnce() + Send) {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name(name.to_owned())
            .spawn_scoped(scope, hold)
            .expect("a thread")
            .join()
            .expect("it holds");
    });
}
