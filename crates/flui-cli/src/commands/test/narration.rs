//! What a person reads of a run: a line that counts the tests while they run, each failure as it
//! comes, and how it all ended.

use std::fmt::Display;
use std::time::{Duration, Instant};

use console::{Term, style};

use super::harness_report::{Case, Failure, Outcome, Totals};
use crate::ui;

/// How often the counting line is written again at most.
const REDRAW: Duration = Duration::from_millis(50);

/// The narration of one run. Silent under `--json`; `--quiet` leaves the failures.
#[derive(Debug)]
pub(super) struct Narration {
    /// The terminal the counting line is on; none in a pipe, where nothing can be written over.
    terminal: Option<Term>,
    drawn: Option<Instant>,
    total: usize,
    ended: usize,
    failed: Vec<String>,
}

impl Narration {
    pub(super) fn new() -> Self {
        let terminal = Term::stderr();
        Self {
            terminal: (!ui::is_quiet() && terminal.is_term()).then_some(terminal),
            drawn: None,
            total: 0,
            ended: 0,
            failed: Vec::new(),
        }
    }

    /// The run runs `total` tests.
    pub(super) fn expect(&mut self, total: usize) {
        self.total = total;
    }

    /// `name` is running.
    pub(super) fn started(&mut self, name: &str) {
        let Some(terminal) = &self.terminal else {
            return;
        };
        if self.drawn.is_some_and(|drawn| drawn.elapsed() < REDRAW) {
            return;
        }
        self.drawn = Some(Instant::now());
        let failed = match self.failed.len() {
            0 => String::new(),
            failed => format!("  {}", style(format!("{failed} failed")).red()),
        };
        let line = format!("◇  {}/{}{failed}  {name}", self.ended, self.total);
        let columns = usize::from(terminal.size().1);
        let line = console::truncate_str(&line, columns.saturating_sub(1), "…");
        let _ = terminal.clear_line();
        let _ = terminal.write_str(&line);
    }

    /// `case` ended.
    pub(super) fn ended(&mut self, case: &Case) {
        self.ended += 1;
        let name = named(case);
        match case.outcome {
            Outcome::Failed | Outcome::TimedOut => self.failed.push(name),
            Outcome::Passed if case.attempts.is_some() => {
                let attempts = case.attempts.unwrap_or_default();
                self.clear();
                let _ = ui::warning(format!("Passed on attempt {attempts}: {name}"));
            }
            Outcome::Passed => {
                let took = case.duration_ms.unwrap_or_default();
                ui::debug(format!("passed in {took} ms: {name}"));
            }
            Outcome::Ignored => ui::debug(format!("ignored: {name}")),
        }
    }

    /// `name` has run for `since`, longer than most tests do.
    pub(super) fn slow(&self, name: impl Display, since: Duration) {
        self.clear();
        let _ = ui::warning(format!("Still running after {} s: {name}", since.as_secs()));
    }

    /// What the failed test of `failure` printed.
    pub(super) fn failure(&self, failure: &Failure) {
        if ui::is_json() {
            return;
        }
        self.clear();
        let Failure { target, name, .. } = failure;
        let cut = if failure.truncated { "…\n" } else { "" };
        let head = format!("{}  {}", style(name).bold(), style(target).dim());
        let _ = ui::error(format!("{head}\n{cut}{}", failure.output));
    }

    /// What the test of `case`, which passed, printed.
    pub(super) fn output(&self, case: &Case, printed: &str) {
        if !printed.is_empty() {
            self.clear();
            let _ = ui::info(format!("{}\n{printed}", named(case)));
        }
    }

    /// How the run ended, after `took`.
    pub(super) fn done(&self, totals: &Totals, not_run: usize, took: Duration) {
        self.clear();
        let mut counts = vec![format!("{} passed", totals.passed)];
        for (count, of) in [
            (totals.failed, "failed"),
            (totals.ignored, "ignored"),
            (totals.filtered_out, "filtered out"),
            (u64::try_from(not_run).unwrap_or(u64::MAX), "not run"),
        ] {
            if count > 0 {
                counts.push(format!("{count} {of}"));
            }
        }
        let counts = counts.join(", ");
        let _ = ui::info(format!("{counts} in {:.1} s", took.as_secs_f64()));
        if !self.failed.is_empty() && !ui::is_json() {
            let failed = self.failed.join("\n");
            let _ = ui::error(format!("Failed\n{failed}"));
        }
    }

    /// Takes the counting line away, for what is written next.
    pub(super) fn clear(&self) {
        if let Some(terminal) = &self.terminal {
            let _ = terminal.clear_line();
        }
    }
}

fn named(case: &Case) -> String {
    format!("{}  {}", case.name, case.target)
}
