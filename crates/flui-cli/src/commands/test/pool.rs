//! Runs tests many at once, each in a process of its own.
//!
//! A process per test costs its start, a few milliseconds, and buys what one process for all
//! cannot give: a test that hangs is stopped alone, one that aborts names itself, and none sees a
//! global another one set.

use std::io::Write as _;
use std::num::NonZeroUsize;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use super::goldens::TestLog;
use super::harness_report::{HarnessReport, Outcome, Reported};
use super::last_failed::TestName;
use super::output_tail::{Printed, Tail};
use super::programs::Program;
use crate::interrupt::Stop;
use crate::output_lines::Lines;
use crate::process_tree::{End, ProcessTree, follow};
use crate::ui;

/// The code a test process ends with when its test failed.
const TEST_FAILED: i32 = 101;

/// What the harness writes before it runs one test.
const ITS_START: &str = "running 1 test";

/// How long a test runs before a run says that it is still waiting for it.
const SLOW: Duration = Duration::from_secs(60);

/// How often a run looks for a test that became slow.
const SLOW_CHECK: Duration = Duration::from_secs(1);

/// What one process runs.
#[derive(Debug)]
pub(super) struct Job<'a> {
    pub(super) program: &'a Program,
    /// The test; none for a program without the standard harness, which runs whole.
    pub(super) test: Option<String>,
}

impl Job<'_> {
    /// How the run names it: a whole program by its own name.
    pub(super) fn name(&self) -> &str {
        self.test.as_deref().unwrap_or(&self.program.name)
    }

    /// The names a rebuild keeps.
    pub(super) fn test_name(&self) -> TestName {
        TestName {
            package: self.program.target.package.clone(),
            target: self.program.target.label.clone(),
            name: self.name().to_owned(),
        }
    }
}

/// How tests are run.
#[derive(Debug)]
pub(super) struct Rules {
    /// How many run at once.
    pub(super) at_once: NonZeroUsize,
    /// How long one test may run. A whole program holds any number of tests, and has no limit.
    pub(super) limit: Duration,
    /// How many more times a test that failed is run.
    pub(super) retries: u32,
    /// Start no test after the first failure.
    pub(super) stops_at_failure: bool,
    /// Tests write to the terminal rather than into the report.
    pub(super) shows_output: bool,
    /// The arguments of a program without the standard harness.
    pub(super) arguments: Vec<String>,
    /// The arguments of a test's own process, after its name.
    pub(super) passed_on: Vec<String>,
    /// What ends the run early.
    pub(super) stop: Stop,
}

/// How a job ended.
#[derive(Debug)]
pub(super) struct Ran {
    pub(super) outcome: Outcome,
    /// How long the last attempt took.
    pub(super) took: Duration,
    /// How many times it ran.
    pub(super) attempts: u32,
    pub(super) printed: Printed,
    /// What its last attempt came to with the files it holds something against, as it says so in the log.
    pub(super) goldens: String,
    /// The tests a whole program told of.
    pub(super) told: Vec<Reported>,
}

impl Ran {
    /// The end of a job that did not start, for the reason `why`.
    pub(super) fn never(why: String) -> Self {
        Self {
            outcome: Outcome::Failed,
            took: Duration::ZERO,
            attempts: 1,
            goldens: String::new(),
            printed: Printed {
                text: why,
                is_cut: false,
            },
            told: Vec::new(),
        }
    }
}

/// What a run says while it goes.
#[derive(Debug)]
pub(super) enum Event {
    Started(usize),
    /// It has run for longer than most do.
    Slow(usize, Duration),
    Ended(usize, Ran),
}

/// Runs `jobs` in their order under `rules`, and tells of each by its place among them. Once the word
/// to stop comes, those under way are stopped and the rest do not start, and neither is told to have
/// ended.
pub(super) fn run(jobs: &[Job<'_>], rules: &Rules, mut told: impl FnMut(Event)) {
    let next = AtomicUsize::new(0);
    let is_stopped = AtomicBool::new(false);
    let (events, received) = mpsc::channel::<Event>();
    std::thread::scope(|scope| {
        for _ in 0..rules.at_once.get().min(jobs.len()) {
            let events = events.clone();
            let (next, is_stopped) = (&next, &is_stopped);
            scope.spawn(move || {
                while !is_stopped.load(Ordering::SeqCst) && !rules.stop.is_set() {
                    let at = next.fetch_add(1, Ordering::SeqCst);
                    let Some(job) = jobs.get(at) else { return };
                    if events.send(Event::Started(at)).is_err() {
                        return;
                    }
                    let Some(ran) = attempt(job, rules) else {
                        is_stopped.store(true, Ordering::SeqCst);
                        return;
                    };
                    if rules.stops_at_failure && ran.outcome.is_failure() {
                        is_stopped.store(true, Ordering::SeqCst);
                    }
                    if events.send(Event::Ended(at, ran)).is_err() {
                        return;
                    }
                }
            });
        }
        drop(events);

        let mut running: Vec<(usize, Instant, bool)> = Vec::new();
        loop {
            match received.recv_timeout(SLOW_CHECK) {
                Ok(event) => {
                    match &event {
                        Event::Started(at) => running.push((*at, Instant::now(), false)),
                        Event::Ended(at, _) => running.retain(|(of, ..)| of != at),
                        Event::Slow(..) => {}
                    }
                    told(event);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            for (at, since, is_told) in &mut running {
                if !*is_told && since.elapsed() >= SLOW {
                    *is_told = true;
                    told(Event::Slow(*at, since.elapsed()));
                }
            }
        }
    });
}

/// Runs `job` until it passes or has no try left; `None` when the run was stopped before that, but for
/// a test that failed until a user stopped it.
fn attempt(job: &Job<'_>, rules: &Rules) -> Option<Ran> {
    let mut failed: Option<Ran> = None;
    loop {
        let attempts = failed.as_ref().map_or(0, |failed| failed.attempts) + 1;
        let started = Instant::now();
        let ended = match &job.test {
            Some(name) => run_test(job.program, name, rules)
                .map(|(outcome, printed, goldens)| (outcome, printed, goldens, Vec::new())),
            None => run_program(job.program, rules),
        };
        let Some((outcome, printed, goldens, told)) = ended else {
            // A user who stops the run is told that the test failed. In a watch it runs again, and
            // may pass.
            return failed.filter(|_| !rules.stop.is_supersedable());
        };
        let ran = Ran {
            outcome,
            took: started.elapsed(),
            attempts,
            printed,
            goldens,
            told,
        };
        if !outcome.is_failure() || attempts > rules.retries {
            return Some(ran);
        }
        failed = Some(ran);
    }
}

/// Runs the test `name` of `program`, with what it said in the log of its goldens; `None` when the run was
/// stopped.
fn run_test(program: &Program, name: &str, rules: &Rules) -> Option<(Outcome, Printed, String)> {
    // Uncaptured, so what the test printed is there when it aborts or is stopped; quiet, so the
    // harness adds the least of its own; an ignored test is here because the run asked for it.
    let its_own = [
        name,
        "--exact",
        "--include-ignored",
        "--nocapture",
        "--quiet",
    ];
    let passed_on = rules.passed_on.iter().map(String::as_str);
    let mut command = program.command(its_own.into_iter().chain(passed_on));
    let log = TestLog::of(program, &mut command);
    let its_goldens = || log.map_or_default(TestLog::end);
    if rules.shows_output {
        // Under `--json` standard output is the events'.
        if ui::is_json() {
            command.stdout(Stdio::from(std::io::stderr()));
        }
        let end =
            ProcessTree::spawn(command, Some(rules.limit), &rules.stop).and_then(ProcessTree::wait);
        let goldens = its_goldens();
        let (outcome, why) = judge(end, rules.limit)?;
        let text = why.unwrap_or_default();
        let is_cut = false;
        return Some((outcome, Printed { text, is_cut }, goldens));
    }
    let mut tail = Tail::default();
    let end = follow(command, Some(rules.limit), &rules.stop, |chunk| {
        tail.push(chunk);
    });
    let goldens = its_goldens();
    let (outcome, why) = judge(end, rules.limit)?;
    let mut printed = tail.finish();
    // A flag passed on may have the harness do something else, and end well.
    let has_run = printed.is_cut || printed.text.contains(ITS_START);
    let (outcome, why) = if outcome == Outcome::Passed && !has_run {
        let why = "its process ended without running it".to_owned();
        (Outcome::Failed, Some(why))
    } else {
        (outcome, why)
    };
    printed.text = without_harness(&printed.text, name);
    Some((outcome, printed.and(why), goldens))
}

/// What the end of a test's process says of the test, and what its output does not say of it;
/// `None` when the run was stopped.
fn judge(end: std::io::Result<End>, limit: Duration) -> Option<(Outcome, Option<String>)> {
    Some(match end {
        Ok(End::Ended(status)) if status.success() => (Outcome::Passed, None),
        Ok(End::Ended(status)) if status.code() == Some(TEST_FAILED) => (Outcome::Failed, None),
        Ok(End::Ended(status)) => (
            Outcome::Failed,
            Some(format!("its process ended early: {status}")),
        ),
        Ok(End::OverTime) => (
            Outcome::TimedOut,
            Some(format!("it was stopped after {} s", limit.as_secs())),
        ),
        Ok(End::Interrupted) => return None,
        Err(error) => (
            Outcome::Failed,
            Some(format!("its process failed: {error}")),
        ),
    })
}

/// Runs a program without the standard harness, whose report may be in the standard form, with what it said in
/// the log of its goldens; `None` when the run was stopped.
fn run_program(
    program: &Program,
    rules: &Rules,
) -> Option<(Outcome, Printed, String, Vec<Reported>)> {
    let mut command = program.command(&rules.arguments);
    let log = TestLog::of(program, &mut command);
    let mut report = HarnessReport::of(program.target.clone());
    let mut told = Vec::new();
    let mut lines = Lines::default();
    let mut tail = Tail::default();
    let mut keep = |reported: Reported| {
        if !matches!(reported, Reported::Text(_)) {
            told.push(reported);
        }
    };
    let end = follow(command, None, &rules.stop, |chunk| {
        lines.push(chunk, &mut |line: &str| report.read(line, &mut keep));
        if rules.shows_output {
            let _ = std::io::stderr().lock().write_all(chunk);
        } else {
            tail.push(chunk);
        }
    });
    let goldens = log.map_or_default(TestLog::end);
    lines.finish(&mut |line: &str| report.read(line, &mut keep));
    report.end(&mut keep);
    let (outcome, why) = match end {
        Ok(End::Ended(status)) if status.success() => (Outcome::Passed, None),
        Ok(End::Ended(status)) => (Outcome::Failed, Some(format!("it ended with {status}"))),
        Ok(End::Interrupted) => return None,
        Ok(End::OverTime) => unreachable!("BUG: a run without a limit is not over it"),
        Err(error) => (Outcome::Failed, Some(format!("it failed: {error}"))),
    };
    Some((outcome, tail.finish().and(why), goldens, told))
}

/// What the test `name` printed, without the lines the harness writes around it.
fn without_harness(printed: &str, name: &str) -> String {
    let printed = printed.replace("\r\n", "\n");
    let after_head = printed
        .split_once("running 1 test\n")
        .filter(|(before, _)| before.trim().is_empty())
        .map_or(printed.as_str(), |(_, rest)| rest);
    let list = format!("\nfailures:\n    {name}\n\ntest result: ");
    let Some((said, _)) = after_head.rsplit_once(&list) else {
        // A test that passed ends with a dot and the totals, one that aborted with neither.
        return after_head
            .rsplit_once("\ntest result: ")
            .map_or(after_head, |(said, _)| {
                said.trim_end().strip_suffix('.').unwrap_or(said)
            })
            .trim_end()
            .to_owned();
    };
    let verdict = format!("{name} --- FAILED\n");
    let (said, note) = said.rsplit_once(&verdict).unwrap_or((said, ""));
    // What the harness says of the failure itself, that a panic did not come.
    let note = note.trim().strip_prefix("failures:").unwrap_or(note).trim();
    let note = note
        .strip_prefix(&format!("---- {name} stdout ----"))
        .unwrap_or(note)
        .trim();
    [said.trim_end(), note]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<&str>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::without_harness;

    /// The harness's own lines, as Rust 1.100 writes them, are not what the test printed.
    #[test]
    fn a_tests_output_is_what_the_test_printed() {
        crate::test_cases::run_cases(&[
            ("a panic", || {
                assert_eq!(
                    without_harness(
                        "\nrunning 1 test\nprinted\n\nthread 'fails' (1) panicked at \
                             src/lib.rs:4:53:\none is one\nfails --- FAILED\n\nfailures:\n\n\
                             failures:\n    fails\n\ntest result: FAILED. 0 passed; 1 failed\n\n",
                        "fails",
                    ),
                    "printed\n\nthread 'fails' (1) panicked at src/lib.rs:4:53:\none is one"
                );
            }),
            ("a panic that did not come", || {
                assert_eq!(
                    without_harness(
                        "\nrunning 1 test\nno_panic --- FAILED\n\nfailures:\n\n---- no_panic \
                             stdout ----\nnote: test did not panic as expected\n\nfailures:\n    \
                             no_panic\n\ntest result: FAILED. 0 passed; 1 failed\n\n",
                        "no_panic",
                    ),
                    "note: test did not panic as expected"
                );
            }),
            ("an abort", || {
                assert_eq!(without_harness("\nrunning 1 test\nbefore\n", "a"), "before");
            }),
            ("a pass", || {
                assert_eq!(
                    without_harness(
                        "\nrunning 1 test\nfrom passes\n.\ntest result: ok. 1 passed\n\n",
                        "passes",
                    ),
                    "from passes"
                );
            }),
        ]);
    }
}
