//! `Hosted`: a listener list inside its value's allocation delivers as a
//! `ChangeNotifier` does (registration order, each listener contained, a
//! re-entrant round first), its subscriptions detach through that
//! allocation, and a value moved out of it admits nothing and keeps no
//! listener (ADR-0423 §1, ADR-0287 §1).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::panic::{catch, payload_text};
use flui_foundation::{Hosted, Listenable};

/// A value one owner writes, which tells its readers after each write.
type Level = Hosted<Cell<u32>>;

/// Stores `value` in `level`, then notifies.
fn set(level: &Level, value: u32) {
    level.set(value);
    level.notify();
}

/// What each listener saw, in the order it ran.
type Seen = Rc<RefCell<Vec<(&'static str, u32)>>>;

/// A listener that records `level`'s value under `name`; it holds the level
/// weakly, as a reader that does not own its source does.
fn recording(level: &Rc<Level>, seen: &Seen, name: &'static str) -> Rc<dyn Fn()> {
    let (level, seen) = (Rc::downgrade(level), Rc::clone(seen));
    Rc::new(move || {
        let level = level.upgrade().expect("the level outlives its round");
        seen.borrow_mut().push((name, level.get()));
    })
}

fn listeners_run_in_order_and_read_the_committed_value() {
    let level = Hosted::new(Cell::new(0));
    let seen = Seen::default();
    let _first = level.listen(recording(&level, &seen, "first"));
    let _second = level.listen(recording(&level, &seen, "second"));
    set(&level, 7);
    assert_eq!(*seen.borrow(), [("first", 7), ("second", 7)]);
}

fn a_detached_listener_is_not_told_and_its_callback_goes() {
    let level = Hosted::new(Cell::new(0));
    let seen = Seen::default();
    let callback = recording(&level, &seen, "reader");
    let listening = level.listen(Rc::clone(&callback));
    assert_eq!(
        Rc::strong_count(&callback),
        2,
        "the list holds the callback"
    );
    listening.detach();
    assert_eq!(
        Rc::strong_count(&callback),
        1,
        "detaching drops the list's share"
    );
    set(&level, 1);
    assert!(seen.borrow().is_empty());
}

fn a_panicking_listener_keeps_the_rest_of_the_round() {
    let level = Hosted::new(Cell::new(0));
    let seen = Seen::default();
    let _panics = level.listen(Rc::new(|| panic!("listener failed")));
    let _after = level.listen(recording(&level, &seen, "after"));

    let failure = catch(|| set(&level, 5)).expect_err("the listener's panic resumes from `notify`");
    assert_eq!(payload_text(failure.payload()), Some("listener failed"));
    assert_eq!(
        *seen.borrow(),
        [("after", 5)],
        "the listener after the panicking one still ran"
    );

    // The next round still delivers.
    let failure = catch(|| set(&level, 6)).expect_err("the panicking listener runs again");
    drop(failure);
    assert_eq!(*seen.borrow(), [("after", 5), ("after", 6)]);
}

fn a_listener_that_notifies_again_delivers_its_own_round_first() {
    let level = Hosted::new(Cell::new(0));
    let seen = Seen::default();
    // Clamps every value above 10 back to 10, from inside the round.
    let _clamp = level.listen({
        let level = Rc::downgrade(&level);
        Rc::new(move || {
            let level = level.upgrade().expect("the level outlives its round");
            if level.get() > 10 {
                set(&level, 10);
            }
        })
    });
    let _reader = level.listen(recording(&level, &seen, "reader"));

    set(&level, 12);
    assert_eq!(
        *seen.borrow(),
        [("reader", 10), ("reader", 10)],
        "the inner round reaches the reader before the outer one, and both read the stored value"
    );
}

fn a_listener_detached_during_a_round_is_skipped() {
    let level = Hosted::new(Cell::new(0));
    let seen = Seen::default();
    let later: Rc<RefCell<Option<flui_foundation::Subscription>>> = Rc::default();
    let _detacher = level.listen({
        let later = Rc::clone(&later);
        Rc::new(move || {
            if let Some(subscription) = later.borrow_mut().take() {
                subscription.detach();
            }
        })
    });
    *later.borrow_mut() = Some(level.listen(recording(&level, &seen, "later")));
    set(&level, 1);
    assert!(
        seen.borrow().is_empty(),
        "the listener detached by an earlier one is skipped"
    );
}

fn a_subscription_outliving_its_value_detaches_quietly() {
    let level = Hosted::new(Cell::new(0));
    let seen = Seen::default();
    let callback = recording(&level, &seen, "reader");
    let listening = level.listen(Rc::clone(&callback));
    drop(level);
    assert_eq!(
        Rc::strong_count(&callback),
        1,
        "the value's list dropped its callbacks with it"
    );
    listening.detach();
}

/// A value moved out of its `Rc` is orphaned: a listener it is offered is
/// dropped at once with an inert subscription, and its next `notify` calls
/// none of the listeners it held and drops them.
///
/// Red-check: admit a listener while orphaned, and the list grows by one
/// entry per listen that no detach removes; deliver while orphaned, and the
/// listener whose subscription can no longer reach it still runs.
fn a_value_moved_out_of_its_allocation_admits_nothing_and_releases_its_listeners() {
    let level = Hosted::new(Cell::new(0));
    let runs = Rc::new(Cell::new(0_u32));
    let counting = {
        let runs = Rc::clone(&runs);
        Rc::new(move || runs.set(runs.get() + 1)) as Rc<dyn Fn()>
    };
    let held = level.listen(Rc::clone(&counting));
    let moved: Level = Rc::into_inner(level).expect("the only owner");
    assert_eq!(Rc::strong_count(&counting), 2, "the moved list holds it");

    for _ in 0..3 {
        moved.listen(Rc::clone(&counting)).detach();
    }
    assert_eq!(
        Rc::strong_count(&counting),
        2,
        "an orphaned value admits no listener"
    );

    moved.set(4);
    moved.notify();
    assert_eq!(runs.get(), 0, "an orphaned value delivers nothing");
    assert_eq!(
        Rc::strong_count(&counting),
        1,
        "and drops the listeners no subscription can reach"
    );
    held.detach();
    assert_eq!(moved.get(), 4);
}

#[test]
fn hosted_contract() {
    crate::run_table(&[
        (
            "listeners run in order and read the committed value",
            listeners_run_in_order_and_read_the_committed_value,
        ),
        (
            "a detached listener is not told and its callback goes",
            a_detached_listener_is_not_told_and_its_callback_goes,
        ),
        (
            "a panicking listener keeps the rest of the round",
            a_panicking_listener_keeps_the_rest_of_the_round,
        ),
        (
            "a listener that notifies again delivers its own round first",
            a_listener_that_notifies_again_delivers_its_own_round_first,
        ),
        (
            "a listener detached during a round is skipped",
            a_listener_detached_during_a_round_is_skipped,
        ),
        (
            "a subscription outliving its value detaches quietly",
            a_subscription_outliving_its_value_detaches_quietly,
        ),
        (
            "a value moved out of its allocation admits nothing and releases its listeners",
            a_value_moved_out_of_its_allocation_admits_nothing_and_releases_its_listeners,
        ),
    ]);
}
