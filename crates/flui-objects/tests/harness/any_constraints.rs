//! A contract of every type under inputs drawn at random, one property for each row.

use flui_foundation::testing::goals::cases;
use proptest::prelude::*;
use proptest::test_runner::TestRunner;

use super::configuration::{BuildTree, ROWS};

/// Holds `contract` for the tree of each row under what `any` draws, and fails with every row that
/// breaks it, each with the smallest input found.
pub(super) fn each_row<S: Strategy>(
    any: &S,
    contract: impl Fn(&'static str, BuildTree, S::Value) -> Result<(), String>,
) {
    let failures: Vec<String> = ROWS
        .iter()
        .filter_map(|(name, tree)| {
            let mut runner = TestRunner::new(ProptestConfig {
                failure_persistence: None,
                ..ProptestConfig::with_cases(cases(256))
            });
            let held = runner.run(any, |input| {
                contract(name, *tree, input).map_err(TestCaseError::fail)
            });
            held.err().map(|error| format!("{name}: {error}"))
        })
        .collect();
    assert!(
        failures.is_empty(),
        "{} row(s) break the contract:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
