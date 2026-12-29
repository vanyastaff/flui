//! A `CupertinoButton` performs an intent as well as it calls a function (ADR-0526 §5).

use std::cell::RefCell;
use std::rc::Rc;

use flui_cupertino::CupertinoButton;
use flui_protocol::wire::ActionName;
use flui_sdk::widgets::{Actions, CallbackAction, Intent, Text};
use flui_testing::scenario::{ArgumentValues, Tester, find, matcher};

/// Takes tickets.
#[derive(Clone, Intent)]
struct Take {
    #[argument(least = 1, most = 12)]
    count: u32,
}

/// A contact, a key and an agent press it through the action above it, and it is disabled where that cannot be done.
#[test]
fn a_button_performs_its_intent() {
    let taken = Rc::<RefCell<Vec<u32>>>::default();
    let booth = |count| {
        let takes = Rc::clone(&taken);
        let take = CallbackAction::new(move |_, take: &Take| takes.borrow_mut().push(take.count));
        Actions::new(CupertinoButton::new(Text::new("Take")).performs(Take { count })).action(take)
    };
    let button = find::button("Take");

    let mut t = Tester::mount(booth(2));
    t.tap(&button);
    t.semantics_action(&button, ActionName::Focus);
    t.press_keys(&["Enter"]);
    let count = |count: u32| ArgumentValues::new().with("count", count);
    t.semantics_action_with(&button, ActionName::Invoke, count(12));
    assert_eq!(*taken.borrow(), [2, 2, 12]);
    let refused = t.try_semantics_action_with(&button, ActionName::Invoke, count(13));
    let refused = refused.expect_err("twelve at most").to_string();
    assert!(refused.contains("count takes 1..=12, not 13"), "{refused}");
    t.finish();

    let mut t = Tester::mount(booth(0));
    t.expect(&button, matcher::disabled());
    assert!(t.read(&button).forms.is_empty(), "nothing is offered");
    t.finish();
    assert_eq!(*taken.borrow(), [2, 2, 12]);
}
