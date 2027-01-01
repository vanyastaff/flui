//! Integration tests for `flui completions` command.
//!
//! Tests that shell completion scripts are generated correctly.

use predicates::prelude::*;

use crate::harness::flui;

#[test]
fn bash_completions_are_generated() {
    flui()
        .args(["completions", "bash"])
        .assert()
        .success()
        .stdout(predicate::str::contains("complete"));
}
