//! Every Material button performs an intent as well as it calls a function (ADR-0526 §5): a contact, a key and an agent
//! press it through the action above it, and it is disabled where that cannot be done.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_material::{
    BackButton, Chip, ElevatedButton, FilledButton, FloatingActionButton, IconButton,
    OutlinedButton, TextButton, Theme, ThemeData,
};
use flui_protocol::wire::{ActionName, Role};
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{Actions, CallbackAction, Center, Intent, Text};
use flui_testing::scenario::{ArgumentValues, Tester, find, matcher};

/// Takes tickets.
#[derive(Clone, Intent)]
struct Take {
    #[argument(least = 1, most = 12)]
    count: u32,
}

/// A button of each kind, which takes `count` tickets.
type Made = fn(count: u32) -> BoxedView;

const BUTTONS: [(&str, Made); 9] = [
    ("elevated", |count| {
        ElevatedButton::new(Text::new("Take"))
            .performs(Take { count })
            .boxed()
    }),
    ("filled", |count| {
        FilledButton::new(Text::new("Take"))
            .performs(Take { count })
            .boxed()
    }),
    ("tonal", |count| {
        FilledButton::tonal(Text::new("Take"))
            .performs(Take { count })
            .boxed()
    }),
    ("outlined", |count| {
        OutlinedButton::new(Text::new("Take"))
            .performs(Take { count })
            .boxed()
    }),
    ("text", |count| {
        TextButton::new(Text::new("Take"))
            .performs(Take { count })
            .boxed()
    }),
    ("icon", |count| {
        IconButton::new(Text::new("Take"))
            .performs(Take { count })
            .boxed()
    }),
    ("back", |count| {
        BackButton::new().performs(Take { count }).boxed()
    }),
    ("floating", |count| {
        FloatingActionButton::new()
            .child(Text::new("Take"))
            .performs(Take { count })
            .boxed()
    }),
    ("chip", |count| {
        Chip::new(Text::new("Take"))
            .performs(Take { count })
            .boxed()
    }),
];

/// The button under an action that notes what it takes.
#[test]
fn a_button_performs_its_intent() {
    for (name, made) in BUTTONS {
        let taken = Rc::<RefCell<Vec<u32>>>::default();
        let takes = Rc::clone(&taken);
        let booth = |count| {
            let takes = Rc::clone(&takes);
            let take =
                CallbackAction::new(move |_, take: &Take| takes.borrow_mut().push(take.count));
            let button = Center::new().child(made(count));
            Actions::new(Theme::new(ThemeData::light(), button)).action(take)
        };
        let button = find::role(Role::Button);

        let mut t = Tester::mount(booth(2));
        t.expect(&button, matcher::enabled());
        t.tap(&button);
        assert_eq!(*taken.borrow(), [2], "{name}: a contact");
        t.semantics_action(&button, ActionName::Focus);
        t.press_keys(&["Enter"]);
        assert_eq!(*taken.borrow(), [2, 2], "{name}: a key");
        let given = ArgumentValues::new().with("count", 12);
        t.semantics_action_with(&button, ActionName::Invoke, given);
        assert_eq!(*taken.borrow(), [2, 2, 12], "{name}: an agent");
        let given = ArgumentValues::new().with("count", 13);
        let refused = t.try_semantics_action_with(&button, ActionName::Invoke, given);
        let refused = refused.expect_err("twelve at most").to_string();
        assert!(
            refused.contains("count takes 1..=12, not 13"),
            "{name}: {refused}"
        );
        t.finish();

        let mut t = Tester::mount(booth(0));
        t.expect(&button, matcher::disabled());
        assert!(
            t.read(&button).forms.is_empty(),
            "{name}: nothing is offered"
        );
        t.finish();
        assert_eq!(*taken.borrow(), [2, 2, 12], "{name}");
    }
}

/// A chip that can be deleted stays on for that while its action is off: its delete button is pressed by a
/// screen reader and an agent as by a contact, and the chip itself is no button then.
#[test]
fn a_chip_whose_action_is_off_is_deleted() {
    let deleted = Rc::<Cell<u32>>::default();
    let deletes = Rc::clone(&deleted);
    let chip = Chip::new(Text::new("Tickets"))
        .performs(Take { count: 0 })
        .on_deleted(move |_| deletes.set(deletes.get() + 1));
    let chip = Center::new().child(chip);
    let take = CallbackAction::new(|_, _: &Take| -> () { panic!("none are taken") });
    let view = Actions::new(Theme::new(ThemeData::light(), chip)).action(take);
    let mut t = Tester::mount(view);
    let delete = find::role(Role::Button);
    t.expect(&delete.clone().all(), matcher::count(1));
    t.expect(&delete, matcher::enabled());
    t.semantics_action(&delete, ActionName::Invoke);
    t.tap(&delete);
    assert_eq!(deleted.get(), 2);
    t.finish();
}
