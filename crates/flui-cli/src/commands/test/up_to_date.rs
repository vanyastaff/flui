//! What the runs of a watch ran since it was built, so that the next one takes only what an edit
//! reached.
//!
//! Cargo knows what an edit reaches: it writes a test program anew only when a source of it, or of
//! anything it is built of, changed. A program written since its last whole run is so the one to run,
//! whichever build wrote it: one that failed further on, one a save cut short, or an editor's own. The
//! same holds of a program of its package that a test may start.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::last_failed::TestName;
use super::programs::{Documented, Program};
use super::sources::Change;

/// A program, or a library's documentation examples, at its last whole run.
#[derive(Debug)]
struct Run {
    package: String,
    /// When what ran was written.
    written: SystemTime,
    failed: BTreeSet<TestName>,
}

/// The last whole run of each part of a project's tests.
#[derive(Debug, Default)]
pub(super) struct UpToDate {
    /// By the program's file.
    programs: BTreeMap<PathBuf, Run>,
    /// By the library's package; it is as old as the program of the library's own tests.
    examples: BTreeMap<String, Run>,
    /// The Rust sources saved since cargo last built all there is, with the package of each.
    saved: BTreeMap<PathBuf, String>,
}

impl UpToDate {
    /// Whether `program` is as it was when it last ran whole.
    pub(super) fn holds(&self, program: &Program) -> bool {
        let ran = self.programs.get(program.executable());
        ran.is_some_and(|ran| Some(ran.written) == program.written)
    }

    /// Whether the examples of the library of `package` are, which was `written` with it. A library
    /// whose own tests are no program says nothing of its age, and its examples are run each time.
    pub(super) fn holds_examples(&self, package: &str, written: Option<SystemTime>) -> bool {
        let ran = self.examples.get(package);
        ran.is_some_and(|ran| Some(ran.written) == written)
    }

    /// `program` ran whole, and `failed` of its tests did.
    pub(super) fn ran(&mut self, program: &Program, failed: BTreeSet<TestName>) {
        let Some(written) = program.written else {
            return;
        };
        let run = Run {
            package: program.target.package.clone().unwrap_or_default(),
            written,
            failed,
        };
        self.programs.insert(program.executable().to_owned(), run);
    }

    /// The examples of the library of `package`, `written` with it, ran, and `failed` of them did.
    pub(super) fn ran_examples(
        &mut self,
        package: &str,
        written: Option<SystemTime>,
        failed: BTreeSet<TestName>,
    ) {
        let run = Run {
            package: package.to_owned(),
            written: written.unwrap_or(SystemTime::UNIX_EPOCH),
            failed,
        };
        self.examples.insert(package.to_owned(), run);
    }

    /// The tests of `package` are to run again.
    fn forget_package(&mut self, package: &str) {
        self.programs.retain(|_, run| run.package != package);
        self.examples.retain(|_, run| run.package != package);
    }

    /// `change` was saved. Cargo says what a source reaches; the tests of the package of any other
    /// file are to run again, whatever cargo writes.
    pub(super) fn take_up(&mut self, change: &Change) {
        for saved in change.files.values() {
            match &saved.package {
                Some(package) if saved.is_built => {
                    self.saved.insert(saved.path.clone(), package.clone());
                }
                Some(package) => self.forget_package(package),
                None => {}
            }
        }
    }

    /// Cargo built all there is, of the sources `is_built_of`. A saved one that is none of them, as a
    /// case that shall not compile is, is read by the tests of its package.
    pub(super) fn built(&mut self, is_built_of: impl Fn(&Path) -> bool) {
        for (source, package) in std::mem::take(&mut self.saved) {
            if !is_built_of(&source) {
                self.forget_package(&package);
            }
        }
    }

    /// What is none of `programs`, nor an example of the libraries `documented`, is no more.
    pub(super) fn keep(&mut self, programs: &[Program], documented: &[Documented]) {
        self.programs
            .retain(|executable, _| programs.iter().any(|of| of.executable() == executable));
        self.examples
            .retain(|package, _| documented.iter().any(|of| of.package == *package));
    }

    /// The tests that failed in the last whole run of their program.
    pub(super) fn failed(&self) -> impl Iterator<Item = &TestName> {
        self.programs
            .values()
            .chain(self.examples.values())
            .flat_map(|run| &run.failed)
    }
}
