//! With `FLUI_TEST_RECOMPUTE` set, the end of a test holds its tree to the frame a reassemble
//! computes whole (ADR-0406 §3).
//!
//! A test cannot set the variable for itself while other tests run beside it, so the test is its
//! own parent: it runs this binary again filtered to itself, with the variable set and without.

use std::process::Command;

use flui_protocol::report::{Outcome, UnpassedCheck};
use flui_testing::scenario::{TestReport, TestWindow, Tester};
use flui_widgets::{Column, Text};

use crate::recompute::{Planted, another_label, another_size};

/// The variable a child run is told apart by; its value says whether the end recomputes.
const CHILD: &str = "FLUI_RECOMPUTE_AT_THE_END_CHILD";

/// Why the end of a test failed its `recompute` check; `None` where it made none or passed.
fn recompute(ended: Result<(), TestReport>) -> Option<String> {
    let report = ended.err()?;
    let mut checks = report.unpassed.iter().map(UnpassedCheck::check);
    checks.find_map(|check| match &check.outcome {
        Outcome::Failed { reason } if check.name == "recompute" => Some(reason.clone()),
        _ => None,
    })
}

/// A tree beside a planted view, whose knob is turned once the tree settled when `turned`.
fn beside(planted: Planted, turned: bool, observed: bool) -> Option<String> {
    let Planted { view, turn } = planted;
    let tree = Column::new((view, Text::new("beside")));
    if observed {
        let mut t = Tester::mount(tree);
        drop(t.settle());
        if turned {
            turn();
        }
        recompute(t.try_finish())
    } else {
        let mut t = Tester::mount_unobserved(tree, TestWindow::default());
        drop(t.settle());
        if turned {
            turn();
        }
        recompute(t.try_finish())
    }
}

/// A stale result fails the end of its test, named by its seam, with an agent attached to the
/// window and with none. A tree with no stale result passes, and so does every tree where the
/// variable is empty.
///
/// Fails if an end makes no recomputation, if it makes one unasked, or if its failure does not
/// name what is stale.
#[test]
fn a_stale_result_fails_the_end_of_its_test() {
    let test = "recompute_at_the_end::a_stale_result_fails_the_end_of_its_test";
    let Some(asked) = std::env::var_os(CHILD) else {
        for asked in ["1", ""] {
            let output = Command::new(std::env::current_exe().expect("the binary has a path"))
                .args([test, "--exact", "--nocapture"])
                .env("FLUI_TEST_RECOMPUTE", asked)
                .env(CHILD, asked)
                .output()
                .expect("the test binary runs");
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && stdout.contains("1 passed"),
                "asked by {asked:?}: {stdout}{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        return;
    };
    for observed in [true, false] {
        assert_eq!(beside(another_size(), false, observed), None);
        let stale = beside(another_size(), true, observed);
        if asked.is_empty() {
            assert_eq!(stale, None, "observed {observed}: nobody asked");
        } else {
            let stale = stale.expect("the stale size fails the end");
            assert!(
                stale.contains("size=10x10") && stale.contains("size=30x10"),
                "observed {observed}: {stale}"
            );
        }
    }
    let unheard = beside(another_label(), true, true);
    assert_eq!(unheard.is_some(), !asked.is_empty(), "{unheard:?}");
}
