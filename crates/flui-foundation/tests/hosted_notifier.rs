//! `HostedNotifier`: a listener list inside its host's allocation delivers as
//! a `ChangeNotifier` does (registration order, each listener contained, a
//! re-entrant round first), its subscriptions detach through the host, and
//! a host that hands out another notifier is refused (ADR-0423 §1,
//! ADR-0287 §1).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::panic::{catch, payload_text};
use flui_foundation::{HostedNotifier, Listenable, NotifierHost};

/// A value one owner writes, which tells its readers after each write.
struct Level {
    notifier: HostedNotifier,
    value: Cell<u32>,
}

impl NotifierHost for Level {
    fn notifier(&self) -> &HostedNotifier {
        &self.notifier
    }
}

impl Level {
    fn new(value: u32) -> Rc<Self> {
        HostedNotifier::host(|notifier| Self {
            notifier,
            value: Cell::new(value),
        })
    }

    /// Stores `value`, then notifies.
    fn set(&self, value: u32) {
        self.value.set(value);
        self.notifier.notify();
    }
}

/// What each listener saw, in the order it ran.
type Seen = Rc<RefCell<Vec<(&'static str, u32)>>>;

/// A listener that records `level`'s value under `name`; it holds the level
/// weakly, as a reader that does not own its source does.
fn recording(level: &Rc<Level>, seen: &Seen, name: &'static str) -> Rc<dyn Fn()> {
    let (level, seen) = (Rc::downgrade(level), Rc::clone(seen));
    Rc::new(move || {
        let level = level.upgrade().expect("the level outlives its round");
        seen.borrow_mut().push((name, level.value.get()));
    })
}

fn listeners_run_in_order_and_read_the_committed_value() {
    let level = Level::new(0);
    let seen = Seen::default();
    let _first = level.notifier.listen(recording(&level, &seen, "first"));
    let _second = level.notifier.listen(recording(&level, &seen, "second"));
    level.set(7);
    assert_eq!(*seen.borrow(), [("first", 7), ("second", 7)]);
}

fn a_detached_listener_is_not_told_and_its_callback_goes() {
    let level = Level::new(0);
    let seen = Seen::default();
    let callback = recording(&level, &seen, "reader");
    let listening = level.notifier.listen(Rc::clone(&callback));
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
    level.set(1);
    assert!(seen.borrow().is_empty());
}

fn a_panicking_listener_keeps_the_rest_of_the_round() {
    let level = Level::new(0);
    let seen = Seen::default();
    let _panics = level.notifier.listen(Rc::new(|| panic!("listener failed")));
    let _after = level.notifier.listen(recording(&level, &seen, "after"));

    let failure = catch(|| level.set(5)).expect_err("the listener's panic resumes from `notify`");
    assert_eq!(payload_text(failure.payload()), Some("listener failed"));
    assert_eq!(
        *seen.borrow(),
        [("after", 5)],
        "the listener after the panicking one still ran"
    );

    // The next round still delivers.
    let failure = catch(|| level.set(6)).expect_err("the panicking listener runs again");
    drop(failure);
    assert_eq!(*seen.borrow(), [("after", 5), ("after", 6)]);
}

fn a_listener_that_notifies_again_delivers_its_own_round_first() {
    let level = Level::new(0);
    let seen = Seen::default();
    // Clamps every value above 10 back to 10, from inside the round.
    let _clamp = level.notifier.listen({
        let level = Rc::downgrade(&level);
        Rc::new(move || {
            let level = level.upgrade().expect("the level outlives its round");
            if level.value.get() > 10 {
                level.set(10);
            }
        })
    });
    let _reader = level.notifier.listen(recording(&level, &seen, "reader"));

    level.set(12);
    assert_eq!(
        *seen.borrow(),
        [("reader", 10), ("reader", 10)],
        "the inner round reaches the reader before the outer one, and both read the stored value"
    );
}

fn a_listener_detached_during_a_round_is_skipped() {
    let level = Level::new(0);
    let seen = Seen::default();
    let later: Rc<RefCell<Option<flui_foundation::Subscription>>> = Rc::default();
    let _detacher = level.notifier.listen({
        let later = Rc::clone(&later);
        Rc::new(move || {
            if let Some(subscription) = later.borrow_mut().take() {
                subscription.detach();
            }
        })
    });
    *later.borrow_mut() = Some(level.notifier.listen(recording(&level, &seen, "later")));
    level.set(1);
    assert!(
        seen.borrow().is_empty(),
        "the listener detached by an earlier one is skipped"
    );
}

fn a_subscription_outliving_its_host_detaches_quietly() {
    let level = Level::new(0);
    let seen = Seen::default();
    let callback = recording(&level, &seen, "reader");
    let listening = level.notifier.listen(Rc::clone(&callback));
    drop(level);
    assert_eq!(
        Rc::strong_count(&callback),
        1,
        "the host's list dropped its callbacks with it"
    );
    listening.detach();
}

/// A host whose `notifier` names the notifier of another value it holds.
struct Borrowing {
    _own: HostedNotifier,
    inner: Rc<Level>,
}

impl NotifierHost for Borrowing {
    fn notifier(&self) -> &HostedNotifier {
        &self.inner.notifier
    }
}

fn a_host_that_returns_another_notifier_is_refused() {
    let failure = catch(|| {
        let _: Rc<Borrowing> = HostedNotifier::host(|own| Borrowing {
            _own: own,
            inner: Level::new(0),
        });
    })
    .expect_err("a host whose subscriptions would detach elsewhere is refused");
    assert!(
        payload_text(failure.payload()).is_some_and(|text| text.contains("NotifierHost")),
        "the refusal names the host's contract"
    );
}

#[test]
fn hosted_notifier_contract() {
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
            "a subscription outliving its host detaches quietly",
            a_subscription_outliving_its_host_detaches_quietly,
        ),
        (
            "a host that returns another notifier is refused",
            a_host_that_returns_another_notifier_is_refused,
        ),
    ]);
}
