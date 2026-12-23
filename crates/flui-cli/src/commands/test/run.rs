//! One run of `flui test`: what it builds, lists and runs, in what order, and what comes of it.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::num::NonZeroUsize;
use std::time::{Duration, Instant};

use serde_json::json;

use super::TestOptions;
use super::harness_args::HarnessArgs;
use super::harness_report::{Case, Failure, HarnessReport, Outcome, Reported, Totals};
use super::last_failed::{LastFailed, TestName};
use super::narration::Narration;
use super::output_tail::Tail;
use super::pool::{self, Event, Job, Ran, Rules};
use super::programs::{self, Listed, Listing, Program, Project, Scope, Unlisted};
use crate::error::{CliError, CliResult};
use crate::interrupt;
use crate::output_lines::Lines;
use crate::process_tree::{End, follow};
use crate::runner::CargoCommand;
use crate::ui;

/// The variable the standard harness takes its thread count from.
const HARNESS_THREADS: &str = "RUST_TEST_THREADS";

/// One run of `flui test`.
#[derive(Debug)]
pub(super) struct Run<'a> {
    project: &'a Project,
    options: &'a TestOptions,
    args: HarnessArgs,
    totals: Totals,
    /// How many tests have a name the run was given, whether they are run or not.
    matched: u64,
    /// How many tests were to run and did not.
    unrun: usize,
    last_failed: LastFailed,
    /// Why a cargo that no test failed failed.
    failure: Option<CliError>,
    started: Instant,
    narration: Narration,
}

/// What a run runs, and what it leaves out by the tests' own attributes.
#[derive(Debug, Default)]
struct Planned<'a> {
    jobs: Vec<Job<'a>>,
    ignored: Vec<(&'a Program, Vec<String>)>,
}

impl<'a> Run<'a> {
    pub(super) fn new(project: &'a Project, options: &'a TestOptions, args: HarnessArgs) -> Self {
        Self {
            project,
            options,
            args,
            totals: Totals::default(),
            matched: 0,
            unrun: 0,
            last_failed: LastFailed::read(project.target_directory()),
            failure: None,
            started: Instant::now(),
            narration: Narration::new(),
        }
    }

    pub(super) fn totals(&self) -> Totals {
        self.totals
    }

    pub(super) fn took(&self) -> Duration {
        self.started.elapsed()
    }

    /// Runs the tests of `scope`, each `cargo` a new `cargo test` of the project, and keeps which
    /// failed.
    ///
    /// # Errors
    ///
    /// [`CliError::TestsFailed`] when a test failed or the tests do not build,
    /// [`CliError::Interrupted`] when the user stopped the run, [`CliError::NoTestMatches`] when no
    /// test has the name asked for, and cargo's own failure.
    pub(super) fn execute(
        &mut self,
        scope: Scope,
        cargo: &impl Fn() -> CargoCommand,
    ) -> CliResult<()> {
        let project = self.project;
        self.last_failed.forget(|test| match &test.package {
            Some(package) => project.holds(package, &test.target) == Some(false),
            None => project.holds_examples(&test.target) == Some(false),
        });
        if self.options.failed && self.last_failed.is_empty() {
            ui::info("No test failed when it last ran")?;
            return Ok(());
        }
        let ran = self.run(scope, cargo);
        if let Err(error) = self.last_failed.write() {
            ui::debug(format!("the failed tests were not kept: {error}"));
        }
        ran.and_then(|()| self.verdict())
    }

    fn run(&mut self, scope: Scope, cargo: &impl Fn() -> CargoCommand) -> CliResult<()> {
        let Some(programs) = self.programs(scope, cargo)? else {
            return Ok(());
        };
        let rules = self.rules(&programs);
        let listings =
            programs::listings(&programs, &self.args, available_parallelism(), rules.limit);
        let planned = self.plan(&programs, listings)?;
        self.unrun = planned.jobs.len();
        ui::emit(
            "test.plan",
            &json!({ "tests": planned.jobs.len(), "at_once": rules.at_once }),
        );
        self.narration.expect(planned.jobs.len());
        let ran = self.run_planned(&planned, &rules, scope, cargo);
        self.narration
            .done(&self.totals, self.unrun, self.started.elapsed());
        if self.totals.failed > 0 && !self.last_failed.holds_foreign() {
            ui::info("Run them again: flui test --failed")?;
        }
        ran
    }

    /// The programs of `scope` that this machine starts, once cargo built them all and ran those
    /// built for another; `None` when the project has none.
    fn programs(
        &mut self,
        scope: Scope,
        cargo: &impl Fn() -> CargoCommand,
    ) -> CliResult<Option<Vec<Program>>> {
        let Some(takes) = self.project.arguments(scope) else {
            return Ok(None);
        };
        let taking = |takes: &[&str]| {
            takes
                .iter()
                .fold(cargo(), |cargo, &argument| cargo.arg(argument))
        };
        let built = self.project.build(taking(&takes))?;
        if built.is_empty() {
            return Ok(Some(Vec::new()));
        }
        let has_foreign = built.iter().any(|built| !built.is_native);
        if has_foreign && (self.options.failed || self.options.shard.is_some()) {
            return Err(CliError::Usage(
                "`--failed` and `--shard` choose among tests this machine runs itself, and the \
                 project builds for another target, whose tests cargo's runner starts"
                    .to_owned(),
            ));
        }
        // Without the documentation examples, which cargo would run here too.
        let takes = match scope {
            Scope::All => vec!["--tests"],
            Scope::Unit | Scope::Integration => takes,
        };
        let (collecting, starts) = self.project.collecting(taking(&takes))?;
        let arguments = self.args.whole(self.args.names.clone(), self.args.threads);
        let collecting = collecting.separator_args(arguments);
        let ran = self.run_whole(collecting, has_foreign && self.args.shows_output, |_| {});
        // Nothing else has run yet, so what failed is of the programs built for another target.
        let has_failed = self.totals.failed > 0 || self.failure.is_some();
        let are_all = scope == Scope::All && self.args.choosing.is_empty();
        if has_failed || are_all || !has_foreign {
            self.last_failed.foreign_ran(has_foreign && has_failed);
        }
        let _is_told = ran?;
        self.project.programs(&built, &starts).map(Some)
    }

    /// Runs what `planned` holds, then the documentation examples `scope` takes.
    fn run_planned(
        &mut self,
        planned: &Planned<'_>,
        rules: &Rules,
        scope: Scope,
        cargo: &impl Fn() -> CargoCommand,
    ) -> CliResult<()> {
        let jobs = &planned.jobs;
        if !self.is_over() {
            pool::run(jobs, rules, |event| match event {
                Event::Started(at) => self.narration.started(jobs[at].name()),
                Event::Slow(at, since) => self.narration.slow(jobs[at].name(), since),
                Event::Ended(at, ran) => {
                    self.unrun -= 1;
                    self.ran(&jobs[at], ran);
                }
            });
        }
        self.tell_ignored(&planned.ignored, rules.limit)?;
        // The first part takes them: cargo runs them all or by name.
        if scope == Scope::All
            && self.options.shard.is_none_or(|shard| shard.takes(0))
            && self.project.has_examples()
            && !self.is_over()
        {
            self.examples(cargo())?;
        }
        Ok(())
    }

    /// The run starts no more: the user stopped it, or a failure did under `--fail-fast`.
    fn is_over(&self) -> bool {
        let has_failed = self.totals.failed > 0 || self.failure.is_some();
        interrupt::is_set() || (self.options.fail_fast && has_failed)
    }

    /// What the tests that ran make of the run.
    fn verdict(&mut self) -> CliResult<()> {
        if interrupt::is_set() {
            return Err(CliError::Interrupted);
        }
        let Totals {
            failed,
            filtered_out,
            ..
        } = self.totals;
        if failed > 0 {
            return Err(CliError::TestsFailed);
        }
        if let Some(failure) = self.failure.take() {
            return Err(failure);
        }
        // A misspelt name is not a pass. The tests that failed last time may pass now, and of the
        // parts of a run only the first hears of every test.
        let hears_of_all =
            !self.options.failed && self.options.shard.is_none_or(|part| part.takes(0));
        if hears_of_all && !self.args.names.is_empty() && self.matched == 0 && filtered_out > 0 {
            return Err(CliError::NoTestMatches {
                selection: self.args.names.join(" "),
                tests: filtered_out,
            });
        }
        Ok(())
    }

    /// What of `programs`, whose tests are `listings`, runs: the tests that failed last time first.
    fn plan<'p>(
        &mut self,
        programs: &'p [Program],
        listings: Vec<Option<Result<Listing, Unlisted>>>,
    ) -> CliResult<Planned<'p>> {
        let options = self.options;
        let mut held: BTreeMap<(Option<String>, String), BTreeSet<String>> = BTreeMap::new();
        let mut planned = Planned::default();
        let mut first = Vec::new();
        let mut place = 0;
        for (program, listing) in programs.iter().zip(listings) {
            let whole = Job {
                program,
                test: None,
            };
            let mut was_unlisted = false;
            let tests = match listing {
                None => vec![None],
                Some(Ok(listing)) => {
                    self.totals.filtered_out += listing.filtered_out;
                    let names: BTreeSet<String> =
                        listing.tests.iter().map(|test| test.name.clone()).collect();
                    self.matched += names.len() as u64;
                    // The program did not list its tests last time, and they have not run since: they
                    // are to run first until each has. A run that knows but some of them leaves it.
                    was_unlisted = !names.contains(whole.name())
                        && self.last_failed.contains(&whole.test_name());
                    if was_unlisted && listing.filtered_out == 0 {
                        for test in listing.tests.iter().filter(|test| !test.is_ignored) {
                            let job = Job {
                                program,
                                test: Some(test.name.clone()),
                            };
                            self.last_failed.ran(job.test_name(), true);
                        }
                    }
                    if listing.filtered_out == 0 {
                        held.insert(
                            (program.target.package.clone(), program.target.label.clone()),
                            names,
                        );
                    }
                    listing.tests.into_iter().map(Some).collect()
                }
                Some(Err(Unlisted::Interrupted)) => return Err(CliError::Interrupted),
                Some(Err(Unlisted::Failed(why))) => {
                    self.ran(&whole, Ran::never(why));
                    continue;
                }
            };
            let mut names_ignored = Vec::new();
            for test in tests {
                place += 1;
                if options.shard.is_some_and(|shard| !shard.takes(place - 1)) {
                    continue;
                }
                let is_ignored = test.as_ref().is_some_and(|test| test.is_ignored);
                let job = Job {
                    program,
                    test: test.map(|Listed { name, .. }| name),
                };
                let has_failed =
                    self.last_failed.contains(&job.test_name()) || (was_unlisted && !is_ignored);
                if options.failed && !has_failed {
                    self.totals.filtered_out += 1;
                } else if is_ignored && !options.failed {
                    // It is not to run, so it is not to run again.
                    self.last_failed.ran(job.test_name(), false);
                    names_ignored.extend(job.test);
                } else if has_failed {
                    first.push(job);
                } else {
                    planned.jobs.push(job);
                }
            }
            if !names_ignored.is_empty() {
                planned.ignored.push((program, names_ignored));
            }
        }
        self.last_failed.forget(|test| {
            held.get(&(test.package.clone(), test.target.clone()))
                .is_some_and(|names| !names.contains(&test.name))
        });
        planned.jobs.splice(0..0, first);
        Ok(planned)
    }

    /// How the tests of `programs` are run.
    fn rules(&self, programs: &[Program]) -> Rules {
        let options = self.options;
        let args = &self.args;
        let at_once = if args.shows_output {
            NonZeroUsize::MIN
        } else {
            options
                .jobs
                .or(args.threads)
                // As cargo starts them with it: it may stand in cargo's configuration.
                .or_else(|| programs.first()?.variable(HARNESS_THREADS)?.parse().ok())
                .unwrap_or_else(available_parallelism)
        };
        Rules {
            at_once,
            limit: Duration::from_secs(options.timeout_secs.get()),
            retries: options.retries,
            stops_at_failure: options.fail_fast,
            shows_output: args.shows_output,
            arguments: args.all.clone(),
            passed_on: args.passed_on.clone(),
        }
    }

    /// `job` ended: its test is told of, or those a whole program told of itself.
    fn ran(&mut self, job: &Job<'_>, ran: Ran) {
        let has_failed = ran.outcome.is_failure();
        self.last_failed.ran(job.test_name(), has_failed);
        let mut has_told_failed = false;
        let mut has_told_why = false;
        let has_told = !ran.told.is_empty();
        for reported in ran.told {
            match &reported {
                Reported::Case(case) => has_told_failed |= case.outcome.is_failure(),
                Reported::Failure(_) => has_told_why = true,
                Reported::Text(_) => {}
            }
            self.told(reported);
        }
        // A program that told of its tests is one more only when it failed and none of them did:
        // it was cut short.
        if has_told && (has_told_failed || !has_failed) {
            return;
        }
        let case = Case {
            target: job.program.target.clone(),
            name: job.name().to_owned(),
            outcome: ran.outcome,
            reason: None,
            duration_ms: Some(super::millis(ran.took)),
            attempts: (ran.attempts > 1).then_some(ran.attempts),
        };
        if case.outcome == Outcome::Passed && self.args.shows_passed_output {
            self.narration.output(&case, &ran.printed.text);
        }
        let failure = (has_failed && !has_told_why).then(|| Failure {
            target: case.target.clone(),
            name: case.name.clone(),
            output: ran.printed.text,
            truncated: ran.printed.is_cut,
        });
        self.told(Reported::Case(case));
        if let Some(failure) = failure {
            self.told(Reported::Failure(failure));
        }
    }

    /// Counts and says what one report told.
    fn told(&mut self, reported: Reported) {
        match reported {
            Reported::Case(case) => {
                match case.outcome {
                    Outcome::Passed => self.totals.passed += 1,
                    Outcome::Failed | Outcome::TimedOut => self.totals.failed += 1,
                    Outcome::Ignored => self.totals.ignored += 1,
                }
                ui::emit("test.case", &case);
                self.narration.ended(&case);
            }
            Reported::Failure(failure) => {
                ui::emit("test.failure", &failure);
                self.narration.failure(&failure);
            }
            Reported::Text(line) => ui::debug(line),
        }
    }

    /// Tells of the ignored tests of each program, with the reason an attribute gives, which the
    /// harness says where it is asked for the test and not told to run it.
    fn tell_ignored(
        &mut self,
        ignored: &[(&Program, Vec<String>)],
        limit: Duration,
    ) -> CliResult<()> {
        /// How many tests one command names, within the length Windows takes.
        const AT_ONCE: usize = 64;

        for (program, names) in ignored {
            for names in names.chunks(AT_ONCE) {
                let mut report = HarnessReport::of(program.target.clone());
                let mut reasons = BTreeMap::new();
                let mut lines = Lines::default();
                let command = program.command(names.iter().map(String::as_str).chain(["--exact"]));
                let end = follow(command, Some(limit), |chunk| {
                    lines.push(chunk, &mut |line| {
                        report.read(line, &mut |reported| {
                            if let Reported::Case(case) = reported {
                                reasons.insert(case.name, case.reason);
                            }
                        });
                    });
                });
                if matches!(end, Ok(End::Interrupted)) {
                    return Err(CliError::Interrupted);
                }
                for name in names {
                    self.told(Reported::Case(Case {
                        target: program.target.clone(),
                        name: name.clone(),
                        outcome: Outcome::Ignored,
                        reason: reasons.remove(name).flatten(),
                        duration_ms: None,
                        attempts: None,
                    }));
                }
            }
        }
        Ok(())
    }

    /// Runs the documentation examples with `cargo`: rustdoc builds and runs them itself.
    fn examples(&mut self, cargo: CargoCommand) -> CliResult<()> {
        let project = self.project;
        let is_ours = |test: &TestName| {
            test.package.is_none() && project.holds_examples(&test.target).is_some()
        };
        let mut names = self.args.names.clone();
        if self.options.failed {
            let failed = self.last_failed.examples().filter(|test| {
                is_ours(test)
                    && (names.is_empty() || names.iter().any(|name| test.name.contains(name)))
            });
            names = failed.map(|test| item_of(&test.name).to_owned()).collect();
            if names.is_empty() {
                return Ok(());
            }
        }
        let at_once = self.options.jobs.or(self.args.threads);
        let mut cargo = cargo
            .arg("--doc")
            .separator_args(self.args.whole(names, at_once));
        if !self.options.fail_fast {
            cargo = cargo.arg("--no-fail-fast");
        }
        let mut has_failed: BTreeMap<TestName, bool> = BTreeMap::new();
        let shows_output = self.args.shows_output || self.args.shows_passed_output;
        let is_told = self.run_whole(cargo, shows_output, |case| {
            *has_failed.entry(TestName::of_example(case)).or_default() |= case.outcome.is_failure();
        });
        // An example that a run of them all does not hear of is no more.
        if matches!(is_told, Ok(true)) && self.args.choosing.is_empty() && !self.is_over() {
            self.last_failed.forget(is_ours);
        }
        for (test, has_failed) in has_failed {
            self.last_failed.ran(test, has_failed);
        }
        is_told.map(drop)
    }

    /// Runs `cargo`, a `cargo test`, and tells of the tests the programs it starts report, handing
    /// `each` every one; the other lines it says are written out as they come where they
    /// `are_shown`. Whether every test that ran was told: a cargo that failed fails the run whatever
    /// its programs report, and where they do not account for it the end of what it said is written
    /// out.
    fn run_whole(
        &mut self,
        cargo: CargoCommand,
        are_shown: bool,
        mut each: impl FnMut(&Case),
    ) -> CliResult<bool> {
        self.narration.clear();
        let mut report = HarnessReport::default();
        let mut said = Tail::default();
        let mut failed = 0;
        let mut told = |reported: Reported| match reported {
            Reported::Text(line) => {
                if are_shown {
                    let _ = writeln!(std::io::stderr().lock(), "{line}");
                } else {
                    said.push(line.as_bytes());
                    said.push(b"\n");
                }
                ui::debug(line);
            }
            reported => {
                if let Reported::Case(case) = &reported {
                    failed += u64::from(case.outcome.is_failure());
                    self.matched += 1;
                    each(case);
                }
                self.told(reported);
            }
        };
        let ran = cargo
            .arg("--color=never")
            // A quiet cargo names no program and has each report in dots.
            .env("CARGO_TERM_QUIET", "false")
            .run_lines(|line| report.read(line, &mut told));
        report.end(&mut told);
        let totals = report.totals();
        self.totals.targets += totals.targets;
        self.totals.filtered_out += totals.filtered_out;
        match ran {
            Ok(_) => Ok(true),
            Err(CliError::Interrupted) => Err(CliError::Interrupted),
            Err(error) => {
                let is_told = failed > 0 && failed == totals.failed && report.cut_short() == 0;
                if !is_told {
                    let _ = std::io::stderr()
                        .lock()
                        .write_all(said.finish().text.as_bytes());
                }
                self.failure.get_or_insert(error);
                Ok(is_told)
            }
        }
    }
}

fn available_parallelism() -> NonZeroUsize {
    std::thread::available_parallelism().unwrap_or(NonZeroUsize::MIN)
}

/// What names a documentation example to rustdoc, from its name, `src/lib.rs - path::item`: the path
/// of its item, or the file of one at its head. Rustdoc splits what it is given at spaces, so the
/// whole name would not do, and it runs with the example those whose names hold this.
fn item_of(example: &str) -> &str {
    match example.rsplit_once(" -") {
        Some((_, item)) if !item.trim().is_empty() => item.trim(),
        Some((file, _)) => file,
        None => example,
    }
}

#[cfg(test)]
mod tests {
    use super::item_of;

    #[test]
    fn an_example_is_run_by_its_item_or_its_file() {
        for (name, item) in [
            ("src/lib.rs - one::Two::three", "one::Two::three"),
            ("src/lib.rs -", "src/lib.rs"),
            ("src/a - b.rs - c", "c"),
        ] {
            assert_eq!(item_of(name), item, "{name}");
        }
    }
}
