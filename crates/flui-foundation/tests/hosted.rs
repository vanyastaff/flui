//! `Hosted`: a listener list inside its value's allocation delivers as a
//! `ChangeNotifier` does (registration order, each listener contained, a
//! re-entrant round first), its subscriptions detach through that
//! allocation, and a value moved out of it admits nothing, keeps no
//! listener and panics in a debug build (ADR-0423 §1, ADR-0287 §1).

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

/// A listener that notifies again after an earlier listener of the round
/// panicked gets its nested round back, even when a listener panics in it:
/// the outer round's failure is the one the round resumes, and the nested
/// panic is dropped beside it, as a second panic of one round is.
///
/// Red-check: let `deliver` ignore the list's failure latch, and a nested
/// round's own panic unwinds out of the listener that called it.
/// ```diff
/// src/panic.rs
/// -        if signal.get() {
/// -            self.inherit_failure();
/// -        }
/// ```
fn a_nested_round_after_a_contained_panic_returns_to_its_caller() {
    let level = Hosted::new(Cell::new(0));
    let seen = Seen::default();
    let _first = level.listen({
        let level = Rc::downgrade(&level);
        Rc::new(move || {
            let level = level.upgrade().expect("the level outlives its round");
            assert!(level.get() != 1, "outer listener failed");
        })
    });
    let _again = level.listen({
        let (level, seen) = (Rc::downgrade(&level), Rc::clone(&seen));
        Rc::new(move || {
            let level = level.upgrade().expect("the level outlives its round");
            if level.get() == 1 {
                set(&level, 2);
                seen.borrow_mut()
                    .push(("after the nested round", level.get()));
            }
        })
    });
    let _last = level.listen({
        let level = Rc::downgrade(&level);
        Rc::new(move || {
            let level = level.upgrade().expect("the level outlives its round");
            assert!(level.get() != 2, "nested listener failed");
        })
    });

    let failure = catch(|| set(&level, 1)).expect_err("the outer round resumes its first panic");
    assert_eq!(
        payload_text(failure.payload()),
        Some("outer listener failed")
    );
    assert_eq!(
        *seen.borrow(),
        [("after the nested round", 2)],
        "the nested round returned to the listener that ran it"
    );
}

/// Two listeners that panic in one round: both run, and the first panic is
/// the one `notify` resumes.
fn of_two_panicking_listeners_the_first_resumes() {
    let level = Hosted::new(Cell::new(0));
    let seen = Seen::default();
    let _first = level.listen(Rc::new(|| panic!("first listener failed")));
    let _second = level.listen(Rc::new(|| panic!("second listener failed")));
    let _after = level.listen(recording(&level, &seen, "after"));

    let failure = catch(|| set(&level, 3)).expect_err("a listener's panic resumes");
    assert_eq!(
        payload_text(failure.payload()),
        Some("first listener failed")
    );
    assert_eq!(*seen.borrow(), [("after", 3)], "the round ran to its end");
}

/// A value moved out of its `Rc` is orphaned. A listener it is offered is
/// dropped at once, and its `notify` drops the listeners it held and calls
/// none of them; each use panics in a debug build and hands out an inert
/// subscription or returns in a release build.
///
/// Red-check: admit a listener while orphaned, and the list grows by one
/// entry per listen that no detach removes.
/// ```diff
/// src/notifier/hosted.rs
/// -            drop(listener);
/// +            self.listeners.admit(listener);
/// ```
/// Red-check: deliver while orphaned, and the listener whose subscription can
/// no longer reach it still runs.
/// ```diff
/// src/notifier/hosted.rs
/// -            self.listeners.release_all();
/// +            Notifier::<()>::deliver(&self.listeners, &(), None, &mut PanicRecovery::new().scope(), || {}, None);
/// +            self.listeners.release_all();
/// ```
/// Red-check: drop the report, and a debug build's `listen` and `notify` pass
/// quietly.
/// ```diff
/// src/notifier/hosted.rs
/// -            orphan_used("listen");
/// @@
/// -            orphan_used("notify");
/// ```
fn a_value_moved_out_of_its_allocation_is_refused_loudly() {
    let level = Hosted::new(Cell::new(0));
    let runs = Rc::new(Cell::new(0_u32));
    let counting = {
        let runs = Rc::clone(&runs);
        Rc::new(move || runs.set(runs.get() + 1)) as Rc<dyn Fn()>
    };
    let held = level.listen(Rc::clone(&counting));
    let moved: Level = Rc::into_inner(level).expect("the only owner");
    assert_eq!(Rc::strong_count(&counting), 2, "the moved list holds it");

    let orphan_use = |used: Result<(), flui_foundation::panic::CaughtPanic>, operation: &str| {
        if cfg!(debug_assertions) {
            let failure = used.expect_err("a debug build panics on an orphan's use");
            let text = payload_text(failure.payload()).expect("a text payload");
            assert!(
                text.contains(&format!("Hosted::{operation} on a value moved out")),
                "{text}"
            );
        } else {
            used.expect("a release build warns and goes on");
        }
    };

    for _ in 0..3 {
        orphan_use(
            catch(|| moved.listen(Rc::clone(&counting)).detach()),
            "listen",
        );
    }
    assert_eq!(
        Rc::strong_count(&counting),
        2,
        "an orphaned value admits no listener"
    );

    moved.set(4);
    orphan_use(catch(|| moved.notify()), "notify");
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
            "a nested round after a contained panic returns to its caller",
            a_nested_round_after_a_contained_panic_returns_to_its_caller,
        ),
        (
            "of two panicking listeners the first resumes",
            of_two_panicking_listeners_the_first_resumes,
        ),
        (
            "a value moved out of its allocation is refused loudly",
            a_value_moved_out_of_its_allocation_is_refused_loudly,
        ),
    ]);
}
