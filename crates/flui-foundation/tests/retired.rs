//! Values on their way out of a tree: the order they are handed out in, and what a queue that is
//! dropped does with them (ADR-0541 §2, §5).

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::RetiredStack;

fn taken<T>(retired: &mut RetiredStack<T>) -> Vec<T> {
    std::iter::from_fn(|| retired.take_newest()).collect()
}

#[test]
fn the_newest_goes_first_and_a_late_group_counts_as_the_oldest_of_its_pass() {
    let mut retired = RetiredStack::new();
    // A pass with nothing late, whose values still wait when the next one begins.
    retired.append(&mut vec!["first a", "first b"]);
    let end = retired.mark();
    retired.end_pass(end);

    retired.append(&mut vec!["leaf", "parent"]);
    let late = retired.mark();
    retired.append(&mut vec!["late leaf", "late parent"]);
    retired.end_pass(late);

    assert_eq!(retired.len(), 6);
    assert_eq!(
        taken(&mut retired),
        [
            "parent",
            "leaf",
            "late parent",
            "late leaf",
            "first b",
            "first a"
        ]
    );
    assert!(retired.is_empty());
}

/// Values taken in the middle of a pass leave the late group its place before what is left.
#[test]
fn a_late_group_keeps_its_place_when_values_were_taken_before_it() {
    let mut retired = RetiredStack::new();
    retired.append(&mut vec!["old", "older pass"]);
    let end = retired.mark();
    retired.end_pass(end);
    assert_eq!(retired.take_newest(), Some("older pass"));

    retired.push("parent");
    let late = retired.mark();
    retired.push("late");
    retired.end_pass(late);
    assert_eq!(taken(&mut retired), ["parent", "late", "old"]);
}

/// A mark from before the last pass ended takes no value of that pass along.
#[test]
fn a_mark_of_an_earlier_pass_moves_nothing_of_it() {
    let mut retired = RetiredStack::new();
    let stale = retired.mark();
    retired.append(&mut vec!["leaf", "parent"]);
    let end = retired.mark();
    retired.end_pass(end);
    retired.append(&mut vec!["next leaf", "next parent"]);
    retired.end_pass(stale);
    assert_eq!(
        taken(&mut retired),
        ["next parent", "next leaf", "parent", "leaf"]
    );
}

struct DropLogger(&'static str, Rc<RefCell<Vec<&'static str>>>);

impl Drop for DropLogger {
    fn drop(&mut self) {
        self.1.borrow_mut().push(self.0);
        assert!(self.0 != "panics", "the destructor fails");
    }
}

#[test]
fn a_dropped_queue_destroys_each_value_past_a_panic_which_goes_on_at_the_end() {
    let log = Rc::default();
    let mut retired = RetiredStack::new();
    for name in ["oldest", "panics", "panics", "newest"] {
        retired.push(DropLogger(name, Rc::clone(&log)));
    }
    let dropped = flui_foundation::panic::catch(|| drop(retired));
    assert!(dropped.is_err());
    assert_eq!(*log.borrow(), ["newest", "panics", "panics", "oldest"]);
}

/// A late group longer than a page, over several pages, takes its place as a short one does.
#[test]
fn a_late_group_of_many_pages_counts_as_the_oldest_of_its_pass() {
    let mut retired = RetiredStack::new();
    retired.append(&mut (0..100).collect());
    let end = retired.mark();
    retired.end_pass(end);
    retired.append(&mut (100..1_000).collect());
    let late = retired.mark();
    retired.append(&mut (1_000..1_401).collect());
    retired.end_pass(late);
    assert!(
        taken(&mut retired).into_iter().eq((100..1_000)
            .rev()
            .chain((1_000..1_401).rev())
            .chain((0..100).rev()))
    );
}
