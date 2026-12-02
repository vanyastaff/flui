//! The tester's writer (ADR-0406 §2): the panicking form of a verb writes its step's capture
//! before it raises, under `<root>/<package>/<binary>/<test>/<tester>/<step>/`, and names it in
//! the diagnosis, or says why it wrote none.
//!
//! The root is the variable `FLUI_TEST_CAPTURE`, which a test cannot set for itself while other
//! tests run beside it. So each test that raises runs twice: in the suite, where the diagnosis
//! says what the environment the suite runs in gives (no root, or a root the run names), and as
//! the child of a test below that runs this binary again with the variable set and `CHILD`
//! marking it, filtered to that one test, and reads what it wrote.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use flui_foundation::panic::{FirstPanic, discard_payload};
use flui_protocol::client::{Connection as _, EndChecks};
use flui_protocol::input::{ActionSequence, Direction};
use flui_testing::frame::{FrameCapture, Seam};
use flui_testing::scenario::gesture::{Gesture, Keys};
use flui_testing::scenario::{TestError, TestWindow, Tester, find, matcher::exists};
use flui_testing::widgets::SharedSignal;
use flui_widgets::{Center, Column, Text};

use crate::frame_capture::{Live, Planted as Panel};
use crate::recompute::{Planted, another_label};

/// The package and the name of this test binary, without the hash cargo appends.
const PACKAGE: &str = "flui-testing";
const BINARY: &str = "flui_testing_it";

/// The capture line of a diagnosis when the variable names no root.
const OFF: &str = "none: set FLUI_TEST_CAPTURE to a directory to write one";

/// The capture line of a diagnosis whose connection reads no frame.
const NO_FRAME: &str = "none: the connection reads no frame in process";

/// The capture line of a run with no test name to write under.
const NO_TEST: &str =
    "none: the test runs on a thread the test harness did not name, so it has no directory";

/// The capture line of a run with no package to write under.
const NO_PACKAGE: &str =
    "none: CARGO_PKG_NAME names no package to write under; run the test through cargo";

/// The variable [`run_child`] sets, so a child tells itself from a suite that runs with a root
/// of its own.
const CHILD: &str = "FLUI_CAPTURE_WRITER_CHILD";

/// The root this run writes under, if any: an empty variable names none.
fn root() -> Option<PathBuf> {
    std::env::var_os("FLUI_TEST_CAPTURE")
        .filter(|root| !root.is_empty())
        .map(PathBuf::from)
}

/// Whether this run is a child [`run_child`] started.
fn child() -> bool {
    std::env::var_os(CHILD).is_some()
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

/// Run this binary's test `test` alone, in `directory`, with `root` as the captures' root and
/// `package` as the package's name, or none.
fn run_child(test: &str, root: &Path, directory: &Path, package: Option<&str>) {
    let mut child = Command::new(std::env::current_exe().expect("the test binary has a path"));
    child
        .args([
            &format!("capture_writer::{test}"),
            "--exact",
            "--test-threads=1",
        ])
        .current_dir(directory)
        .env("FLUI_TEST_CAPTURE", root)
        // These cases hold what a step that raises writes; every step's capture is
        // `capture_every`'s.
        .env_remove("FLUI_TEST_CAPTURE_EVERY")
        .env(CHILD, "1");
    match package {
        Some(package) => child.env("CARGO_PKG_NAME", package),
        None => child.env_remove("CARGO_PKG_NAME"),
    };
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
    run_child(test, root, directory.path(), Some(PACKAGE));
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
        Raising {
            verb: "find_all",
            raise: |t| drop(t.find_all(&find::text("Hello").all())),
            ended: true,
        },
        Raising {
            verb: "snapshot",
            raise: |t| drop(t.snapshot()),
            ended: true,
        },
        Raising {
            verb: "wait_settled",
            raise: |t| {
                let _settled = t.wait_settled();
            },
            ended: true,
        },
        Raising {
            verb: "settle",
            raise: |t| drop(t.settle()),
            ended: true,
        },
        Raising {
            verb: "recompute",
            raise: |t| drop(t.recompute()),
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

/// The line of `message` that says what became of a parted recomputation's second capture.
fn recomputed_line(message: &str) -> &str {
    message
        .lines()
        .find_map(|line| line.strip_prefix("The recomputed frame's capture: "))
        .unwrap_or_else(|| panic!("no recomputed capture line in {message:?}"))
}

/// A recomputation that parts writes both captures it compared: the settled frame's as its
/// step's, the recomputed one's beside it, each with the label it announced and each header
/// naming the recomputation's step. A second tester whose `.recomputed` directory is taken by
/// a file writes the settled capture and names the refusal of the other.
///
/// Fails if only one capture is written, if the two are the same frame's, if a header names a
/// step its directory does not, or if a refused second capture is reported nowhere.
#[test]
fn a_parted_recomputation_writes_both_captures() {
    let test = "a_parted_recomputation_writes_both_captures";
    let part = |taken: Option<&dyn Fn()>| {
        let Planted { view, turn } = another_label();
        raised(|| {
            let mut t = Tester::mount(Column::new((view, Text::new("Hello"))));
            drop(t.settle());
            turn();
            if let Some(take) = taken {
                take();
            }
            drop(t.recompute());
        })
    };
    let message = part(None);
    let Some(root) = root() else {
        assert_eq!(capture_line(&message), OFF);
        assert_eq!(recomputed_line(&message), OFF);
        return;
    };
    let tester = test_directory(&root, test).join("1");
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
    assert_eq!(
        recomputed_line(&message),
        format!("written to {}", tester.join(recomputed).display())
    );

    let second = test_directory(&root, test).join("2");
    let taken = second.join(recomputed);
    let take = || {
        fs::create_dir_all(&second).expect("the second tester's directory");
        fs::write(&taken, "not a directory").expect("a file where the second capture goes");
    };
    let message = part(Some(&take));
    assert_eq!(
        capture_line(&message),
        format!("written to {}", second.join(settled).display())
    );
    let line = recomputed_line(&message);
    assert!(
        line.starts_with(&format!("not written to {}: ", taken.display())),
        "{line}"
    );
}

/// A tester on a thread the test harness did not name for a test has no directory, and says
/// so: an unnamed thread, one named `main` as the process's main thread is, and one whose name
/// is no plain component of a path.
///
/// Fails if it writes under a name it made up, under the test that spawned the thread, or under
/// a directory a thread's name climbs to.
#[test]
fn a_tester_off_a_test_thread_writes_nothing() {
    for name in [None, Some("main"), Some(".."), Some("a/b")] {
        let mut thread = std::thread::Builder::new();
        if let Some(name) = name {
            thread = thread.name(name.to_owned());
        }
        let message = thread
            .spawn(|| raised(|| hello().tap(&find::text("Absent"))))
            .expect("the thread starts")
            .join()
            .expect("the thread returns the message");
        let expected = if root().is_some() { NO_TEST } else { OFF };
        assert_eq!(capture_line(&message), expected, "{name:?}");
    }
}

/// A failure's capture reads the frame as it stands: a `checks` whose body writes a signal after
/// its soft failure writes the frame the signal has not reached, and its header says the window
/// still owes a frame.
///
/// Fails if writing the capture pumps, which would build and present the frame the signal owes
/// and call the window settled.
#[test]
fn a_failure_writes_the_frame_as_it_stands() {
    let test = "a_failure_writes_the_frame_as_it_stands";
    let path = root().map(|root| test_directory(&root, test).join("1").join("2"));
    let planted = SharedSignal::new(Panel::default());
    let message = raised(|| {
        let mut t = Tester::mount_in(
            Live {
                planted: planted.clone(),
            },
            TestWindow::default(),
        );
        t.pump();
        t.checks(|checks| {
            checks.expect(&find::text("Absent"), exists());
            planted.set(Panel {
                padding: 6.0,
                ..Panel::default()
            });
        });
    });
    let Some(path) = path else {
        assert_eq!(capture_line(&message), OFF);
        return;
    };
    assert_eq!(
        capture_line(&message),
        format!("written to {}", path.display())
    );
    let capture = FrameCapture::try_read(&path).expect("the capture reads back");
    assert_eq!(capture.taken_on().step, 2, "the header names the checks");
    assert!(
        !capture.taken_on().settled,
        "the written signal still owes the window a frame"
    );
}

/// A `try_` form's error writes no capture, since the test may expect it: neither a missing
/// target's nor a parted recomputation's, and the error's diagnosis names none, in its debug
/// form too.
///
/// Fails if a `try_` error leaves a directory under the root or a capture in its diagnosis, or
/// if the diagnosis' debug form leaves out what became of the capture.
#[test]
fn a_try_form_writes_no_capture() {
    let mut t = hello();
    let missing = t
        .try_tap(&find::text("Absent"))
        .expect_err("nothing matches the text");
    assert_eq!(missing.diagnosis().capture, None);
    let debug = format!("{:?}", missing.diagnosis());
    assert!(debug.contains("capture: None"), "{debug}");
    let Planted { view, turn } = another_label();
    let mut t = Tester::mount(Column::new((view, Text::new("Hello"))));
    drop(t.settle());
    turn();
    let parted = t.try_recompute().expect_err("the recomputation parts");
    let TestError::Stale {
        recomputed_capture, ..
    } = &parted
    else {
        panic!("a stale result is refused as stale: {parted}");
    };
    assert_eq!(*recomputed_capture, None);
    assert_eq!(parted.diagnosis().capture, None);
    if let Some(root) = root() {
        let test = test_directory(&root, "a_try_form_writes_no_capture");
        assert!(!test.exists(), "{} was written", test.display());
    }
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
    assert_eq!(
        capture_line(&fourth),
        format!(
            "not written to {}: {} holds {}, which is no part of a capture",
            occupied.display(),
            occupied.display(),
            occupied.join("notes.txt").display()
        ),
        "the connection's own refusal is the line"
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

/// When the first tester cannot empty the test's directory, every tester of the test is refused
/// with that reason, so none writes beside an earlier run: the child runs under a root that is
/// a file, which no directory can be emptied under. In the suite, both testers write as the
/// environment gives.
///
/// Fails if a refused capture is reported written, or if a later tester of the test writes.
#[test]
fn a_refused_emptying_refuses_every_tester_of_the_test() {
    let test = "a_refused_emptying_refuses_every_tester_of_the_test";
    for tester in 1..=2 {
        let message = raised(|| hello().tap(&find::text("Absent")));
        let Some(root) = root().filter(|_| child()) else {
            assert_written(&message, test, tester);
            continue;
        };
        let line = capture_line(&message);
        assert!(
            line.starts_with(&format!(
                "not written to {}: an earlier run's captures could not be removed",
                test_directory(&root, test).display()
            )),
            "tester {tester}: {line}"
        );
    }
}

/// A run with no package name, outside cargo, or one that is no plain component of a path, has
/// no directory, and says so: the child runs with none or with `..`. In the suite, it writes as
/// the environment gives.
///
/// Fails if it writes under a package it made up, or above the root.
#[test]
fn a_run_with_no_package_writes_nothing() {
    let message = raised(|| hello().tap(&find::text("Absent")));
    if child() {
        assert_eq!(capture_line(&message), NO_PACKAGE);
    } else {
        assert_written(&message, "a_run_with_no_package_writes_nothing", 1);
    }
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
        "a_tester_off_a_test_thread_writes_nothing",
        "a_failure_writes_the_frame_as_it_stands",
        "a_try_form_writes_no_capture",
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
            "capture_writer.a_failure_writes_the_frame_as_it_stands",
            "capture_writer.a_parted_recomputation_writes_both_captures",
            "capture_writer.a_step_directory_the_writer_cannot_use_is_refused",
            "capture_writer.every_raising_verb_leaves_a_capture",
            "capture_writer.only_the_step_that_raises_writes",
            "capture_writer.two_testers_of_a_test_write_apart",
        ],
        "the threads off a test thread and the `try_` forms wrote nothing"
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

/// A root that is a file, an empty root, a run with no package and one whose package is `..`
/// each write nothing, and the child that runs under each says why: an empty variable is no
/// root, so nothing lands in the directory the run is in.
///
/// Fails if a capture is written where the run has no place for it.
#[test]
fn a_run_with_no_place_writes_nothing() {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let file = scratch.path().join("root");
    fs::write(&file, "not a directory").expect("a file for a root");
    run_with_root("a_refused_emptying_refuses_every_tester_of_the_test", &file);
    let empty = tempfile::tempdir().expect("a scratch directory");
    run_child(
        "two_testers_of_a_test_write_apart",
        Path::new(""),
        empty.path(),
        Some(PACKAGE),
    );
    assert!(
        entries(empty.path()).is_empty(),
        "an empty root writes nothing where the run is"
    );
    let nested = tempfile::tempdir().expect("a scratch directory");
    let root = nested.path().join("root");
    fs::create_dir(&root).expect("a root under the scratch directory");
    for package in [None, Some("..")] {
        run_child(
            "a_run_with_no_package_writes_nothing",
            &root,
            scratch.path(),
            package,
        );
        assert!(
            entries(&root).is_empty(),
            "{package:?}: no package, no directory"
        );
    }
    assert_eq!(entries(nested.path()), ["root"], "nothing above the root");
}
