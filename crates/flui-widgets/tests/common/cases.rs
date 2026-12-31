//! Shared contract table runner.

use std::panic::{AssertUnwindSafe, catch_unwind};

use flui_foundation::testing::child;

type Case = (&'static str, fn());

/// Runs every row, then panics once naming each row that failed.
///
/// Each row is a [`child::part`] of the test: the child process of one row runs that row alone.
pub fn run_cases(family: &str, cases: &[Case]) {
    let mut failures = Vec::new();
    for (name, case) in cases {
        let outcome = catch_unwind(AssertUnwindSafe(|| child::part(name, case)));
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
