//! The tester's writer (ADR-0406 §2): the panicking form of a verb writes its step's capture
//! before it raises, under `<root>/<package>/<binary>/<test>/<tester>/<step>/`, and names it in
//! the diagnosis, or says why it wrote none.
//!
//! The root is the variable `FLUI_TEST_CAPTURE`, which a test cannot set for itself while other
//! tests run beside it. So each test that raises runs twice: in the suite, where the variable is
//! not set and the diagnosis says so, and as the child of a test below that runs this binary
//! again with the variable set, filtered to that one test, and reads what it wrote.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use flui_foundation::panic::{FirstPanic, discard_payload};
use flui_protocol::client::{Connection as _, EndChecks};
use flui_protocol::input::{ActionSequence, Direction};
use flui_testing::frame::{FrameCapture, Seam};
use flui_testing::scenario::gesture::{Gesture, Keys};
use flui_testing::scenario::{TestWindow, Tester, find, matcher::exists};
use flui_widgets::{Center, Column, Text};

use crate::recompute::{Planted, another_label};

/// The package and the name of this test binary, without the hash cargo appends.
const PACKAGE: &str = "flui-testing";
const BINARY: &str = "flui_testing_it";

/// The capture line of a diagnosis when the variable names no root.
const OFF: &str = "none: set FLUI_TEST_CAPTURE to a directory to write one";

/// The capture line of a diagnosis whose connection reads no frame.
const NO_FRAME: &str = "none: the connection reads no frame in process";

/// The root a parent test set for this run, if any: an empty variable names none.
fn root() -> Option<PathBuf> {
    std::env::var_os("FLUI_TEST_CAPTURE")
        .filter(|root| !root.is_empty())
        .map(PathBuf::from)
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

/// [`hello`], its connection ended by hand, so its host is gone: every verb raises, and no
/// frame is left to capture.
fn ended() -> Tester {
    let mut t = hello();
    let unpassed = t.connection_mut().finish(&EndChecks::default());
    assert!(unpassed.is_empty(), "{unpassed:?}");
    t
}

/// The directory `test`, a test of this file, writes its captures to under `root`.
fn test_directory(root: &Path, test: &str) -> PathBuf {
    root.join(PACKAGE)
        .join(BINARY)
        .join(format!("capture_writer.{test}"))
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

/// The capture a raised `message` names, read back when this run has a root: the step
/// directory `1` of `tester`'s, the tester's first step, and it holds the window's text.
fn assert_written(message: &str, test: &str, tester: u32) {
    let Some(root) = root() else {
        assert_eq!(capture_line(message), OFF);
        return;
    };
    let directory = test_directory(&root, test).join(tester.to_string());
    assert_eq!(
        entries(&directory),
        ["1"],
        "tester {tester} wrote its first step"
    );
    let path = directory.join("1");
    assert_eq!(
        capture_line(message),
        format!("written to {}", path.display())
    );
    let capture = FrameCapture::try_read(&path).expect("the capture reads back");
    assert_eq!(capture.taken_on().step, 1, "the header names the step");
    assert!(
        capture
            .record(Seam::Semantics)
            .expect("the window announces its text")
            .contains("Hello"),
        "the capture is of the window that raised"
    );
}

/// Run this binary's test `test` alone, in `directory`, with `root` as the captures' root.
fn run_child(test: &str, root: &Path, directory: &Path, package: bool) {
    let mut child = Command::new(std::env::current_exe().expect("the test binary has a path"));
    child
        .args([
            &format!("capture_writer::{test}"),
            "--exact",
            "--test-threads=1",
        ])
        .current_dir(directory)
        .env("FLUI_TEST_CAPTURE", root);
    if package {
        child.env("CARGO_PKG_NAME", PACKAGE);
    } else {
        child.env_remove("CARGO_PKG_NAME");
    }
    let output = child.output().expect("the test binary runs");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{test}: {stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// [`run_child`] with the package set, in a scratch directory.
fn run_with_root(test: &str, root: &Path) {
    let directory = tempfile::tempdir().expect("a scratch directory");
    run_child(test, root, directory.path(), true);
}

/// A verb, a call of its panicking form that raises, on a tester [`hello`] or [`ended`] made,
/// and whether a capture is written for it.
struct Raising {
    verb: &'static str,
    raise: fn(&mut Tester),
    ended: bool,
}

/// Each raising verb writes its step's capture before it raises, the step's frame as it stands
/// after the verb refused, and names it in the diagnosis: every action whose target is missing,
/// a read, an expectation that runs out and the soft failures of `checks` at the end of its
/// body; a verb that raises because the test has ended says no frame is left to capture.
///
/// Fails if a verb returns where it should raise, raises with no capture, or writes one that
/// is not its step's.
#[test]
fn every_raising_verb_leaves_a_capture() {
    let rows = [
        Raising {
            verb: "tap",
            raise: |t| t.tap(&find::text("Absent")),
            ended: false,
        },
        Raising {
            verb: "long_press",
            raise: |t| t.long_press(&find::text("Absent")),
            ended: false,
        },
        Raising {
            verb: "drag",
            raise: |t| t.drag(&find::text("Absent"), &find::text("Hello")),
            ended: false,
        },
        Raising {
            verb: "fling",
            raise: |t| t.fling(&find::text("Absent"), Direction::Up),
            ended: false,
        },
        Raising {
            verb: "scroll_into_view",
            raise: |t| t.scroll_into_view(&find::text("Absent")),
            ended: false,
        },
        Raising {
            verb: "scroll_until_visible",
            raise: |t| t.scroll_until_visible(&find::text("Absent"), &find::text("Hello")),
            ended: false,
        },
        Raising {
            verb: "type_text",
            raise: |t| t.type_text(&find::text("Absent"), "Notes"),
            ended: false,
        },
        Raising {
            verb: "press_keys",
            raise: |t| t.press_keys(&["NoSuchKey"]),
            ended: false,
        },
        Raising {
            verb: "read",
            raise: |t| drop(t.read(&find::text("Absent"))),
            ended: false,
        },
        Raising {
            verb: "rect",
            raise: |t| {
                let _rect = t.rect(&find::text("Absent"));
            },
            ended: false,
        },
        Raising {
            verb: "expect",
            raise: |t| t.expect(&find::text("Absent"), exists()),
            ended: false,
        },
        Raising {
            verb: "checks",
            raise: |t| t.checks(|checks| checks.expect(&find::text("Absent"), exists())),
            ended: false,
        },
        Raising {
            verb: "pump",
            raise: Tester::pump,
            ended: true,
        },
        Raising {
            verb: "freeze_at",
            raise: |t| drop(t.freeze_at(Duration::from_millis(40))),
            ended: true,
        },
        Raising {
            verb: "replace_root",
            raise: |t| t.replace_root(Text::new("Hello")),
            ended: true,
        },
        Raising {
            verb: "perform",
            raise: |t| t.perform(&ActionSequence::new(Vec::new())),
            ended: true,
        },
        Raising {
            verb: "platform.set_window_focused",
            raise: |t| {
                t.platform().set_window_focused(true);
            },
            ended: true,
        },
    ];
    let mut tester = 0;
    for Raising {
        verb,
        raise,
        ended: end,
    } in rows
    {
        let message = raised(|| {
            let mut t = if end { ended() } else { hello() };
            raise(&mut t);
        });
        tester += 1;
        assert!(message.contains(verb), "{verb}: {message}");
        if end {
            let expected = if root().is_some() { NO_FRAME } else { OFF };
            assert_eq!(capture_line(&message), expected, "{verb}");
        } else {
            assert_written(&message, "every_raising_verb_leaves_a_capture", tester);
        }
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
/// step's, the recomputed one's beside it, each with the label it announced and each header
/// naming the recomputation's step.
///
/// Fails if only one capture is written, if the two are the same frame's, or if a header names
/// a step its directory does not.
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
    let read = |step: &str| FrameCapture::try_read(&tester.join(step)).expect("a capture");
    let (settled_capture, recomputed_capture) = (read(settled), read(recomputed));
    for capture in [&settled_capture, &recomputed_capture] {
        assert_eq!(capture.taken_on().step.to_string(), *settled);
    }
    let announced = |capture: &FrameCapture| {
        capture
            .record(Seam::Semantics)
            .expect("the window announces its labels")
            .to_owned()
    };
    assert!(announced(&settled_capture).contains("first"));
    assert!(announced(&recomputed_capture).contains("second"));
}

/// A tester on a thread the test harness did not name has no directory, and says so.
///
/// Fails if it writes under a name it made up, or under the test that spawned the thread.
#[test]
fn a_tester_on_an_unnamed_thread_writes_nothing() {
    let message = std::thread::spawn(|| raised(|| hello().tap(&find::text("Absent"))))
        .join()
        .expect("the thread returns the message");
    let expected = match root() {
        Some(_) => {
            "none: the test runs on a thread the test harness did not name, so it has no \
             directory"
        }
        None => OFF,
    };
    assert_eq!(capture_line(&message), expected);
}

/// A step directory the writer cannot use is named with the refusal, and the next tester still
/// writes: the first tester writes, a file then takes the second tester's directory, the third
/// writes, and another file in the fourth tester's step directory has the capture refuse it.
///
/// Fails if a refused capture is reported written, or if a refusal stops the next tester.
#[test]
fn a_step_directory_the_writer_cannot_use_is_refused() {
    let first = raised(|| hello().tap(&find::text("Absent")));
    let test = "a_step_directory_the_writer_cannot_use_is_refused";
    assert_written(&first, test, 1);
    let Some(root) = root() else {
        let second = raised(|| hello().tap(&find::text("Absent")));
        assert_eq!(capture_line(&second), OFF);
        return;
    };
    let taken = test_directory(&root, test).join("2");
    fs::write(&taken, "not a directory").expect("a file where the tester's directory goes");
    let second = raised(|| hello().tap(&find::text("Absent")));
    let line = capture_line(&second);
    assert!(
        line.starts_with(&format!("not written to {}: ", taken.join("1").display())),
        "{line}"
    );
    let third = raised(|| hello().tap(&find::text("Absent")));
    assert_written(&third, test, 3);
    let occupied = test_directory(&root, test).join("4").join("1");
    fs::create_dir_all(&occupied).expect("the fourth tester's step directory");
    fs::write(occupied.join("notes.txt"), "not a seam").expect("another file in it");
    let fourth = raised(|| hello().tap(&find::text("Absent")));
    let line = capture_line(&fourth);
    assert!(
        line.starts_with(&format!("not written to {}: ", occupied.display())),
        "{line}"
    );
    assert_eq!(
        entries(&occupied),
        ["notes.txt"],
        "the refused capture left the directory as it was"
    );
}

/// Only the step that raises writes: a `checks` with no soft failure writes nothing, so the
/// first tester's capture is of its second step, and a tester mounted unobserved writes through
/// its own connection the capture of the step that raised, here its second too.
///
/// Fails if a clean `checks` leaves a capture, or if a capture is another step's.
#[test]
fn only_the_step_that_raises_writes() {
    let observed = raised(|| {
        let mut t = hello();
        t.checks(|_| ());
        t.tap(&find::text("Absent"));
    });
    let unobserved = raised(|| {
        let mut t = Tester::mount_unobserved(
            Center::new().child(Text::new("Hello")),
            TestWindow::default(),
        );
        t.pump();
        t.perform(
            &Gesture::new()
                .keys(Keys::new().down("NoSuchKey").up("NoSuchKey"))
                .build(),
        );
    });
    let Some(root) = root() else {
        assert_eq!(capture_line(&observed), OFF);
        assert_eq!(capture_line(&unobserved), OFF);
        return;
    };
    let test = test_directory(&root, "only_the_step_that_raises_writes");
    for (tester, message) in [(1, observed), (2, unobserved)] {
        let directory = test.join(tester.to_string());
        assert_eq!(
            entries(&directory),
            ["2"],
            "tester {tester} wrote the step that raised alone"
        );
        let path = directory.join("2");
        assert_eq!(
            capture_line(&message),
            format!("written to {}", path.display())
        );
        let capture = FrameCapture::try_read(&path).expect("the capture reads back");
        assert_eq!(capture.taken_on().step, 2, "the header names the step");
    }
}

/// A root the run cannot write under is named with the refusal: here the root is a file, so
/// the first tester cannot remove an earlier run's captures under it. Run in the suite, it
/// raises with the variable unset.
///
/// Fails if a refused capture is reported written.
#[test]
fn a_root_that_is_a_file_is_refused() {
    let message = raised(|| hello().tap(&find::text("Absent")));
    let Some(root) = root() else {
        assert_eq!(capture_line(&message), OFF);
        return;
    };
    let test = test_directory(&root, "a_root_that_is_a_file_is_refused");
    let line = capture_line(&message);
    assert!(
        line.starts_with(&format!(
            "not written to {}: an earlier run's captures could not be removed",
            test.display()
        )),
        "{line}"
    );
}

/// A run with no package name, outside cargo, has no directory, and says so.
///
/// Fails if it writes under a package it made up.
#[test]
fn a_run_with_no_package_writes_nothing() {
    let message = raised(|| hello().tap(&find::text("Absent")));
    let expected = match (root(), std::env::var_os("CARGO_PKG_NAME")) {
        (Some(_), None) => {
            "none: CARGO_PKG_NAME names no package to write under; run the test through cargo"
        }
        (Some(_), Some(_)) => panic!("the parent runs this test with no package"),
        (None, _) => OFF,
    };
    assert_eq!(capture_line(&message), expected);
}

/// Run with a root, the tests write under their own names, each of their testers under its
/// number, and the first tester of a test empties what an earlier run of that test left, so
/// the test's directory holds one run.
///
/// Fails if two tests share a directory, if a capture lands outside
/// `<root>/<package>/<binary>/<test>/<tester>/<step>/`, or if a step directory of an earlier run
/// is left.
#[test]
fn two_tests_and_two_testers_write_apart() {
    let root = tempfile::tempdir().expect("a scratch directory");
    let earlier = test_directory(root.path(), "two_testers_of_a_test_write_apart").join("9");
    fs::create_dir_all(&earlier).expect("a step directory of an earlier run");
    for test in [
        "every_raising_verb_leaves_a_capture",
        "two_testers_of_a_test_write_apart",
        "a_parted_recomputation_writes_both_captures",
        "a_tester_on_an_unnamed_thread_writes_nothing",
        "a_step_directory_the_writer_cannot_use_is_refused",
        "only_the_step_that_raises_writes",
    ] {
        run_with_root(test, root.path());
    }
    assert_eq!(entries(root.path()), [PACKAGE]);
    assert_eq!(entries(&root.path().join(PACKAGE)), [BINARY]);
    assert_eq!(
        entries(&root.path().join(PACKAGE).join(BINARY)),
        [
            "capture_writer.a_parted_recomputation_writes_both_captures",
            "capture_writer.a_step_directory_the_writer_cannot_use_is_refused",
            "capture_writer.every_raising_verb_leaves_a_capture",
            "capture_writer.only_the_step_that_raises_writes",
            "capture_writer.two_testers_of_a_test_write_apart",
        ],
        "the unnamed thread wrote nothing"
    );
    assert_eq!(
        entries(&test_directory(
            root.path(),
            "two_testers_of_a_test_write_apart"
        )),
        ["1", "2"],
        "the earlier run's directory is gone"
    );
}

/// A root that is a file, an empty root and a run with no package each write nothing, and the
/// child that runs under each says why: an empty variable is no root, so nothing lands in the
/// directory the run is in.
///
/// Fails if a capture is written where the run has no place for it.
#[test]
fn a_run_with_no_place_writes_nothing() {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let file = scratch.path().join("root");
    fs::write(&file, "not a directory").expect("a file for a root");
    run_with_root("a_root_that_is_a_file_is_refused", &file);
    let empty = tempfile::tempdir().expect("a scratch directory");
    run_child(
        "two_testers_of_a_test_write_apart",
        Path::new(""),
        empty.path(),
        true,
    );
    assert!(
        entries(empty.path()).is_empty(),
        "an empty root writes nothing where the run is"
    );
    let root = tempfile::tempdir().expect("a scratch directory");
    run_child(
        "a_run_with_no_package_writes_nothing",
        root.path(),
        scratch.path(),
        false,
    );
    assert!(entries(root.path()).is_empty(), "no package, no directory");
}
