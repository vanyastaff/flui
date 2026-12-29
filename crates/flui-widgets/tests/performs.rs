//! A button performs an intent (ADR-0526 §5): it is enabled while the action above it is, follows the action by
//! itself, and a contact, a key and an agent press it through the same binding.

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

use flui_foundation::ChangeNotifier;
use flui_protocol::arguments::ActionForm;
use flui_protocol::wire::ActionName;
use flui_semantics::SemanticsRole;
use flui_testing::log_capture;
use flui_testing::scenario::{ArgumentValues, TestError, Tester, find, matcher};
use flui_testing::widgets::SharedSignal;
use flui_view::prelude::*;
use flui_widgets::{
    Action, ActionOutcome, Actions, Column, Intent, Press, RawButton, Semantics, SizedBox, Text,
};

/// Takes tickets off a roll.
#[derive(Clone, Intent)]
struct Take {
    #[argument(least = 1, most = 12)]
    count: u32,
}

/// Bound to nothing in these tests.
#[derive(Clone, Intent)]
struct Burn;

/// As [`Burn`].
#[derive(Clone, Intent)]
struct Fold;

/// A roll of tickets kept outside of every view: nothing is built again because it changed.
#[derive(Clone, Default)]
struct Roll {
    left: Rc<Cell<u32>>,
    taken: Rc<RefCell<Vec<u32>>>,
    changed: ChangeNotifier,
}

impl Roll {
    fn of(left: u32) -> Self {
        let roll = Self::default();
        roll.left.set(left);
        roll
    }

    fn fill(&self, left: u32) {
        self.left.set(left);
        self.changed.notify_listeners();
    }
}

impl Action<Take> for Roll {
    fn is_enabled(&self, take: &Take) -> bool {
        take.count <= self.left.get()
    }

    fn enablement_changes(&self) -> Option<ChangeNotifier> {
        Some(self.changed.clone())
    }

    fn invoke(&self, _ctx: &mut EventContext<'_>, take: &Take) -> ActionOutcome {
        self.taken.borrow_mut().push(take.count);
        self.fill(self.left.get() - take.count);
        ActionOutcome::Performed
    }
}

/// A button that takes a ticket off the roll beside one with nothing above it to perform its intent.
#[derive(Clone, StatelessView)]
struct Booth {
    roll: Roll,
    builds: Rc<Cell<u32>>,
}

impl Booth {
    fn new(roll: &Roll) -> Self {
        Self {
            roll: roll.clone(),
            builds: Rc::default(),
        }
    }
}

impl StatelessView for Booth {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.builds.set(self.builds.get() + 1);
        let take = RawButton::new(Text::new("Take")).performs(Take { count: 1 });
        let burn = RawButton::new(Text::new("Burn")).performs(Burn);
        Actions::new(Column::new((take, burn))).action(self.roll.clone())
    }
}

/// The button is on while its action is, with nothing around it built again.
#[test]
fn a_button_follows_its_action() {
    let roll = Roll::of(0);
    let booth = Booth::new(&roll);
    let builds = Rc::clone(&booth.builds);
    let mut t = Tester::mount(booth);
    let take = find::button("Take");
    t.expect(&take, matcher::disabled());

    for left in [2, 0, 1] {
        roll.fill(left);
        t.pump();
        let is_on = if left > 0 {
            matcher::enabled()
        } else {
            matcher::disabled()
        };
        t.expect(&take, is_on);
    }
    t.tap(&take);
    t.pump();
    t.expect(&take, matcher::disabled());
    assert_eq!(*roll.taken.borrow(), [1]);
    assert_eq!(builds.get(), 1, "the booth is built once");
    t.finish();
}

/// A contact, a key and assistive technology do the same operation, and an agent the same with another count.
#[test]
fn every_way_to_press_performs_the_intent() {
    let roll = Roll::of(20);
    let mut t = Tester::mount(Booth::new(&roll));
    let take = find::button("Take");
    t.tap(&take);
    t.semantics_action(&take, ActionName::Focus);
    t.press_keys(&["Enter"]);
    t.semantics_action(&take, ActionName::Invoke);
    let count = |count: u32| ArgumentValues::new().with("count", count);
    t.semantics_action_with(&take, ActionName::Invoke, count(12));
    assert_eq!(*roll.taken.borrow(), [1, 1, 1, 12]);

    let press = |t: &mut Tester, given| {
        t.try_semantics_action_with(&take, ActionName::Invoke, given)
            .expect_err("it is not done")
    };
    let declined = press(&mut t, count(6));
    assert!(
        matches!(declined, TestError::Declined { .. }),
        "five are left: {declined}"
    );
    let refused = press(&mut t, count(13));
    let says = "count takes 1..=12, not 13";
    assert!(refused.to_string().contains(says), "{refused}");
    assert_eq!(roll.left.get(), 5, "nothing was taken");
    t.finish();
}

/// A button whose intent follows a number: none is bound to an action at zero, and it takes so many otherwise.
#[derive(Clone, StatefulView)]
struct Counted {
    roll: Roll,
    count: SharedSignal<u32>,
}

struct CountedState {
    count: Signal<u32>,
}

impl StatefulView for Counted {
    type State = CountedState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        CountedState {
            count: self.count.bind(ctx),
        }
    }
}

impl ViewState<Counted> for CountedState {
    fn build(&self, view: &Counted, ctx: &dyn BuildContext) -> impl IntoView {
        let button = RawButton::new(Text::new("Take"));
        let button = match self.count.get(ctx) {
            0 | 100 => button.performs(Burn),
            200 => button.performs(Fold),
            count => button.performs(Take { count }),
        };
        Actions::new(button).action(view.roll.clone())
    }
}

/// A button built again with another intent is as that one can be performed. One that no action above performs
/// leaves it off, and the application is told so once an intent, not at each build.
#[test]
fn a_button_follows_its_intent() {
    let roll = Roll::of(5);
    let count = SharedSignal::new(0);
    let set = |to| count.update(|count| *count = to);
    let view = Counted {
        roll: roll.clone(),
        count: count.clone(),
    };
    let ((), log) = log_capture::capture(|| {
        let mut t = Tester::mount(view);
        let take = find::button("Take");
        t.expect(&take, matcher::disabled());
        set(100);
        t.pump();
        t.expect(&take, matcher::disabled());

        set(200);
        t.pump();
        t.expect(&take, matcher::disabled());

        set(3);
        t.pump();
        t.expect(&take, matcher::enabled());
        let forms = t.read(&take).forms;
        assert_eq!(forms[0].arguments[0].default, 3.into(), "{forms:?}");
        // The action of the new intent is the one it hears of.
        for (left, is_on) in [(2, false), (5, true)] {
            roll.fill(left);
            t.pump();
            let state = if is_on {
                matcher::enabled()
            } else {
                matcher::disabled()
            };
            t.expect(&take, state);
        }
        // More than are left, and more than a call may ask for.
        for more in [6, 13] {
            set(more);
            t.pump();
            t.expect(&take, matcher::disabled());
            assert_eq!(t.read(&take).forms, [] as [ActionForm; 0]);
        }
        set(6);
        roll.fill(6);
        t.pump();
        t.expect(&take, matcher::enabled());
        t.finish();
    });
    let told = log.count_containing("an intent has no action above the control");
    assert_eq!(told, 2, "{log}");
}

/// Two rolls, of which a flag says whose action the button stands under.
#[derive(Clone, StatefulView)]
struct Between {
    rolls: [Roll; 2],
    second: SharedSignal<bool>,
}

struct BetweenState {
    second: Signal<bool>,
}

impl StatefulView for Between {
    type State = BetweenState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        BetweenState {
            second: self.second.bind(ctx),
        }
    }
}

impl ViewState<Between> for BetweenState {
    fn build(&self, view: &Between, ctx: &dyn BuildContext) -> impl IntoView {
        let roll = view.rolls[usize::from(self.second.get(ctx))].clone();
        let take = RawButton::new(Text::new("Take")).performs(Take { count: 1 });
        Actions::new(take).action(roll)
    }
}

/// A button is as the action above it now is, and hears of that one's changes and not of those of the one before.
#[test]
fn a_button_follows_the_action_that_replaced_another() {
    let rolls = [Roll::of(0), Roll::of(5)];
    let second = SharedSignal::new(false);
    let view = Between {
        rolls: rolls.clone(),
        second: second.clone(),
    };
    let mut t = Tester::mount(view);
    let take = find::button("Take");
    t.expect(&take, matcher::disabled());
    second.update(|second| *second = true);
    t.pump();
    t.expect(&take, matcher::enabled());
    rolls[1].fill(0);
    t.pump();
    t.expect(&take, matcher::disabled());
    assert!(!rolls[0].changed.has_listeners(), "nobody asks it any more");
    rolls[1].fill(1);
    t.pump();
    t.tap(&take);
    assert_eq!(*rolls[1].taken.borrow(), [1]);
    assert!(rolls[0].taken.borrow().is_empty());
    t.finish();
}

/// Tells of a change from within its answers, as many times as it `tells`: it opens then, and answers what it was
/// before. It fails to answer while it is broken.
#[derive(Clone, Default)]
struct Restless {
    changed: ChangeNotifier,
    is_open: Rc<Cell<bool>>,
    tells: Rc<Cell<u32>>,
    is_broken: Rc<Cell<bool>>,
    asked: Rc<Cell<u32>>,
}

impl Restless {
    fn telling(tells: u32) -> Self {
        let restless = Self::default();
        restless.tells.set(tells);
        restless
    }

    fn mounted(&self) -> Tester {
        let take = RawButton::new(Text::new("Take")).performs(Take { count: 1 });
        Tester::mount(Actions::new(take).action(self.clone()))
    }
}

impl Action<Take> for Restless {
    fn is_enabled(&self, _take: &Take) -> bool {
        self.asked.set(self.asked.get() + 1);
        assert!(!self.is_broken.get(), "it is broken");
        let answer = self.is_open.get();
        if let Some(left) = self.tells.get().checked_sub(1) {
            self.tells.set(left);
            self.is_open.set(true);
            self.changed.notify_listeners();
        }
        answer
    }

    fn enablement_changes(&self) -> Option<ChangeNotifier> {
        Some(self.changed.clone())
    }

    fn invoke(&self, _ctx: &mut EventContext<'_>, _take: &Take) -> ActionOutcome {
        ActionOutcome::Performed
    }
}

/// What an action tells from within its answer is heard, whether a build asks or its own signal: the answer was the
/// one from before.
#[test]
fn a_change_told_from_within_an_answer_is_heard() {
    for tells_at_once in [true, false] {
        let restless = Restless::telling(u32::from(tells_at_once));
        let mut t = restless.mounted();
        if !tells_at_once {
            t.expect(&find::button("Take"), matcher::disabled());
            restless.tells.set(1);
            restless.changed.notify_listeners();
            t.pump();
        }
        t.expect(&find::button("Take"), matcher::enabled());
        t.finish();
    }
}

/// An action that tells of a change each time it is asked is asked twice for one answer, not without end.
#[test]
fn an_action_that_tells_each_time_is_asked_twice() {
    let restless = Restless::telling(u32::MAX);
    let mut t = restless.mounted();
    t.expect(&find::button("Take"), matcher::enabled());
    let asked = restless.asked.get();
    restless.changed.notify_listeners();
    assert_eq!(restless.asked.get(), asked + 2);
    t.pump();
    assert_eq!(restless.asked.get(), asked + 2, "nothing changed");
    t.finish();
}

/// An action that failed to answer its own signal is asked again at the next one.
#[test]
fn an_action_that_failed_to_answer_is_asked_again() {
    let restless = Restless::default();
    let mut t = restless.mounted();
    restless.is_broken.set(true);
    // Whether the notifier passes the failure on is its own affair.
    let _ = catch_unwind(AssertUnwindSafe(|| restless.changed.notify_listeners()));
    restless.is_broken.set(false);
    restless.is_open.set(true);
    restless.changed.notify_listeners();
    t.pump();
    t.expect(&find::button("Take"), matcher::enabled());
    t.finish_unchecked("its action failed to answer once");
}

/// A button whose build failed because its action did comes back once the action tells that it is mended, though it
/// is as enabled as it was before.
#[test]
fn a_button_whose_action_failed_in_a_build_comes_back() {
    let restless = Restless::default();
    restless.is_open.set(true);
    let word = SharedSignal::new("Take");
    let view = Named {
        word: word.clone(),
        restless: restless.clone(),
    };
    let mut t = Tester::mount(view);
    t.expect(&find::button("Take"), matcher::enabled());
    restless.is_broken.set(true);
    word.update(|word| *word = "Take one");
    t.pump();
    t.expect(&find::button("Take one"), matcher::count(0));
    restless.is_broken.set(false);
    restless.changed.notify_listeners();
    t.pump();
    t.expect(&find::button("Take one"), matcher::enabled());
    t.finish_unchecked("its action failed to answer once");
}

/// A control of an application's own around a press, whose build fails while it is told to.
#[derive(Clone, StatelessView)]
struct Fragile {
    press: Press,
    is_broken: Rc<Cell<bool>>,
}

impl StatelessView for Fragile {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        Press::host(Some(&self.press), self, ctx, |control, press, _| {
            assert!(!control.is_broken.get(), "the control fails");
            Text::new(if press.is_some() { "Open" } else { "Shut" }).boxed()
        })
    }
}

/// A control whose own build failed comes back at the next word of its action too: the answer that build was given
/// stands for nothing on the screen.
#[test]
fn a_control_that_failed_to_build_comes_back() {
    let roll = Roll::of(1);
    let is_broken = Rc::new(Cell::new(true));
    let control = Fragile {
        press: Press::performs(Take { count: 1 }),
        is_broken: Rc::clone(&is_broken),
    };
    let mut t = Tester::mount(Actions::new(control).action(roll.clone()));
    t.expect(&find::text("Open"), matcher::count(0));
    is_broken.set(false);
    roll.fill(1);
    t.pump();
    t.expect(&find::text("Open"), matcher::count(1));
    t.finish_unchecked("the control failed to build once");
}

/// A button under one action, whose words change.
#[derive(Clone, StatefulView)]
struct Named {
    word: SharedSignal<&'static str>,
    restless: Restless,
}

struct NamedState {
    word: Signal<&'static str>,
}

impl StatefulView for Named {
    type State = NamedState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        NamedState {
            word: self.word.bind(ctx),
        }
    }
}

impl ViewState<Named> for NamedState {
    fn build(&self, view: &Named, ctx: &dyn BuildContext) -> impl IntoView {
        let take = RawButton::new(Text::new(self.word.get(ctx))).performs(Take { count: 1 });
        Actions::new(take).action(view.restless.clone())
    }
}

/// A button that calls a function takes no arguments, and does nothing where some are given.
#[test]
fn a_callback_takes_no_arguments() {
    let presses = Rc::<Cell<u32>>::default();
    let pressed = Rc::clone(&presses);
    let mut t = Tester::mount(
        RawButton::new(Text::new("Take")).on_pressed(move |_| pressed.set(pressed.get() + 1)),
    );
    let take = find::button("Take");
    assert_eq!(t.read(&take).forms, [] as [ActionForm; 0]);
    let given = ArgumentValues::new().with("count", 2);
    let refused = t.try_semantics_action_with(&take, ActionName::Invoke, given);
    let refused = refused.expect_err("it takes nothing");
    let says = "there is no argument count";
    assert!(refused.to_string().contains(says), "{refused}");
    assert_eq!(presses.get(), 0);
    t.semantics_action(&take, ActionName::Invoke);
    assert_eq!(presses.get(), 1);
    t.finish();
}

/// The click of an annotation takes arguments of its own, and the handler set last is the one there is.
#[test]
fn a_click_of_an_annotation_takes_arguments() {
    let forms = || Take { count: 1 }.arguments().expect("one of twelve");
    let clicks = Rc::<RefCell<Vec<ArgumentValues>>>::default();
    let plain = Rc::<Cell<u32>>::default();
    let given = ArgumentValues::new().with("count", 3);
    for with_arguments_last in [true, false] {
        let (noted, counted) = (Rc::clone(&clicks), Rc::clone(&plain));
        let with = move |semantics: Semantics| {
            semantics.on_click_with(forms().into(), move |_, given| {
                noted.borrow_mut().push(given.clone());
                Ok(ActionOutcome::Performed)
            })
        };
        let without =
            move |semantics: Semantics| semantics.on_click(move |_| counted.set(counted.get() + 1));
        let button = Semantics::new().container(true).role(SemanticsRole::Button);
        let button = if with_arguments_last {
            with(without(button))
        } else {
            without(with(button))
        };
        let mut t = Tester::mount(button.label("Take").child(SizedBox::new(80.0, 48.0)));
        let take = find::button("Take");
        assert_eq!(t.read(&take).forms.len(), usize::from(with_arguments_last));
        t.semantics_action(&take, ActionName::Invoke);
        let asked = t.try_semantics_action_with(&take, ActionName::Invoke, given.clone());
        assert_eq!(asked.is_ok(), with_arguments_last);
        drop(asked);
        t.expect_finding(
            flui_protocol::audit::AuditRule::NoKeyboard,
            "an annotation answers a click, and nothing hosts its focus",
        );
        t.finish();
    }
    assert_eq!(*clicks.borrow(), [ArgumentValues::new(), given]);
    assert_eq!(plain.get(), 1);
}
