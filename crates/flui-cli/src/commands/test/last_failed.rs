//! The tests that failed when they last ran, kept in the target directory: they run first, and
//! alone under `--failed`.

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::harness_report::Case;

/// A test by the names a rebuild keeps.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(super) struct TestName {
    /// The package; none for a documentation example, whose target names the crate.
    pub(super) package: Option<String>,
    pub(super) target: String,
    pub(super) name: String,
}

impl TestName {
    /// The documentation example of `case`, without the line it stands at, which an edit above it
    /// moves: the examples of one item are one.
    pub(super) fn of_example(case: &Case) -> Self {
        let name = case.name.as_str();
        Self {
            package: None,
            target: case.target.label.clone(),
            name: name
                .rsplit_once(" (line ")
                .map_or(name, |(named, _)| named)
                .to_owned(),
        }
    }
}

impl std::fmt::Display for TestName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}  ", self.name)?;
        if let Some(package) = &self.package {
            write!(f, "{package} ")?;
        }
        f.write_str(&self.target)
    }
}

/// The tests that failed when they last ran.
#[derive(Debug, Default)]
pub(super) struct LastFailed {
    file: PathBuf,
    kept: FailedTests,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct FailedTests {
    tests: BTreeSet<TestName>,
    /// Tests of a program built for another target failed. Cargo's runner starts them, so they are
    /// not run by name.
    foreign: bool,
}

impl LastFailed {
    /// Those kept under the target directory `target`; none when nothing readable is there.
    pub(super) fn read(target: &Path) -> Self {
        let file = target.join("flui-test").join("last-failed.json");
        let kept = std::fs::read(&file)
            .ok()
            .and_then(|kept| serde_json::from_slice(&kept).ok())
            .unwrap_or_default();
        Self { file, kept }
    }

    pub(super) fn contains(&self, test: &TestName) -> bool {
        self.kept.tests.contains(test)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.kept.tests.is_empty() && !self.kept.foreign
    }

    /// Whether tests of a program built for another target are among them.
    pub(super) fn holds_foreign(&self) -> bool {
        self.kept.foreign
    }

    /// Tests of a program built for another target failed, or none of them all did.
    pub(super) fn foreign_ran(&mut self, has_failed: bool) {
        self.kept.foreign = has_failed;
    }

    /// The documentation examples among them.
    pub(super) fn examples(&self) -> impl Iterator<Item = &TestName> {
        self.kept.tests.iter().filter(|test| test.package.is_none())
    }

    /// Forgets the tests of which `is_gone` says that no run would find them.
    pub(super) fn forget(&mut self, is_gone: impl Fn(&TestName) -> bool) {
        self.kept.tests.retain(|test| !is_gone(test));
    }

    /// `test` ran, and failed or did not.
    pub(super) fn ran(&mut self, test: TestName, has_failed: bool) {
        if has_failed {
            self.kept.tests.insert(test);
        } else {
            self.kept.tests.remove(&test);
        }
    }

    /// Keeps them for the next run.
    pub(super) fn write(&self) -> io::Result<()> {
        if let Some(directory) = self.file.parent() {
            std::fs::create_dir_all(directory)?;
        }
        std::fs::write(&self.file, serde_json::to_vec(&self.kept)?)
    }
}
