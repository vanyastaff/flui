//! `testing::goals` fails a test whose cases all missed what they are for.

use flui_foundation::panic::catch;
use std::process::Command;

use flui_foundation::testing::goals::{Goals, cases};

/// The text of the panic `test` ends with.
fn told(test: impl FnOnce()) -> String {
    let caught = catch(test).expect_err("a goal was missed");
    caught.text().expect("it has a text").to_owned()
}

#[test]
fn a_missed_goal_is_named_with_how_near_it_came() {
    let line = line!() + 2;
    let text = told(|| {
        let goals = Goals::new();
        let _never = goals.must("a frame was taken over");
        let some = goals.must_times(3, "a send met a full queue");
        let reached = goals.must("a frame was shown");
        some.reach();
        some.reach_if(true);
        some.reach_if(false);
        reached.reach();
    });
    assert_eq!(
        text,
        format!(
            "the cases of the test at {}:{line}:21 passed without what they are for:\n\
             - a frame was taken over: 0 of 1\n\
             - a send met a full queue: 2 of 3",
            file!()
        )
    );
}

#[test]
fn a_goal_reached_on_another_thread_counts() {
    let goals = Goals::new();
    let twice = goals.must_times(2, "a thread ran");
    let other = twice.clone();
    std::thread::spawn(move || other.reach())
        .join()
        .expect("it does not panic");
    twice.reach();
}

/// The case that failed is told, not the goals it kept the test from.
#[test]
fn a_failed_case_is_told_in_place_of_its_goals() {
    let text = told(|| {
        let goals = Goals::new();
        let _never = goals.must("a frame was taken over");
        panic!("the case failed");
    });
    assert_eq!(text, "the case failed");
}

/// The process's environment is not a test's to change while others read it, so
/// each reading is made by this test's binary run again.
#[test]
fn a_deep_run_multiplies_the_cases_and_refuses_a_factor_it_cannot_read() {
    const TOLD: &str = "FLUI_GOALS_TELL_CASES";
    if std::env::var_os(TOLD).is_some() {
        println!("cases: {}", cases(3));
        return;
    }
    let told = |times: Option<&str>| {
        let mut run = Command::new(std::env::current_exe().expect("this binary has a path"));
        run.args(["--exact", "--nocapture"])
            .arg("goals::a_deep_run_multiplies_the_cases_and_refuses_a_factor_it_cannot_read")
            .env(TOLD, "1")
            .env_remove("FLUI_CASES_TIMES");
        if let Some(times) = times {
            run.env("FLUI_CASES_TIMES", times);
        }
        let run = run.output().expect("the binary runs again");
        let said = String::from_utf8_lossy(&run.stdout).into_owned();
        (run.status.success(), said)
    };
    for (times, cases) in [
        (None, "cases: 3\n"),
        (Some("1"), "cases: 3\n"),
        (Some("64"), "cases: 192\n"),
        (Some("4294967295"), "cases: 4294967295\n"),
    ] {
        let (passed, said) = told(times);
        assert!(passed && said.contains(cases), "{times:?} told {said:?}");
    }
    for refused in ["", "0", "-1", "deep", "4294967296"] {
        assert!(!told(Some(refused)).0, "{refused:?} was taken");
    }
}
