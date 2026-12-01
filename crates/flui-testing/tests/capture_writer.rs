//! The tester's writer (ADR-0406 §2): the panicking form of a verb writes its step's capture
//! before it raises, under `<root>/<binary>/<test>/<tester>/<step>/`, and names it in the
//! diagnosis.
//!
//! The root is the variable `FLUI_TEST_CAPTURE`, which a test cannot set for itself while other
//! tests run beside it. So each test that raises runs twice: in the suite, where the variable is
//! not set and the diagnosis says so, and as the child of a test below that runs this binary
//! again with the variable set, filtered to that one test, and reads what it wrote.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use flui_foundation::panic::{FirstPanic, discard_payload};
use flui_testing::frame::{FrameCapture, Seam};
use flui_testing::scenario::{Tester, find, matcher::exists};
use flui_widgets::{Center, Column, Text};

use crate::recompute::{Planted, another_label};

/// The name of this test binary, without the hash cargo appends.
const BINARY: &str = "flui_testing_it";

/// The capture line of a diagnosis when the variable names no root.
const OFF: &str = "none: set FLUI_TEST_CAPTURE to a directory to write one";

/// The root a parent test set for this run, if any.
fn root() -> Option<PathBuf> {
    std::env::var_os("FLUI_TEST_CAPTURE").map(PathBuf::from)
}

/// The message `step` raised with: the step runs contained, the payload read and discarded.
fn raised(step: impl FnOnce()) -> String {
    let mut first = FirstPanic::new();
    assert!(first.contain(step).is_none(), "the step did not raise");
    let payload = first.into_payload().expect("a raise is a panic");
    let message = payload
        .downcast_ref::<String>()
        .cloned()
        .expect("a raise panics with its message");
    discard_payload(payload);
    message
}

/// The line of `message` that says what became of the step's capture.
fn capture_line(message: &str) -> &str {
    message
        .lines()
        .find_map(|line| line.strip_prefix("The frame's capture: "))
        .unwrap_or_else(|| panic!("no capture line in {message:?}"))
}

/// A window with one text: what every raising step below reads.
fn hello() -> Tester {
    Tester::mount(Center::new().child(Text::new("Hello")))
}

/// The directory `test`, a test of this file, writes its captures to under `root`.
fn test_directory(root: &Path, test: &str) -> PathBuf {
    root.join(BINARY).join(format!("capture_writer.{test}"))
}

/// The names of the entries of `directory`, sorted.
fn entries(directory: &Path) -> Vec<String> {
    let mut names = fs::read_dir(directory)
        .unwrap_or_else(|error| panic!("{}: {error}", directory.display()))
        .map(|entry| {
            entry
                .expect("the entry is readable")
                .file_name()
                .into_string()
                .expect("a capture's directory names are UTF-8")
        })
        .collect::<Vec<String>>();
    names.sort_unstable();
    names
}

/// The capture a raised `message` names, read back when this run has a root: its directory is
/// the one step directory of `tester`'s, and it holds the window's text.
fn assert_written(message: &str, test: &str, tester: u32) {
    let Some(root) = root() else {
        assert_eq!(capture_line(message), OFF);
        return;
    };
    let directory = test_directory(&root, test).join(tester.to_string());
    let steps = entries(&directory);
    let [step] = steps.as_slice() else {
        panic!("tester {tester} wrote {steps:?}, one step expected");
    };
    let path = directory.join(step);
    assert_eq!(
        capture_line(message),
        format!("written to {}", path.display())
    );
    let capture = FrameCapture::try_read(&path).expect("the capture reads back");
    assert_eq!(capture.taken_on().step.to_string(), *step);
    assert!(
        capture
            .record(Seam::Semantics)
            .expect("the window announces its text")
            .contains("Hello"),
        "the capture is of the window that raised"
    );
}

/// Run this binary's test `test` alone with `root` as the captures' root.
fn run_with_root(test: &str, root: &Path) {
    let output = Command::new(std::env::current_exe().expect("the test binary has a path"))
        .args([
            &format!("capture_writer::{test}"),
            "--exact",
            "--test-threads=1",
        ])
        .env("FLUI_TEST_CAPTURE", root)
        .output()
        .expect("the test binary runs");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{test}: {stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A verb and a call of its panicking form that raises on [`hello`]'s window.
struct Raising {
    verb: &'static str,
    raise: fn(&mut Tester),
}

/// Each raising verb writes its step's capture before it raises, the step's frame as it stands
/// after the verb refused, and names it in the diagnosis: an action whose target is missing, a
/// read, an expectation that runs out and the soft failures of `checks` at the end of its body.
///
/// Fails if a verb raises with no capture, or writes one that is not its step's.
#[test]
fn every_raising_verb_leaves_a_capture() {
    let rows = [
        Raising {
            verb: "tap",
            raise: |t| t.tap(&find::text("Absent")),
        },
        Raising {
            verb: "read",
            raise: |t| drop(t.read(&find::text("Absent"))),
        },
        Raising {
            verb: "expect",
            raise: |t| t.expect(&find::text("Absent"), exists()),
        },
        Raising {
            verb: "checks",
            raise: |t| t.checks(|checks| checks.expect(&find::text("Absent"), exists())),
        },
    ];
    for (tester, Raising { verb, raise }) in (1..).zip(rows) {
        let message = raised(|| {
            let mut t = hello();
            raise(&mut t);
        });
        assert!(message.contains(verb), "{verb}: {message}");
        assert_written(&message, "every_raising_verb_leaves_a_capture", tester);
    }
}

/// Two testers of one test write apart, each under its number.
///
/// Fails if the second tester writes over the first's directory.
#[test]
fn two_testers_of_a_test_write_apart() {
    for tester in 1..=2 {
        let message = raised(|| hello().tap(&find::text("Absent")));
        assert_written(&message, "two_testers_of_a_test_write_apart", tester);
    }
}

/// A recomputation that parts writes both captures it compared: the settled frame's as its
/// step's, the recomputed one's beside it, each with the label it announced.
///
/// Fails if only one capture is written, or if the two are the same frame's.
#[test]
fn a_parted_recomputation_writes_both_captures() {
    let Planted { view, turn } = another_label();
    let message = raised(|| {
        let mut t = Tester::mount(Column::new((view, Text::new("Hello"))));
        drop(t.settle());
        turn();
        drop(t.recompute());
    });
    let Some(root) = root() else {
        assert_eq!(capture_line(&message), OFF);
        return;
    };
    let tester = test_directory(&root, "a_parted_recomputation_writes_both_captures").join("1");
    let steps = entries(&tester);
    let [settled, recomputed] = steps.as_slice() else {
        panic!("the recomputation wrote {steps:?}, two captures expected");
    };
    assert_eq!(*recomputed, format!("{settled}.recomputed"));
    assert_eq!(
        capture_line(&message),
        format!("written to {}", tester.join(settled).display())
    );
    let announced = |step: &str| {
        FrameCapture::try_read(&tester.join(step))
            .expect("the capture reads back")
            .record(Seam::Semantics)
            .expect("the window announces its labels")
            .to_owned()
    };
    assert!(announced(settled).contains("first"));
    assert!(announced(recomputed).contains("second"));
}

/// Run with a root, two tests write under their own names, each of their testers under its
/// number, and the first tester of a test to write empties what an earlier run of that test
/// left, so the test's directory holds one run.
///
/// Fails if two tests share a directory, if a capture lands outside
/// `<root>/<binary>/<test>/<tester>/<step>/`, or if a step directory of an earlier run is left.
#[test]
fn two_tests_and_two_testers_write_apart() {
    let root = tempfile::tempdir().expect("a scratch directory");
    let earlier = test_directory(root.path(), "two_testers_of_a_test_write_apart").join("9");
    fs::create_dir_all(&earlier).expect("a step directory of an earlier run");
    for test in [
        "every_raising_verb_leaves_a_capture",
        "two_testers_of_a_test_write_apart",
        "a_parted_recomputation_writes_both_captures",
    ] {
        run_with_root(test, root.path());
    }
    assert_eq!(entries(root.path()), [BINARY]);
    assert_eq!(
        entries(&root.path().join(BINARY)),
        [
            "capture_writer.a_parted_recomputation_writes_both_captures",
            "capture_writer.every_raising_verb_leaves_a_capture",
            "capture_writer.two_testers_of_a_test_write_apart",
        ]
    );
    assert_eq!(
        entries(&test_directory(
            root.path(),
            "two_testers_of_a_test_write_apart"
        )),
        ["1", "2"],
        "the earlier run's directory is gone"
    );
    assert_eq!(
        entries(&test_directory(
            root.path(),
            "every_raising_verb_leaves_a_capture"
        )),
        ["1", "2", "3", "4"]
    );
}
