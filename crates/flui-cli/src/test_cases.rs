//! Runner for table-driven tests: each row is a named scenario, every row runs,
//! and the failure report names each row that failed.

/// Runs every `(name, scenario)` row and panics with the names of the rows that
/// failed.
pub(crate) fn run_cases(cases: &[(&str, fn())]) {
    let mut failures = Vec::new();
    for (name, case) in cases {
        if let Err(caught) = flui_foundation::panic::catch(case) {
            let message = caught.text().unwrap_or("non-string panic payload");
            failures.push(format!("case `{name}` failed: {message}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
