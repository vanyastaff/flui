//! `testing::goals` fails a test whose cases all missed what they are for.

use flui_foundation::panic::catch;
use flui_foundation::testing::child;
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
/// each reading is made in a child.
#[test]
fn a_deep_run_multiplies_the_cases_and_refuses_a_factor_it_cannot_read() {
    const TIMES: &str = "FLUI_CASES_TIMES";
    child::of_this_test()
        .case("unset")
        .env_remove(TIMES)
        .run(|| assert_eq!(cases(3), 3));
    for (times, told) in [("1", 3), ("64", 192), ("4294967295", 4_294_967_295)] {
        child::of_this_test()
            .case(times)
            .env(TIMES, times)
            .run(|| assert_eq!(cases(3), told));
    }
    for refused in ["", "0", "-1", "deep", "4294967296"] {
        child::of_this_test()
            .case(&format!("refused {refused:?}"))
            .env(TIMES, refused)
            .run(|| assert!(catch(|| cases(3)).is_err(), "{refused:?} was taken"));
    }
}
