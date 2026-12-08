//! `NotifyingCell`: the value is stored before any listener runs, an equal
//! value notifies nothing, a panicking listener leaves the value stored and
//! the rest notified, and a listener may set the cell again (ADR-0423 §1,
//! ADR-0287 §1).

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::panic::{catch, payload_text};
use flui_foundation::{Listenable, NotifyingCell};

/// What each listener saw, in the order it ran.
type Seen = Rc<RefCell<Vec<(&'static str, u32)>>>;

fn recording(cell: &Rc<NotifyingCell<u32>>, seen: &Seen, name: &'static str) -> Rc<dyn Fn()> {
    let (cell, seen) = (Rc::clone(cell), Rc::clone(seen));
    Rc::new(move || seen.borrow_mut().push((name, cell.get())))
}

fn an_equal_value_notifies_nothing() {
    let cell = Rc::new(NotifyingCell::new(3_u32));
    let seen = Seen::default();
    let _listening = cell.listen(recording(&cell, &seen, "reader"));
    assert!(!cell.set(3), "an equal value reports no change");
    assert!(seen.borrow().is_empty(), "an equal value notifies nothing");
    assert!(cell.set(4));
    assert!(!cell.set(4));
    assert_eq!(
        *seen.borrow(),
        [("reader", 4)],
        "one change, one notification"
    );
    assert_eq!(cell.get(), 4);
}

fn listeners_read_the_committed_value() {
    let cell = Rc::new(NotifyingCell::new(0_u32));
    let seen = Seen::default();
    let _first = cell.listen(recording(&cell, &seen, "first"));
    let _second = cell.listen(recording(&cell, &seen, "second"));
    cell.set(7);
    assert_eq!(*seen.borrow(), [("first", 7), ("second", 7)]);
}

fn a_detached_listener_is_not_told() {
    let cell = Rc::new(NotifyingCell::new(0_u32));
    let seen = Seen::default();
    let listening = cell.listen(recording(&cell, &seen, "reader"));
    listening.detach();
    cell.set(1);
    assert!(seen.borrow().is_empty());
}

fn a_panicking_listener_keeps_the_value_and_the_rest_of_the_round() {
    let cell = Rc::new(NotifyingCell::new(0_u32));
    let seen = Seen::default();
    let _panics = cell.listen(Rc::new(|| panic!("listener failed")));
    let _after = cell.listen(recording(&cell, &seen, "after"));

    let failure = catch(|| cell.set(5)).expect_err("the listener's panic resumes from `set`");
    assert_eq!(payload_text(failure.payload()), Some("listener failed"));
    assert_eq!(
        cell.get(),
        5,
        "the value was stored before the listener ran"
    );
    assert_eq!(
        *seen.borrow(),
        [("after", 5)],
        "the listener after the panicking one still ran"
    );

    // The next change still notifies.
    let failure = catch(|| cell.set(6)).expect_err("the panicking listener runs again");
    drop(failure);
    assert_eq!(*seen.borrow(), [("after", 5), ("after", 6)]);
}

fn a_listener_that_sets_the_cell_again_notifies_its_own_round_first() {
    let cell = Rc::new(NotifyingCell::new(0_u32));
    let seen = Seen::default();
    // Clamps every value above 10 back to 10, from inside the notification.
    let _clamp = cell.listen({
        let cell = Rc::clone(&cell);
        Rc::new(move || {
            if cell.get() > 10 {
                cell.set(10);
            }
        })
    });
    let _reader = cell.listen(recording(&cell, &seen, "reader"));

    assert!(cell.set(12));
    assert_eq!(
        cell.get(),
        10,
        "the re-entrant set is the last value stored"
    );
    assert_eq!(
        *seen.borrow(),
        [("reader", 10), ("reader", 10)],
        "the inner round reaches the reader before the outer one, and both read the stored value"
    );
}

#[test]
fn notifying_cell_contract() {
    crate::run_table(&[
        (
            "an equal value notifies nothing",
            an_equal_value_notifies_nothing,
        ),
        (
            "listeners read the committed value",
            listeners_read_the_committed_value,
        ),
        (
            "a detached listener is not told",
            a_detached_listener_is_not_told,
        ),
        (
            "a panicking listener keeps the value and the rest of the round",
            a_panicking_listener_keeps_the_value_and_the_rest_of_the_round,
        ),
        (
            "a listener that sets the cell again notifies its own round first",
            a_listener_that_sets_the_cell_again_notifies_its_own_round_first,
        ),
    ]);
}
