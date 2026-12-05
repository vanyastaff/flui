//! A step that returns writes its capture too when `FLUI_TEST_CAPTURE_EVERY` is set beside
//! `FLUI_TEST_CAPTURE` (ADR-0406 §2), and a `measure` window counts none of that writing.
//!
//! A test cannot set the variables for itself while other tests run beside it. So each test here
//! is its own parent: in the suite, where `FLUI_TEST_CAPTURE` is not set, it runs this binary
//! again filtered to itself with the variables set and reads what that run wrote; in that run it
//! drives its steps and checks its own directory.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use flui_interaction::focus::FocusNode;
use flui_interaction::pointer::HitTestBehavior;
use flui_objects::RenderParagraph;
use flui_platform::TargetPlatform;
use flui_protocol::input::{ActionSequence, Direction};
use flui_testing::frame::{FrameCapture, Seam};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find, matcher::exists};
use flui_view::prelude::*;
use flui_widgets::{
    Column, EditableText, GestureDetector, ListView, Semantics, SizedBox, Text,
    TextEditingController,
};

/// The name of this test binary, without the hash cargo appends.
const BINARY: &str = "flui_testing_it";

/// The variable [`run_child`] sets, so a child tells itself from a suite that runs with a root
/// of its own.
const CHILD: &str = "FLUI_CAPTURE_EVERY_CHILD";

/// The root this run writes under, when it is a test's child run: a suite run with
/// `FLUI_TEST_CAPTURE` set of its own is still the parent.
fn root() -> Option<PathBuf> {
    std::env::var_os(CHILD)
        .and(std::env::var_os("FLUI_TEST_CAPTURE"))
        .map(PathBuf::from)
}

/// The directory `test`, a test of this file, writes its captures to under `root`.
fn test_directory(root: &Path, test: &str) -> PathBuf {
    root.join("flui-testing")
        .join(BINARY)
        .join(format!("capture_every.{test}"))
}

/// The step directories of `tester`, by number.
fn steps(tester: &Path) -> Vec<u64> {
    let mut steps = fs::read_dir(tester)
        .unwrap_or_else(|error| panic!("{}: {error}", tester.display()))
        .map(|entry| {
            let name = entry.expect("the entry is readable").file_name();
            name.to_str()
                .and_then(|name| name.parse::<u64>().ok())
                .unwrap_or_else(|| panic!("{} in {} is no step", name.display(), tester.display()))
        })
        .collect::<Vec<u64>>();
    steps.sort_unstable();
    steps
}

/// Run this binary's test `test` alone, with `root` as the captures' root and
/// `FLUI_TEST_CAPTURE_EVERY` set when `every` is: what the test printed.
fn run_child(test: &str, root: &Path, every: bool) -> String {
    run_child_with(test, root, every.then_some("1"))
}

/// Run this binary's test `test` alone, with `root` as the captures' root and
/// `FLUI_TEST_CAPTURE_EVERY` set to `every` when it is `Some`: what the test printed.
fn run_child_with(test: &str, root: &Path, every: Option<&str>) -> String {
    let mut child = Command::new(std::env::current_exe().expect("the test binary has a path"));
    child
        .args([
            &format!("capture_every::{test}"),
            "--exact",
            "--test-threads=1",
            "--nocapture",
        ])
        .env("FLUI_TEST_CAPTURE", root)
        .env(CHILD, "1")
        .env_remove("FLUI_TEST_CAPTURE_EVERY");
    if let Some(every) = every {
        child.env("FLUI_TEST_CAPTURE_EVERY", every);
    }
    let output = child.output().expect("the test binary runs");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{test}: {stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    stdout
}

/// A pad "Pad" that answers a tap, a long press and a drag; a field "Title"; a list "Items" of 20
/// rows in a viewport 200 px tall, on a touch platform, which a fling scrolls; and "Hello".
fn window() -> Tester {
    let rows = ListView::builder(20, 20.0, |index| {
        Some(
            SizedBox::new(200.0, 20.0)
                .child(Text::new(format!("Item {index}")))
                .into_view()
                .boxed(),
        )
    })
    .semantics_label("Items");
    let field = EditableText::new(
        TextEditingController::new(),
        FocusNode::with_debug_label("title"),
    )
    .semantic_label("Title");
    Tester::mount_in(
        Column::new((
            Semantics::new().container(true).label("Pad").child(
                GestureDetector::new()
                    .behavior(HitTestBehavior::Opaque)
                    .on_tap(|_| {})
                    .on_long_press(|_| {})
                    .child(SizedBox::new(80.0, 40.0)),
            ),
            SizedBox::new(300.0, 40.0).child(field),
            SizedBox::new(200.0, 200.0).child(rows),
            Text::new("Hello"),
        )),
        TestWindow::new(WindowSpec::new(400, 600).platform(TargetPlatform::Android)),
    )
}

/// A verb, the steps that call it on [`window`] and return, and how many steps of the journal
/// they make.
struct Returning {
    verb: &'static str,
    steps: fn(&mut Tester),
    count: u64,
}

/// Each verb's step that returns writes its capture, one directory per step of the journal from
/// the tester's first: the actions, the reads, the expectations, the clock, `checks` and the
/// steps inside it, the frame's reads, `recompute` and the steps it settles in, the platform and
/// the root.
///
/// Fails if a verb returns without its capture, or with one that is not its step's, or if the
/// journal a later failure prints does not name the verb.
#[test]
fn every_returning_verb_leaves_a_capture() {
    let rows = [
        Returning {
            verb: "read",
            steps: |t| drop(t.read(&find::text("Hello"))),
            count: 1,
        },
        Returning {
            verb: "find_all",
            steps: |t| drop(t.find_all(&find::text("Hello").all())),
            count: 1,
        },
        Returning {
            verb: "rect",
            steps: |t| {
                let _rect = t.rect(&find::text("Hello"));
            },
            count: 1,
        },
        Returning {
            verb: "snapshot",
            steps: |t| drop(t.snapshot()),
            count: 1,
        },
        Returning {
            verb: "tap",
            steps: |t| t.tap(&find::text("Pad")),
            count: 1,
        },
        Returning {
            verb: "secondary_tap",
            steps: |t| t.secondary_tap(&find::text("Pad")),
            count: 1,
        },
        Returning {
            verb: "long_press",
            steps: |t| t.long_press(&find::text("Pad")),
            count: 1,
        },
        Returning {
            verb: "drag",
            steps: |t| t.drag(&find::text("Pad"), &find::text("Hello")),
            count: 1,
        },
        Returning {
            verb: "fling",
            steps: |t| t.fling(&find::text("Items"), Direction::Up),
            count: 1,
        },
        Returning {
            verb: "scroll_into_view",
            steps: |t| t.scroll_into_view(&find::text("Item 0")),
            count: 1,
        },
        Returning {
            verb: "scroll_until_visible",
            steps: |t| t.scroll_until_visible(&find::text("Items"), &find::text("Item 12")),
            count: 1,
        },
        Returning {
            verb: "type_text",
            steps: |t| t.type_text(&find::text("Title"), "Notes"),
            count: 1,
        },
        Returning {
            verb: "press_keys",
            steps: |t| t.press_keys(&["Tab"]),
            count: 1,
        },
        Returning {
            verb: "expect",
            steps: |t| t.expect(&find::text("Hello"), exists()),
            count: 1,
        },
        Returning {
            verb: "wait_settled",
            steps: |t| {
                let _settled = t.wait_settled();
            },
            count: 1,
        },
        Returning {
            verb: "settle",
            steps: |t| drop(t.settle()),
            count: 1,
        },
        Returning {
            verb: "pump",
            steps: Tester::pump,
            count: 1,
        },
        Returning {
            verb: "pump_for",
            steps: |t| t.pump_for(Duration::from_millis(40)),
            count: 1,
        },
        Returning {
            verb: "freeze_at",
            steps: |t| drop(t.freeze_at(Duration::from_millis(40))),
            count: 2,
        },
        Returning {
            verb: "checks",
            steps: |t| t.checks(|checks| checks.expect(&find::text("Hello"), exists())),
            count: 2,
        },
        Returning {
            verb: "frame.only",
            steps: |t| {
                t.replace_root(Text::new("Hello"));
                t.frame()
                    .only::<RenderParagraph>()
                    .expect("one paragraph once the root is Hello alone");
            },
            count: 2,
        },
        Returning {
            verb: "frame.render_all",
            steps: |t| drop(t.frame().render_all::<RenderParagraph>()),
            count: 1,
        },
        Returning {
            verb: "frame.read_all",
            steps: |t| drop(t.frame().read_all::<RenderParagraph, ()>(|_| ())),
            count: 1,
        },
        Returning {
            verb: "frame.geometry",
            steps: |t| {
                t.frame()
                    .geometry::<RenderParagraph>(&find::text("Hello"))
                    .expect("one paragraph shows Hello");
            },
            count: 1,
        },
        Returning {
            verb: "frame.draw_commands",
            steps: |t| {
                t.frame()
                    .draw_commands(&find::text("Hello"))
                    .expect("Hello is painted");
            },
            count: 1,
        },
        Returning {
            verb: "recompute",
            steps: |t| drop(t.recompute()),
            count: 3,
        },
        Returning {
            verb: "platform",
            steps: |t| {
                t.platform().set_window_focused(true);
            },
            count: 1,
        },
        Returning {
            verb: "replace_root",
            steps: |t| t.replace_root(Text::new("Hello")),
            count: 1,
        },
        Returning {
            verb: "perform",
            steps: |t| t.perform(&ActionSequence::new(Vec::new())),
            count: 1,
        },
    ];
    let test = "every_returning_verb_leaves_a_capture";
    let Some(root) = root() else {
        let root = tempfile::tempdir().expect("a scratch directory");
        run_child(test, root.path(), true);
        let testers = steps(&test_directory(root.path(), test));
        assert_eq!(testers, (1..=testers.len() as u64).collect::<Vec<u64>>());
        assert_eq!(testers.len(), rows.len(), "one tester for each verb");
        return;
    };
    for (
        tester,
        Returning {
            verb,
            steps: run,
            count,
        },
    ) in (1..).zip(rows)
    {
        let mut t = window();
        run(&mut t);
        let directory = test_directory(&root, test).join(tester.to_string());
        assert_eq!(
            steps(&directory),
            (1..=count).collect::<Vec<u64>>(),
            "{verb}: one capture for each step"
        );
        for step in 1..=count {
            let capture = FrameCapture::try_read(&directory.join(step.to_string()))
                .unwrap_or_else(|error| panic!("{verb}: step {step}: {error}"));
            assert_eq!(capture.taken_on().step, step, "{verb}");
            assert!(capture.record(Seam::Semantics).is_some(), "{verb}");
        }
        let failed = t
            .try_read(&find::text("Absent"))
            .expect_err("no element shows Absent");
        let named = format!("`{verb}");
        assert!(
            failed
                .diagnosis()
                .journal
                .iter()
                .any(|line| line.contains(&named)),
            "{verb}: the journal names the verb: {:?}",
            failed.diagnosis().journal
        );
        drop(failed);
        assert_eq!(
            steps(&directory),
            (1..=count).collect::<Vec<u64>>(),
            "{verb}: a try_ form's error writes no capture"
        );
    }
}

/// A `measure` inside another leaves its steps to the outer window, and a window writes its last
/// step only when that step returned and nothing moved the frame after it: a step that began after
/// it and failed, a lent frame or a call through the connection lets it go, since the frame at the
/// window's close may not be the one the step returned with.
///
/// Fails if an inner window writes inside the outer one, or a window writes a step whose frame
/// something after it may have moved.
#[test]
fn a_window_writes_only_its_last_returned_step() {
    let test = "a_window_writes_only_its_last_returned_step";
    let written = |tester: &Path| {
        if tester.exists() {
            steps(tester)
        } else {
            Vec::new()
        }
    };
    if root().is_none() {
        let root = tempfile::tempdir().expect("a scratch directory");
        run_child(test, root.path(), true);
        let directory = test_directory(root.path(), test);
        assert_eq!(
            written(&directory.join("1")),
            [2],
            "the outer window's last step"
        );
        assert_eq!(
            written(&directory.join("2")),
            [1],
            "the pump before the window writes; the try_ error lets the window's pump go"
        );
        assert_eq!(
            written(&directory.join("3")),
            Vec::<u64>::new(),
            "a lent frame lets the window's pump go"
        );
        assert_eq!(
            written(&directory.join("4")),
            Vec::<u64>::new(),
            "a call through the connection lets the window's pump go"
        );
        return;
    }
    let mut unobserved = Tester::mount_unobserved(Text::new("Hello"), TestWindow::default());
    unobserved.measure(|t| {
        t.measure(Tester::pump);
        t.pump();
    });
    drop(unobserved);
    let mut observed = Tester::mount(Text::new("Hello"));
    observed.pump();
    observed.measure(|t| {
        t.pump();
        drop(t.try_read(&find::text("Absent")));
    });
    drop(observed);
    let mut lent = Tester::mount_unobserved(Text::new("Hello"), TestWindow::default());
    lent.measure(|t| {
        t.pump();
        let _frame = t.frame();
    });
    drop(lent);
    let mut called = Tester::mount_unobserved(Text::new("Hello"), TestWindow::default());
    called.measure(|t| {
        t.pump();
        let _connection = t.connection_mut();
    });
}

/// `FLUI_TEST_CAPTURE_EVERY` set to the empty string is off: a step that returns writes nothing.
///
/// Fails if an empty value turns every step's capture on.
#[test]
fn an_empty_every_writes_no_returning_step() {
    let test = "an_empty_every_writes_no_returning_step";
    if root().is_none() {
        let root = tempfile::tempdir().expect("a scratch directory");
        run_child_with(test, root.path(), Some(""));
        assert!(
            !test_directory(root.path(), test).join("1").exists(),
            "no step that returns writes with an empty value"
        );
        return;
    }
    let mut t = Tester::mount(Text::new("Hello"));
    t.pump();
    drop(t.read(&find::text("Hello")));
}

/// A `measure` whose steps unwind writes the step it held before the panic goes on, and closes
/// its window, so the steps after it write their captures again: the capture of the step whose
/// value failed an assertion is the one a failing run is read for.
///
/// Fails if the held step's capture is lost to the panic, or a step after an unwound window is
/// held by it and writes nothing.
#[test]
fn a_measure_that_unwinds_closes_its_window() {
    let test = "a_measure_that_unwinds_closes_its_window";
    if root().is_none() {
        let root = tempfile::tempdir().expect("a scratch directory");
        run_child(test, root.path(), true);
        assert_eq!(steps(&test_directory(root.path(), test).join("1")), [2, 3]);
        return;
    }
    let mut t = Tester::mount_unobserved(Text::new("Hello"), TestWindow::default());
    let mut unwound = flui_foundation::panic::FirstPanic::new();
    unwound.contain(|| {
        t.measure(|t| {
            t.pump();
            t.pump();
            panic!("the steps unwind inside the window");
        })
    });
    let payload = unwound
        .into_payload()
        .expect("the steps inside the window panicked");
    assert_eq!(
        payload.downcast_ref::<&str>().copied(),
        Some("the steps unwind inside the window"),
        "measure resumes the steps' own panic"
    );
    flui_foundation::panic::discard_payload(payload);
    t.pump();
}

/// The steps of a `measure` window write no capture inside it, so its counts are those of a run
/// with no capture written: the window's last step writes its capture once the window closes,
/// and the steps outside it write theirs.
///
/// Fails if the window counts a capture's writing, or a step's capture is lost.
#[test]
fn measure_counts_no_capture() {
    let test = "measure_counts_no_capture";
    let Some(root) = root() else {
        let every = tempfile::tempdir().expect("a scratch directory");
        let none = tempfile::tempdir().expect("a scratch directory");
        let counts = |stdout: &str| {
            // libtest prints the test's name and its output on one line.
            stdout
                .lines()
                .find_map(|line| line.split_once("window: ").map(|(_, counts)| counts))
                .unwrap_or_else(|| panic!("no window line in {stdout:?}"))
                .to_owned()
        };
        assert_eq!(
            counts(&run_child(test, every.path(), true)),
            counts(&run_child(test, none.path(), false)),
            "the window counts the same with every step's capture written"
        );
        return;
    };
    let mut t = Tester::mount_unobserved(Text::new("Hello"), TestWindow::default());
    t.pump();
    let measured = t.measure(|t| {
        t.replace_root(Text::new("World"));
        t.pump();
    });
    t.pump();
    println!("window: {:?}", measured.cost().heap());
    let tester = test_directory(&root, test).join("1");
    if std::env::var_os("FLUI_TEST_CAPTURE_EVERY").is_some() {
        assert_eq!(
            steps(&tester),
            [1, 3, 4],
            "the window's first step writes nothing"
        );
        let read =
            |step: &str| FrameCapture::try_read(&tester.join(step)).expect("a step's capture");
        let (first, last) = (read("1"), read("3"));
        assert_eq!(last.taken_on().step, 3);
        assert!(
            !first
                .divergence(&last)
                .expect("one window's captures compare")
                .blamed
                .is_empty(),
            "the window's last step writes the frame it returned with, the new root's"
        );
    } else {
        assert!(
            !tester.exists(),
            "no step that returns writes without the variable"
        );
    }
}
