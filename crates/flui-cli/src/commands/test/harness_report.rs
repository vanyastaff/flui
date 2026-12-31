//! What a `cargo test` run says, read line by line: which test target runs, how each of its tests
//! ended, and what a failed one printed.
//!
//! The harness's own machine format is unstable, so this reads the text a person sees. Its
//! stdout is read merged with cargo's stderr in the order they were written, which is what ties a
//! test to its target: cargo names the target on stderr before it starts it.

use std::path::PathBuf;

use serde::Serialize;

use super::output_tail::{Printed, Tail};

/// What a line of the run told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Reported {
    /// A test ended.
    Case(Case),
    /// What a failed test printed; it follows the [`Case`](Self::Case)s of its target.
    Failure(Failure),
    /// A line that says nothing about one test: cargo's progress, a compiler's diagnostic, what
    /// a test printed uncaptured.
    Text(String),
}

/// One test target as cargo names it when it starts it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub(super) struct Target {
    /// The target's kind and source, `unittests src/lib.rs` or `tests/main.rs`, or `doc-tests`
    /// with the crate's name.
    #[serde(rename = "target")]
    pub(super) label: String,
    /// The package the target is of; none for documentation tests, whose target names the crate.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) package: Option<String>,
    /// The test executable; none for documentation tests.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) executable: Option<String>,
}

/// How a test ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Outcome {
    /// It passed.
    Passed,
    /// It failed.
    Failed,
    /// It ran past its limit and was stopped.
    TimedOut,
    /// It did not run.
    Ignored,
}

impl Outcome {
    /// Whether it fails the run.
    pub(super) fn is_failure(self) -> bool {
        matches!(self, Self::Failed | Self::TimedOut)
    }
}

impl std::fmt::Display for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(package) = &self.package {
            write!(f, "{package} ")?;
        }
        f.write_str(&self.label)
    }
}

/// One test's end.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct Case {
    /// The target the test is of.
    #[serde(flatten)]
    pub(super) target: Target,
    /// The test's path in its target.
    pub(super) name: String,
    /// How it ended.
    pub(super) outcome: Outcome,
    /// Why it was ignored, when its attribute says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) reason: Option<String>,
    /// How long it ran; unknown of a test another program ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) duration_ms: Option<u64>,
    /// How many times it ran, when not once.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) attempts: Option<u32>,
    /// The references it holds something against that this machine could not verify, whatever it ended with.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) unverified: Vec<PathBuf>,
}

/// What a failed test printed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct Failure {
    /// The target the test is of.
    #[serde(flatten)]
    pub(super) target: Target,
    /// The test's path in its target.
    pub(super) name: String,
    /// The end of its captured output ([`Tail`]).
    pub(super) output: String,
    /// The output is longer than what is kept.
    pub(super) truncated: bool,
}

/// How many tests ended each way, over every target that ran.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub(super) struct Totals {
    /// The targets that started: none when the build failed.
    pub(super) targets: u64,
    /// The tests that passed.
    pub(super) passed: u64,
    /// The tests that failed.
    pub(super) failed: u64,
    /// The tests that did not run.
    pub(super) ignored: u64,
    /// The tests a filter left out.
    pub(super) filtered_out: u64,
}

/// Reads a run's lines in order and says what each told.
#[derive(Debug, Default)]
pub(super) struct HarnessReport {
    target: Target,
    totals: Totals,
    /// The test whose name the harness wrote without its end: with one test thread it writes the
    /// name first, and what the test prints uncaptured comes between.
    started: Option<String>,
    /// The part of the report that repeats what the passed tests printed is being read.
    repeats_passed: bool,
    /// The failed test whose output is being read.
    failure: Option<(String, Tail)>,
    /// The target's count has not come.
    is_open: bool,
    /// How many targets another followed without their count.
    cut_short: u64,
}

impl HarnessReport {
    /// The report of `target`'s own output, which no line of cargo's heads.
    pub(super) fn of(target: Target) -> Self {
        Self {
            target,
            ..Self::default()
        }
    }

    /// How the tests read so far ended, by each target's own count.
    pub(super) fn totals(&self) -> Totals {
        self.totals
    }

    /// How many targets were heard to start and not to count their tests: each was cut short, or
    /// does not report in this form.
    pub(super) fn cut_short(&self) -> u64 {
        self.cut_short + u64::from(self.is_open)
    }

    /// Read one line, without its line ending, handing `told` what it says.
    pub(super) fn read(&mut self, line: &str, told: &mut impl FnMut(Reported)) {
        // A list of names ends the last test's output.
        if line == "failures:" || line == "successes:" {
            self.close_failure(told);
            self.repeats_passed = line == "successes:";
            return;
        }
        let ends_them = target_totals(line).is_some() || target_heading(line).is_some();
        if self.repeats_passed && !ends_them {
            told(Reported::Text(line.to_owned()));
            return;
        }
        if let Some(name) = failure_heading(line) {
            self.close_failure(told);
            self.failure = Some((name.to_owned(), Tail::default()));
            return;
        }
        if let Some((_, output)) = &mut self.failure {
            output.push(line.as_bytes());
            output.push(b"\n");
            return;
        }
        if let Some(target) = target_heading(line) {
            self.target = target;
            self.totals.targets += 1;
            self.started = None;
            self.cut_short = self.cut_short();
            self.is_open = true;
            self.repeats_passed = false;
        } else if let Some(totals) = target_totals(line) {
            self.totals.passed += totals.passed;
            self.totals.failed += totals.failed;
            self.totals.ignored += totals.ignored;
            self.totals.filtered_out += totals.filtered_out;
            self.started = None;
            self.is_open = false;
            self.repeats_passed = false;
        } else if let Some((name, end)) = case_line(line) {
            if let Some((outcome, reason)) = ending(end) {
                self.started = None;
                told(Reported::Case(self.case(name, outcome, reason)));
                return;
            }
            self.started = Some(name.to_owned());
        } else if let Some((outcome, reason)) = ending(line)
            && let Some(name) = self.started.take()
        {
            told(Reported::Case(self.case(&name, outcome, reason)));
            return;
        }
        told(Reported::Text(line.to_owned()));
    }

    /// The run's output ended: a process killed amid its report leaves a failure open.
    pub(super) fn end(&mut self, told: &mut impl FnMut(Reported)) {
        self.close_failure(told);
    }

    fn close_failure(&mut self, told: &mut impl FnMut(Reported)) {
        if let Some((name, output)) = self.failure.take() {
            let Printed { text, is_cut } = output.finish();
            told(Reported::Failure(Failure {
                target: self.target.clone(),
                name,
                output: text.trim_start_matches('\n').trim_end().to_owned(),
                truncated: is_cut,
            }));
        }
    }

    fn case(&self, name: &str, outcome: Outcome, reason: Option<&str>) -> Case {
        Case {
            target: self.target.clone(),
            name: name.to_owned(),
            outcome,
            reason: reason.map(str::to_owned),
            duration_ms: None,
            attempts: None,
            unverified: Vec::new(),
        }
    }
}

/// `---- path::of::test stdout ----`, which opens a failed test's output.
fn failure_heading(line: &str) -> Option<&str> {
    line.strip_prefix("---- ")?.strip_suffix(" stdout ----")
}

/// `     Running unittests src/lib.rs (target/debug/deps/app-0123)` or `   Doc-tests app`, cargo's
/// status line for the target it starts.
fn target_heading(line: &str) -> Option<Target> {
    let line = line.trim_start();
    if let Some(name) = line.strip_prefix("Doc-tests ") {
        return Some(Target {
            label: format!("doc-tests {name}"),
            package: None,
            executable: None,
        });
    }
    let (target, executable) = line
        .strip_prefix("Running ")?
        .strip_suffix(')')?
        .rsplit_once(" (")?;
    Some(Target {
        label: target.to_owned(),
        package: None,
        executable: Some(executable.to_owned()),
    })
}

/// `test path::of::test ... `, with what follows it.
fn case_line(line: &str) -> Option<(&str, &str)> {
    let (name, end) = line.strip_prefix("test ")?.split_once(" ... ")?;
    let name = [" - should panic", " - compile fail", " - compile"]
        .iter()
        .find_map(|expectation| name.strip_suffix(expectation))
        .unwrap_or(name);
    Some((name, end))
}

/// The word a test's line ends with, and the reason an ignored one gives.
fn ending(text: &str) -> Option<(Outcome, Option<&str>)> {
    // `--report-time` puts the time after the word.
    let word = text.split_once(" <").map_or(text, |(word, _time)| word);
    match word {
        "ok" => Some((Outcome::Passed, None)),
        "FAILED" => Some((Outcome::Failed, None)),
        "ignored" => Some((Outcome::Ignored, None)),
        _ => Some((Outcome::Ignored, Some(text.strip_prefix("ignored, ")?))),
    }
}

/// `test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in
/// 0.00s`, which ends a target.
fn target_totals(line: &str) -> Option<Totals> {
    let (_verdict, counts) = line.strip_prefix("test result: ")?.split_once(". ")?;
    let count = |of: &str| {
        counts
            .split("; ")
            .find_map(|part| part.strip_suffix(of)?.trim_end().parse::<u64>().ok())
    };
    Some(Totals {
        targets: 0,
        passed: count("passed")?,
        failed: count("failed")?,
        ignored: count("ignored")?,
        filtered_out: count("filtered out").unwrap_or(0),
    })
}

#[cfg(test)]
mod tests {
    use super::{Case, Failure, HarnessReport, Outcome, Reported, Target, Totals};

    fn read(text: &str) -> (Vec<Reported>, Totals) {
        let mut report = HarnessReport::default();
        let mut told = Vec::new();
        for line in text.lines() {
            report.read(line, &mut |reported| told.push(reported));
        }
        report.end(&mut |reported| told.push(reported));
        (told, report.totals())
    }

    fn unit_tests() -> Target {
        Target {
            label: "unittests src/lib.rs".to_owned(),
            package: None,
            executable: Some("target/debug/deps/app-01".to_owned()),
        }
    }

    fn case(target: Target, name: &str, outcome: Outcome) -> Case {
        Case {
            target,
            name: name.to_owned(),
            outcome,
            reason: None,
            duration_ms: None,
            attempts: None,
            unverified: Vec::new(),
        }
    }

    fn text(line: &str) -> Reported {
        Reported::Text(line.to_owned())
    }

    /// Two targets of one run: each test is told with the target cargo named before it, a failed
    /// one's output follows, and the counts are the targets' own.
    #[test]
    fn each_test_is_told_with_its_target_and_a_failed_ones_output() {
        let (told, totals) = read(
            "\
   Compiling app v0.1.0 (/app)
     Running unittests src/lib.rs (target/debug/deps/app-01)

running 4 tests
test tests::adds ... ok
test tests::draws ... ignored, needs a window
test tests::panics - should panic ... ok
test tests::subtracts ... FAILED

failures:

---- tests::subtracts stdout ----

thread 'tests::subtracts' panicked at src/lib.rs:5:9:
test inner ... ok
left: 1


failures:
    tests::subtracts

test result: FAILED. 2 passed; 1 failed; 1 ignored; 0 measured; 3 filtered out; finished in 0.00s

   Doc-tests app

running 1 test
test src/lib.rs - add (line 3) - compile ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s
",
        );
        let told: Vec<Reported> = told
            .into_iter()
            .filter(|reported| !matches!(reported, Reported::Text(_)))
            .collect();
        let documentation = Target {
            label: "doc-tests app".to_owned(),
            package: None,
            executable: None,
        };
        assert_eq!(
            told,
            [
                Reported::Case(case(unit_tests(), "tests::adds", Outcome::Passed)),
                Reported::Case(Case {
                    reason: Some("needs a window".to_owned()),
                    ..case(unit_tests(), "tests::draws", Outcome::Ignored)
                }),
                Reported::Case(case(unit_tests(), "tests::panics", Outcome::Passed)),
                Reported::Case(case(unit_tests(), "tests::subtracts", Outcome::Failed)),
                Reported::Failure(Failure {
                    target: unit_tests(),
                    name: "tests::subtracts".to_owned(),
                    output: "thread 'tests::subtracts' panicked at src/lib.rs:5:9:\n\
                             test inner ... ok\nleft: 1"
                        .to_owned(),
                    truncated: false,
                }),
                Reported::Case(case(
                    documentation,
                    "src/lib.rs - add (line 3)",
                    Outcome::Passed
                )),
            ]
        );
        assert_eq!(
            totals,
            Totals {
                targets: 2,
                passed: 3,
                failed: 1,
                ignored: 1,
                filtered_out: 3,
            }
        );
    }

    /// With one test thread the harness writes a test's name before it runs it, and what the test
    /// prints uncaptured comes before the word it ends with. A word with no test open is text.
    #[test]
    fn a_test_that_prints_uncaptured_ends_at_the_word_that_ends_it() {
        let (told, _) = read(
            "\
ok
     Running unittests src/lib.rs (target/debug/deps/app-01)
test tests::prints ... hello
world
ok
ok
test tests::slow has been running for over 60 seconds
test tests::timed ... ok <0.012s>",
        );
        assert_eq!(
            told,
            [
                text("ok"),
                text("     Running unittests src/lib.rs (target/debug/deps/app-01)"),
                text("test tests::prints ... hello"),
                text("world"),
                Reported::Case(case(unit_tests(), "tests::prints", Outcome::Passed)),
                text("ok"),
                text("test tests::slow has been running for over 60 seconds"),
                Reported::Case(case(unit_tests(), "tests::timed", Outcome::Passed)),
            ]
        );
    }

    /// A second failure's heading ends the first one's output, and a target that went before it
    /// ended a test leaves the test untold: the next target's output does not end it.
    #[test]
    fn what_was_left_open_does_not_run_into_what_follows() {
        let (told, _) = read(
            "\
test tests::aborts ... gone
     Running unittests src/lib.rs (target/debug/deps/app-01)
ok
---- tests::one stdout ----
first
---- tests::two stdout ----
second",
        );
        let failure = |name: &str, output: &str| {
            Reported::Failure(Failure {
                target: unit_tests(),
                name: name.to_owned(),
                output: output.to_owned(),
                truncated: false,
            })
        };
        assert_eq!(
            told,
            [
                text("test tests::aborts ... gone"),
                text("     Running unittests src/lib.rs (target/debug/deps/app-01)"),
                text("ok"),
                failure("tests::one", "first"),
                failure("tests::two", "second"),
            ]
        );
    }

    /// What a failed test printed is told without the blank lines around it, and a run killed amid
    /// it still tells what it read.
    #[test]
    fn an_output_keeps_its_own_blank_lines() {
        let (told, _) = read("---- loud stdout ----\n\na\n\nb\n");
        let [Reported::Failure(failure)] = told.as_slice() else {
            panic!("one failure: {told:?}");
        };
        assert_eq!(
            (failure.output.as_str(), failure.truncated),
            ("a\n\nb", false)
        );
    }

    /// `--show-output` repeats what the passed tests printed, which is no failure whatever it says,
    /// and the failures after it are told.
    #[test]
    fn what_a_passed_test_printed_is_no_failure() {
        let mut report = HarnessReport::default();
        let mut told = Vec::new();
        for line in "\
     Running unittests src/lib.rs (target/debug/deps/app-01)
test passes ... ok
test fails ... FAILED

successes:

---- passes stdout ----
test inner ... FAILED


successes:
    passes

failures:

---- fails stdout ----
why

failures:
    fails

test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s"
            .lines()
        {
            report.read(line, &mut |reported| {
                if !matches!(reported, Reported::Text(_)) {
                    told.push(reported);
                }
            });
        }
        assert_eq!(
            told,
            [
                Reported::Case(case(unit_tests(), "passes", Outcome::Passed)),
                Reported::Case(case(unit_tests(), "fails", Outcome::Failed)),
                Reported::Failure(Failure {
                    target: unit_tests(),
                    name: "fails".to_owned(),
                    output: "why".to_owned(),
                    truncated: false,
                }),
            ]
        );
        assert_eq!(report.cut_short(), 0);
    }

    /// A target whose count does not come was cut short, whichever follows it.
    #[test]
    fn a_target_without_its_count_was_cut_short() {
        const START: &str = "   Doc-tests app";
        const COUNT: &str = "test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 \
                             filtered out; finished in 0.00s";

        for (lines, cut_short) in [
            (&[START, COUNT, START, COUNT, COUNT][..], 0),
            (&[START, START, COUNT], 1),
            (&[START, COUNT, START], 1),
            (&[START, START], 2),
        ] {
            let mut report = HarnessReport::default();
            for line in lines {
                report.read(line, &mut |_| {});
            }
            assert_eq!(report.cut_short(), cut_short, "{lines:?}");
        }
    }

    /// Only the line that ends a target counts its tests: what a test prints is never a total.
    #[test]
    fn a_printed_count_is_no_total() {
        let (told, totals) = read(
            "\
Half way. 3 passed; 1 failed; 0 ignored
test result: unknown
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 2 filtered out; finished in 0.00s",
        );
        assert_eq!(told.len(), 3, "each is text: {told:?}");
        assert_eq!(
            totals,
            Totals {
                targets: 0,
                passed: 1,
                failed: 0,
                ignored: 0,
                filtered_out: 2,
            }
        );
    }
}
