//! `flui test`: cargo builds the project's test programs, and each test runs in a process of its
//! own, those that failed last time first.

mod app_sources;
mod built_of;
mod counts;
mod coverage;
mod goldens;
mod harness_args;
mod harness_report;
mod host_runner;
mod instrumentation;
mod junit;
mod last_failed;
mod narration;
mod output_tail;
mod own_files;
mod pool;
mod programs;
mod review;
mod run;
mod sources;
mod training;
mod up_to_date;
mod watch;

use std::ffi::OsString;
use std::num::{NonZeroU64, NonZeroUsize};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::error::{CliError, CliResult, ResultExt};
use crate::interrupt::{self, Stop};
use crate::runner::CargoCommand;
use crate::ui;
use console::style;
use coverage::Coverage;
use flui_driver::references::Pending;
use goldens::Goldens;
use harness_args::HarnessArgs;
use harness_report::Totals;
use instrumentation::Instrumentation;
use last_failed::TestName;
use programs::{Project, Scope};
use run::Run;
use serde::Serialize;
use serde_json::json;
use up_to_date::UpToDate;

pub(crate) use goldens::GoldenPolicy;
pub(crate) use programs::{COLLECT_VARIABLE, collect};
pub(crate) use training::{Lesson, train};

/// The variable that names the root a scenario tester writes the capture of a failed step under
/// (ADR-0406 §2).
const CAPTURE_ROOT: &str = "FLUI_TEST_CAPTURE";

/// The variable that makes a scenario tester write the capture of every step that returns too.
const CAPTURE_EVERY: &str = "FLUI_TEST_CAPTURE_EVERY";

/// How long one test may run, unless `--timeout` says otherwise.
pub(crate) const DEFAULT_TIMEOUT_SECS: NonZeroU64 = NonZeroU64::new(300).unwrap();

/// Options of `flui test`.
#[derive(Debug, Clone)]
pub(crate) struct TestOptions {
    /// Optional test name filter.
    pub(crate) filter: Option<String>,
    /// Run only the tests inside the library and the binaries.
    pub(crate) unit: bool,
    /// Run only the tests in `tests/`.
    pub(crate) integration: bool,
    /// Build the tests in release mode.
    pub(crate) release: bool,
    /// Run only the tests that failed when they last ran.
    pub(crate) failed: bool,
    /// How many tests run at once; as many as the machine runs threads when `None`.
    pub(crate) jobs: Option<NonZeroUsize>,
    /// How long one test may run, in seconds.
    pub(crate) timeout_secs: NonZeroU64,
    /// How many more times a test that failed is run.
    pub(crate) retries: u32,
    /// Start no test after the first failure.
    pub(crate) fail_fast: bool,
    /// The part of the tests to run.
    pub(crate) shard: Option<Shard>,
    /// Write the capture of every step that returns, not only of a failed one.
    pub(crate) capture: bool,
    /// What is asked of the frames the tests hold against their pictures.
    pub(crate) goldens: GoldenPolicy,
    /// Run nothing: show what the runs left changed, and ask what of it to take.
    pub(crate) review: bool,
    /// The file what waits is written to as one HTML page, ahead of the questions.
    pub(crate) page: Option<PathBuf>,
    /// Arguments of the test harness after `--`.
    pub(crate) harness_args: Vec<String>,
    /// Go on after the run: each save runs the tests it reaches.
    pub(crate) watch: bool,
    /// The file the run is reported to as JUnit's XML.
    pub(crate) junit: Option<PathBuf>,
    /// Count the lines of the project the tests run.
    pub(crate) coverage: Option<CoverageReport>,
}

/// Where the lines the tests run are reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CoverageReport {
    /// In the directory cargo builds into.
    WithTheBuild,
    To(PathBuf),
}

impl From<OsString> for CoverageReport {
    /// The report `--coverage=FILE` names; no name is that of `--coverage` alone.
    fn from(file: OsString) -> Self {
        if file.is_empty() {
            Self::WithTheBuild
        } else {
            Self::To(file.into())
        }
    }
}

/// One part of the tests, so several machines run all of them: `2/3` is the second of three.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Shard {
    index: usize,
    of: usize,
}

impl Shard {
    fn takes(self, at: usize) -> bool {
        at % self.of == self.index - 1
    }
}

impl std::str::FromStr for Shard {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.split_once('/')
            .and_then(|(index, of)| {
                let (index, of) = (index.parse().ok()?, of.parse().ok()?);
                (1..=of).contains(&index).then_some(Self { index, of })
            })
            .ok_or_else(|| "name a part as 1/3, the first of three".to_owned())
    }
}

/// What the runs of the tests of the project in `directory` left changed, for the commands that answer for
/// it beside `flui test --review`.
///
/// # Errors
///
/// There is no project there, or its directory cannot be found.
pub(crate) fn pending_of(directory: PathBuf) -> CliResult<Pending> {
    pending(&Project::at(directory)?)
}

fn pending(project: &Project) -> CliResult<Pending> {
    Pending::try_of(project.target_directory(), project.root())
        .context("failed to find the workspace")
}

/// Execute the test command.
///
/// # Errors
///
/// Returns `CliError::TestsFailed` if a test fails and `CliError::TestsNotBuilt` if they do not build.
pub(crate) fn execute(options: &TestOptions) -> CliResult<()> {
    let directory = std::env::current_dir().context("failed to find the current directory")?;
    if options.review {
        return review::review(&Project::at(directory)?, options.page.as_deref());
    }
    let args = HarnessArgs::try_of(options.filter.as_deref(), &options.harness_args)
        .map_err(CliError::Usage)?;
    let scope = match (options.unit, options.integration) {
        (true, _) => Scope::Unit,
        (_, true) => Scope::Integration,
        _ => Scope::All,
    };
    if args.asks {
        return ask(options, args, &Project::at(directory)?, scope);
    }
    let coverage = match &options.coverage {
        Some(CoverageReport::To(file)) => Some(file),
        _ => None,
    };
    for report in options.junit.iter().chain(coverage) {
        remove_earlier(report)?;
    }
    interrupt::listen();
    ui::intro(style(" flui test ").on_yellow().black())?;
    let request = Request {
        options,
        args,
        scope,
    };
    if options.watch {
        let watched = watch::watch(&directory, &request);
        if watched.is_ok() {
            ui::outro("The watch ended")?;
        }
        return watched;
    }
    // Asked for at once: each starts a program.
    let (project, revision) = std::thread::scope(|scope| {
        let revision = scope.spawn(|| revision(&directory));
        let project = Project::at(directory.clone());
        (project, revision.join().unwrap_or_default())
    });
    let project = project?;
    let coverage = options.coverage.as_ref();
    let coverage = coverage
        .map(|report| Coverage::try_of(&project, report))
        .transpose()?;
    let of = Of {
        project: &project,
        revision: revision.as_ref(),
        instrumentation: coverage
            .as_ref()
            .map(|coverage| -> &dyn Instrumentation { coverage }),
    };
    let told = request.run(of, &Stop::default(), None);
    match &told.end {
        Ok(()) if told.passed == 0 => ui::outro("No test ran")?,
        Ok(()) => ui::outro(style("All tests passed").green())?,
        // The user who stopped it is told so by the command line's end.
        Err(CliError::Interrupted) => {}
        Err(CliError::NoTestMatches { .. } | CliError::Usage(_)) => {
            ui::outro_cancel("No test ran")?;
        }
        Err(CliError::TestsNotBuilt) => ui::outro_cancel("The tests do not build")?,
        Err(CliError::TestsFailed) => ui::outro_cancel("Tests failed")?,
        Err(_) => ui::outro_cancel("The run failed")?,
    }
    told.end
}

/// Removes the report of an earlier run: a run that comes to no end would leave it as its own.
///
/// # Errors
///
/// When it cannot be removed, as the new one could not be written either.
fn remove_earlier(file: &Path) -> CliResult<()> {
    match std::fs::remove_file(file) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(CliError::command_failed(
                format!("failed to replace the report {}: {error}", file.display()),
                None,
            ))
        }
        _ => Ok(()),
    }
}

/// The tests a user asked for.
#[derive(Debug)]
struct Request<'a> {
    options: &'a TestOptions,
    args: HarnessArgs,
    scope: Scope,
}

/// What a run is of.
#[derive(Debug, Clone, Copy)]
struct Of<'a> {
    project: &'a Project,
    /// What its tree is at.
    revision: Option<&'a Revision>,
    /// What the tests count while they run.
    instrumentation: Option<&'a dyn Instrumentation>,
}

/// What came of one run.
#[derive(Debug)]
struct RunSummary {
    end: CliResult<()>,
    passed: u64,
    /// The tests that still fail in what a run of a watch left out.
    failed_before: Vec<String>,
}

impl Request<'_> {
    /// Runs the tests of a project until `stop`: all of them, or in a watch those `up_to_date` does
    /// not hold.
    fn run(&self, of: Of<'_>, stop: &Stop, up_to_date: Option<&mut UpToDate>) -> RunSummary {
        let Of {
            project,
            revision,
            instrumentation,
        } = of;
        let options = self.options;
        // A root the caller set wins; otherwise the root is the project's, named for its commit.
        let (root, is_set) = match std::env::var_os(CAPTURE_ROOT) {
            Some(root) => (PathBuf::from(root), true),
            None => (capture_root(project.target_directory(), revision), false),
        };
        ui::emit(
            "test.start",
            &json!({ "captures": root.to_string_lossy(), "every_step": options.capture }),
        );
        if up_to_date.is_none() {
            let _ = ui::info(format!("Captures: {}", style(root.display()).cyan()));
        }
        let goldens = match Goldens::try_in(project.target_directory(), options.goldens) {
            Ok(goldens) => goldens,
            Err(end) => {
                return RunSummary {
                    end: Err(end),
                    passed: 0,
                    failed_before: Vec::new(),
                };
            }
        };
        let cargo = || {
            let mut cargo = goldens.held(cargo_test(options).stopped_by(stop));
            if !is_set {
                cargo = cargo.env(CAPTURE_ROOT, OsString::from(&root));
            }
            if options.capture {
                cargo = cargo.env(CAPTURE_EVERY, "1");
            }
            match instrumentation {
                Some(instrumentation) => instrumentation.counted(cargo),
                None => cargo,
            }
        };

        let mut run = Run::new(project, options, &self.args, stop);
        if let Some(up_to_date) = up_to_date {
            run = run.after(up_to_date);
        }
        if let Some(instrumentation) = instrumentation {
            run = run.counting(instrumentation);
        }
        let mut end = run.execute(self.scope, &cargo);
        let told_goldens = goldens.report(project, end.is_ok());
        end = end.and(told_goldens);
        if let Some(file) = &options.junit
            && let Err(error) = run.junit().write(file, run.took(), end.as_ref().err())
        {
            let failure = CliError::command_failed(
                format!("failed to write the report {}: {error}", file.display()),
                None,
            );
            end = end.and(Err(failure));
        }
        let totals = run.totals();
        let failed_before = run.failed_before();
        let exit_code = end.as_ref().err().map(CliError::exit_code);
        ui::emit(
            "test.done",
            &Done {
                ok: end.is_ok() && failed_before.is_empty(),
                exit_code: exit_code.filter(|_| !stop.is_supersedable()),
                overtaken: stop.is_set() && !interrupt::is_set(),
                duration_ms: millis(run.took()),
                totals,
                failed_before: failed_before.len(),
            },
        );
        RunSummary {
            end,
            passed: totals.passed,
            failed_before: failed_before.iter().map(TestName::to_string).collect(),
        }
    }
}

/// A `cargo test` of the profile `options` names.
fn cargo_test(options: &TestOptions) -> CargoCommand {
    let cargo = CargoCommand::test();
    if options.release {
        cargo.release()
    } else {
        cargo
    }
}

/// Has the harness say what it is asked for, its list or its help, as `cargo test` does.
fn ask(options: &TestOptions, args: HarnessArgs, project: &Project, scope: Scope) -> CliResult<()> {
    let is_of_a_run = options.failed
        || options.shard.is_some()
        || options.watch
        || options.goldens != GoldenPolicy::Verified;
    let has_a_report = options.junit.is_some() || options.coverage.is_some();
    if ui::is_json() || is_of_a_run || has_a_report {
        return Err(CliError::Usage(
            "the harness answers `--list` and `--help` as text and of every test: they go without \
             `--json`, `--failed`, `--shard`, `--watch`, `--goldens`, `--bless`, `--junit` and \
             `--coverage`"
                .to_owned(),
        ));
    }
    let Some(takes) = project.arguments(scope) else {
        return Ok(());
    };
    let cargo = takes
        .into_iter()
        .fold(cargo_test(options), CargoCommand::arg);
    cargo.separator_args(args.all).run().map(drop)
}

fn millis(took: Duration) -> u64 {
    u64::try_from(took.as_millis()).unwrap_or(u64::MAX)
}

/// The `test.done` event: how the run ended.
#[derive(Debug, Serialize)]
struct Done {
    ok: bool,
    /// The code `flui` exits with, of a run that failed. A watch goes on.
    #[serde(skip_serializing_if = "Option::is_none")]
    exit_code: Option<i32>,
    /// A save or a key ended this run of a watch, and the next one takes its place.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    overtaken: bool,
    duration_ms: u64,
    #[serde(flatten)]
    totals: Totals,
    /// How many tests still fail in what a run of a watch left out.
    #[serde(skip_serializing_if = "is_zero")]
    failed_before: usize,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde hands the field by reference"
)]
fn is_zero(count: &usize) -> bool {
    *count == 0
}

/// The commit a project's tree is at, and whether the tree differs from it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Revision {
    /// The commit's abbreviated hash.
    commit: String,
    /// The tracked files differ from the commit.
    dirty: bool,
}

/// The revision of the git work tree that holds `dir`, or `None` outside one or without git.
fn revision(dir: &Path) -> Option<Revision> {
    let git = |args: &[&str]| {
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };
    let commit = git(&["rev-parse", "--short=12", "HEAD"])?;
    let dirty = !git(&["status", "--porcelain", "--untracked-files=no"])?.is_empty();
    Some(Revision { commit, dirty })
}

/// The root `flui test` names in [`CAPTURE_ROOT`]: one directory under the target directory per
/// revision, so the runs of two commits are two roots that `diff -r` sets side by side, and a
/// second run of one commit replaces the first test by test (ADR-0406 §2). A tree that is no git
/// work tree has one root, `worktree`.
fn capture_root(target: &Path, revision: Option<&Revision>) -> PathBuf {
    let name = revision.map_or_else(
        || "worktree".to_owned(),
        |revision| {
            if revision.dirty {
                format!("{}-dirty", revision.commit)
            } else {
                revision.commit.clone()
            }
        },
    );
    target.join("flui-captures").join(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_is_named_by_its_place_and_their_number() {
        for (text, takes) in [
            ("1/3", Some([true, false, false, true])),
            ("3/3", Some([false, false, true, false])),
            ("1/1", Some([true; 4])),
            ("0/3", None),
            ("4/3", None),
            ("2", None),
            ("-1/3", None),
        ] {
            let shard = text.parse::<Shard>().ok();
            assert_eq!(
                shard.map(|shard| [0, 1, 2, 3].map(|at| shard.takes(at))),
                takes,
                "{text}"
            );
        }
    }

    #[test]
    fn each_revision_has_its_own_root() {
        let target = Path::new("target");
        let clean = Revision {
            commit: "0123456789ab".to_owned(),
            dirty: false,
        };
        let dirty = Revision {
            dirty: true,
            ..clean.clone()
        };
        for (revision, expected) in [
            (Some(&clean), "target/flui-captures/0123456789ab"),
            (Some(&dirty), "target/flui-captures/0123456789ab-dirty"),
            (None, "target/flui-captures/worktree"),
        ] {
            assert_eq!(capture_root(target, revision), Path::new(expected));
        }
    }

    #[test]
    fn a_directory_outside_a_work_tree_has_no_revision() {
        let outside = tempfile::tempdir().expect("a scratch directory");
        assert_eq!(revision(outside.path()), None);
    }
}
