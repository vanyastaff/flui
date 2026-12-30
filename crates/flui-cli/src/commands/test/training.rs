//! The tests of an app as what teaches the compiler how it runs (`flui build --pgo`).
//!
//! A profile holds how often each branch of the app and of FLUI was taken, so it is as good as what ran
//! while it was taken. The tests are what a project has that opens its screens and uses them, without a
//! window and the same way each time.

use std::cell::OnceCell;
use std::path::{Path, PathBuf};

use super::counts::{Counts, counts_nothing, llvm_profdata};
use super::harness_args::HarnessArgs;
use super::instrumentation::Instrumentation;
use super::programs::{Build, Program, Project, Scope};
use super::{DEFAULT_TIMEOUT_SECS, GoldenPolicy, Of, Request, TestOptions, revision};

use crate::error::{CliError, CliResult, ResultExt};
use crate::interrupt::{self, Stop};
use crate::runner::CargoCommand;

/// The tests to take a profile of, and how cargo is to build them.
#[derive(Debug)]
pub(crate) struct Lesson<'a> {
    /// The directory `flui` runs in.
    pub(crate) directory: &'a Path,
    /// The package whose tests they are, as cargo names it to itself.
    pub(crate) package: &'a str,
    /// The directory cargo builds them into, and nothing else.
    pub(crate) built_into: &'a Path,
    /// What a `cargo test` is given beside the choice of the tests.
    pub(crate) arguments: Vec<String>,
    pub(crate) variables: Vec<(&'static str, String)>,
    /// The program cargo starts the compiler through.
    pub(crate) stand_in: &'a crate::compiler_stand_in::StandIn,
}

/// The profile of the tests of `lesson`, as the compiler reads it.
///
/// # Errors
///
/// [`CliError::TestsFailed`] when a test fails and [`CliError::TestsNotBuilt`] when they do not build: a
/// profile of an app that does not work teaches the wrong thing. [`CliError::ToolNotFound`] when the
/// toolchain cannot read a profile, before anything is built, and [`CliError::Missing`] when no test ran.
pub(crate) fn train(lesson: &Lesson<'_>) -> CliResult<Vec<u8>> {
    let project = Project::at(lesson.directory.to_path_buf())?.building_into(lesson.built_into);
    let training = Training {
        lesson,
        llvm_profdata: llvm_profdata(&project)?,
        counts: Counts::try_in(lesson.built_into)?,
        merged: OnceCell::new(),
    };
    interrupt::listen();
    let options = TestOptions {
        review: false,
        page: None,
        filter: None,
        unit: false,
        integration: false,
        // `lesson` names the profile, and all else of the build.
        release: false,
        failed: false,
        jobs: None,
        timeout_secs: DEFAULT_TIMEOUT_SECS,
        retries: 0,
        fail_fast: true,
        shard: None,
        capture: false,
        goldens: GoldenPolicy::Verified,
        harness_args: Vec::new(),
        watch: false,
        junit: None,
        coverage: None,
    };
    let request = Request {
        options: &options,
        args: HarnessArgs::try_of(None, &[]).map_err(CliError::Usage)?,
        scope: Scope::Programs,
    };
    let revision = revision(lesson.directory);
    let of = Of {
        project: &project,
        revision: revision.as_ref(),
        instrumentation: Some(&training),
    };
    let told = request.run(of, &Stop::default(), None);
    told.end?;
    let Some(merged) = training.merged.get().filter(|_| told.passed > 0) else {
        return Err(CliError::Missing(
            "no test ran: add one that opens a screen and uses it".to_owned(),
        ));
    };
    std::fs::read(merged).context("failed to read what the tests counted")
}

/// Has a run's tests count which way the app goes.
#[derive(Debug)]
struct Training<'a> {
    lesson: &'a Lesson<'a>,
    llvm_profdata: PathBuf,
    counts: Counts,
    /// What the tests counted, once they ran.
    merged: OnceCell<PathBuf>,
}

impl Instrumentation for Training<'_> {
    fn counted(&self, cargo: CargoCommand) -> CargoCommand {
        let lesson = self.lesson;
        let cargo = cargo.arg("--package").arg(lesson.package);
        let arguments = lesson.arguments.iter();
        let cargo = arguments.fold(cargo, CargoCommand::arg);
        let cargo = lesson
            .variables
            .iter()
            .fold(cargo, |cargo, (name, value)| cargo.env(*name, value));
        counts_nothing(lesson.stand_in.compiles_for(cargo))
    }

    fn count(&self, program: &mut Program) {
        self.counts.take_from(program);
    }

    fn report(&self, _: &Build, stop: &Stop) -> CliResult<()> {
        if let Some(merged) = self.counts.merged(&self.llvm_profdata, stop)? {
            let _is_the_first = self.merged.set(merged);
        }
        Ok(())
    }
}
