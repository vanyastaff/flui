//! Shared contract table runner.

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};

type Case = (&'static str, fn());

/// Names the table row a child process runs alone (see `child_process`).
#[allow(
    dead_code,
    reason = "a test binary that includes this file without `child_process` never names a child row"
)]
pub(crate) const CHILD_ROW: &str = "FLUI_CHILD_ROW";

thread_local! {
    /// The row `run_cases` is running on this thread, so a row that starts
    /// child processes can tell each child which row to run.
    static CURRENT_ROW: Cell<Option<&'static str>> = const { Cell::new(None) };
}

/// The table row running on this thread, if any.
#[allow(
    dead_code,
    reason = "a test binary that includes this file without `child_process` never reads the row"
)]
pub(crate) fn current_row() -> Option<&'static str> {
    CURRENT_ROW.with(Cell::get)
}

/// Runs every row, then panics once naming each row that failed.
///
/// In a child process that names its row, runs that row alone: the rest of
/// the table is the parent's, and running it again only delays the child.
pub fn run_cases(family: &str, cases: &[Case]) {
    let child_row = std::env::var(CHILD_ROW).ok();
    if let Some(row) = &child_row {
        assert!(
            cases.iter().any(|(name, _)| name == row),
            "{family}: no row named {row}"
        );
    }
    let mut failures = Vec::new();
    for (name, case) in cases {
        if child_row.as_deref().is_some_and(|row| row != *name) {
            continue;
        }
        // A table run inside a row restores that row afterwards.
        let outer = CURRENT_ROW.with(|row| row.replace(Some(name)));
        let outcome = catch_unwind(AssertUnwindSafe(case));
        CURRENT_ROW.with(|row| row.set(outer));
        if let Err(payload) = outcome {
            let message = payload
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| payload.downcast_ref::<&str>().copied())
                .unwrap_or("<non-string panic payload>");
            failures.push(format!("  {name}: {message}"));
        }
    }
    assert!(
        failures.is_empty(),
        "{family}: {} of {} rows failed:\n{}",
        failures.len(),
        cases.len(),
        failures.join("\n")
    );
}
