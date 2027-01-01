//! Integration tests for `flui completions` command.
//!
//! Tests that shell completion scripts are generated correctly.

use predicates::prelude::*;

use crate::harness::flui;

#[test]
fn completions_bash() {
    flui()
        .args(["completions", "bash"])
        .assert()
        .success()
        .stdout(predicate::str::contains("complete"));
}
