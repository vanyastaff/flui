//! Runner for in-crate table-driven tests: each row is a named scenario, and
//! a failing row is reported under its name.

type Case = (&'static str, fn());

/// Runs every row, then panics once naming each row that failed.
pub(crate) fn run_cases(family: &str, cases: &[Case]) {
    let mut failures = Vec::new();
    for (name, case) in cases {
        if let Err(payload) = flui_foundation::panic::catch(case) {
            let message = payload.text().unwrap_or("<non-string panic payload>");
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
