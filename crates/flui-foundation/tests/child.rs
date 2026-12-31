//! `testing::child` runs a part of a test in a process of its own, and passes only when that process
//! came to the end of it.
#![cfg(not(miri))] // Miri starts no processes.

use std::io::Write;
use std::process::Command;
use std::thread;
use std::time::Duration;

use flui_foundation::panic::catch;
use flui_foundation::testing::child::{self, Child};

/// Tells a child of [`failure`] to do otherwise than its test says.
const TOLD: &str = "FLUI_CHILD_TEST_TOLD";

fn told() -> bool {
    std::env::var_os(TOLD).is_some()
}

/// What the test says when `child` does not finish `body`.
fn failure(child: Child, body: impl FnOnce()) -> String {
    let caught = catch(|| child.run(body)).expect_err("the child did not finish");
    caught.text().expect("it has a text").to_owned()
}

#[test]
fn a_child_that_finishes_passes_and_its_body_runs_nowhere_else() {
    let here = std::process::id().to_string();
    child::of_this_test().env(TOLD, &here).run(|| {
        assert_ne!(
            std::env::var(TOLD).expect("the parent named itself"),
            std::process::id().to_string()
        );
    });
}

#[test]
fn a_child_starts_the_test_from_the_top_and_tells_why_it_failed() {
    println!("before the call");
    let said = failure(child::of_this_test(), || panic!("in the child"));
    assert!(said.contains("did not finish"), "{said}");
    assert!(said.contains("before the call"), "{said}");
    assert!(said.contains("in the child"), "{said}");
}

/// What stands around the call is the parent's alone, also where the body panics.
///
/// Red-check: the panic goes on through the test, which catches it in the child.
/// ```diff
/// src/testing/child.rs
/// -                Err(_caught) => std::process::exit(PANICKED),
/// +                Err(caught) => caught.raise(),
/// ```
#[test]
fn a_panic_ends_the_child_at_the_edge_of_its_body() {
    struct Around;
    impl Drop for Around {
        fn drop(&mut self) {
            println!("around the call");
        }
    }
    let said = {
        let _around = Around;
        failure(child::of_this_test(), || panic!("in the child"))
    };
    assert!(said.contains("did not finish"), "{said}");
    assert!(!said.contains("around the call"), "{said}");
}

#[test]
fn a_child_that_does_not_come_to_its_body_fails() {
    if told() {
        return;
    }
    let said = failure(child::of_this_test().env(TOLD, "return"), || {});
    assert!(said.contains("ended without its body"), "{said}");
}

#[test]
fn a_child_of_another_threads_name_runs_no_test_and_fails() {
    let said = thread::Builder::new()
        .name("no_such_test".to_owned())
        .spawn(|| failure(child::of_this_test(), || {}))
        .expect("a thread starts")
        .join()
        .expect("it caught the failure");
    assert!(said.contains("ended without its body"), "{said}");
}

#[test]
fn a_thread_without_a_test_starts_no_child() {
    let refused = thread::spawn(|| catch(|| child::of_this_test().run(|| {})))
        .join()
        .expect("it caught the refusal")
        .expect_err("no test runs here");
    let said = refused.text().expect("it has a text");
    assert!(said.contains("the test's own thread"), "{said}");
}

#[test]
fn a_child_that_hangs_is_killed_at_its_limit() {
    let child = child::of_this_test().limit(Duration::from_millis(500));
    let said = failure(child, || {
        loop {
            thread::park();
        }
    });
    assert!(said.contains("was killed"), "{said}");
}

#[test]
fn a_child_that_aborts_fails() {
    let said = failure(child::of_this_test(), || std::process::abort());
    assert!(said.contains("did not finish"), "{said}");
}

/// More than a pipe holds, on both: a parent that read them one after the other would hang here.
#[test]
fn a_child_prints_as_much_as_it_likes_to_both_streams() {
    child::of_this_test().run(|| {
        let line = [b'.'; 1024];
        for _ in 0..1024 {
            std::io::stderr().write_all(&line).expect("stderr is read");
        }
        for _ in 0..1024 {
            std::io::stdout().write_all(&line).expect("stdout is read");
        }
    });
}

/// The process a child leaves behind holds its pipes open.
#[cfg(unix)]
#[test]
#[expect(
    clippy::zombie_processes,
    reason = "the process left behind is the case; it ends by itself"
)]
fn a_process_left_behind_does_not_hold_the_test() {
    let started = std::time::Instant::now();
    let said = failure(child::of_this_test(), || {
        Command::new("sleep").arg("60").spawn().expect("it starts");
        panic!("leaves it behind");
    });
    assert!(said.contains("leaves it behind"), "{said}");
    assert!(started.elapsed() < Duration::from_secs(30));
}

#[test]
fn a_child_runs_its_own_case_alone() {
    child::of_this_test()
        .case("first")
        .run(|| println!("the first case"));
    let said = failure(child::of_this_test().case("second"), || {
        panic!("the second case");
    });
    assert!(said.contains("\"second\""), "{said}");
    assert!(said.contains("the second case"), "{said}");
    assert!(!said.contains("the first case"), "{said}");
}

#[test]
fn two_children_of_one_name_are_refused() {
    child::of_this_test().case("one").run(|| {});
    let said = failure(child::of_this_test().case("one"), || {});
    assert!(said.contains("two children named \"one\""), "{said}");
}

#[test]
fn a_child_has_a_child() {
    child::of_this_test().case("outer").run(|| {
        child::of_this_test().case("before").run(|| {});
        let said = failure(child::of_this_test().case("inner"), || {
            panic!("in the grandchild");
        });
        assert!(said.contains("in the grandchild"), "{said}");
    });
}

#[test]
fn a_table_names_every_child_that_failed() {
    fn broken() {
        // As in `failure`: the child ends at its panic, not at the assertions below.
        if catch(|| panic!("the broken row")).is_err() {
            std::process::exit(101);
        }
    }
    let caught = catch(|| {
        child::of_this_test().rows(&[
            ("sound", || {}),
            ("broken", broken),
            ("aborted", || std::process::abort()),
        ]);
    })
    .expect_err("two rows fail");
    let said = caught.text().expect("it has a text");
    assert!(said.contains("2 of 3 children failed"), "{said}");
    assert!(said.contains("\"broken\"") && said.contains("\"aborted\""));
    assert!(!said.contains("\"sound\""), "{said}");
}

/// Tables of one test may hold rows of one name when `case` names the tables.
#[test]
fn a_named_table_keeps_its_rows_from_those_of_another() {
    for table in ["first", "second"] {
        child::of_this_test()
            .case(table)
            .env(TOLD, table)
            .each(&["row", "other row"], |_| {
                assert_eq!(std::env::var(TOLD).as_deref(), Ok(table));
            });
    }
}

#[test]
fn each_runs_its_body_for_every_case_in_a_child_of_that_case() {
    let caught = catch(|| {
        child::of_this_test().each(&["sound", "broken", "aborted"], |case| match case {
            "sound" => {}
            "broken" => std::process::exit(101),
            _ => std::process::abort(),
        });
    })
    .expect_err("two cases fail");
    let said = caught.text().expect("it has a text");
    assert!(said.contains("2 of 3 children failed"), "{said}");
    assert!(!said.contains("\"sound\""), "{said}");
}

/// A child inherits what its parent has, unless told to lose it.
#[test]
fn a_child_loses_the_variable_it_is_told_to_lose() {
    child::of_this_test()
        .case("parent")
        .env(TOLD, "told")
        .run(|| {
            child::of_this_test()
                .case("inherits")
                .run(|| assert!(told()));
            child::of_this_test()
                .case("loses")
                .env_remove(TOLD)
                .run(|| assert!(!told()));
        });
}

/// Two parts hold a child of the same name, and each child comes to its own part alone.
#[test]
fn a_part_holds_children_of_its_own() {
    let mut said = Vec::new();
    for name in ["left", "right"] {
        child::part(name, || {
            println!("in the part {name}");
            said.push(failure(child::of_this_test().case("only"), || {
                panic!("the child of {name}");
            }));
        });
    }
    let [left, right] = said.as_slice() else {
        panic!("both parts ran here: {said:?}");
    };
    assert!(
        left.contains("the child of left") && !left.contains("right"),
        "{left}"
    );
    assert!(
        right.contains("the child of right") && !right.contains("left"),
        "{right}"
    );
}

#[test]
#[ignore = "run by `an_ignored_test_has_children_too`"]
fn an_ignored_test_with_a_child() {
    child::of_this_test().run(|| {});
}

#[test]
fn an_ignored_test_has_children_too() {
    let ran = Command::new(std::env::current_exe().expect("this binary has a path"))
        .args(["--exact", "--ignored", "--test-threads=1"])
        .arg("child::an_ignored_test_with_a_child")
        .output()
        .expect("this binary starts again");
    let said = String::from_utf8_lossy(&ran.stdout);
    assert!(ran.status.success() && said.contains("1 passed"), "{said}");
}
