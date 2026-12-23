//! What a retrying assertion holds of an app, and what it says when that never comes.

use std::time::Duration;

use flui_driver::protocol::report::Report;
use flui_driver::protocol::verdict::Verdict;
use flui_driver::{Error, Locator, Role, expect, expect_soft};

use crate::trace::counter;

/// Any number of elements appears, unlike a count, and one that never does is said to have matched
/// nothing. The recorded form of the assertion judges the same.
#[test]
fn what_a_locator_matches_appears() {
    let mut driver = counter();
    let mut window = driver.main_window().expect("the main window");
    let several = Locator::role(Role::Button);
    let none = Locator::named("Decrement");
    let moment = Duration::from_millis(100);
    let several_found = expect(window.locate(several.clone())).to_appear();
    several_found.expect("the counter has buttons");
    let one = expect(window.locate(several.clone()))
        .timeout(moment)
        .to_have_count(1);
    assert!(one.is_err(), "more than one: {one:?}");
    match expect(window.locate(none.clone()))
        .timeout(moment)
        .to_appear()
    {
        Err(Error::Expectation { expected, actual }) => assert_eq!(
            (&*expected, &*actual),
            ("an element to match", "no element matched")
        ),
        other => panic!("nothing is named so: {other:?}"),
    }

    for (locator, verdict) in [(several, Verdict::Pass), (none, Verdict::Fail)] {
        let mut report = Report::new();
        expect_soft(&mut report, window.locate(locator))
            .timeout(moment)
            .to_appear();
        assert_eq!(report.verdict(), verdict, "{report:?}");
    }
}
