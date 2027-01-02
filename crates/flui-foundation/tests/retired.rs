//! Values on their way out of a tree: the order they are handed out in, and what a queue that is
//! dropped does with them (ADR-0541 §2, §5).

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::RetiredStack;

fn taken<T>(retired_stack: &mut RetiredStack<T>) -> Vec<T> {
    std::iter::from_fn(|| retired_stack.take_newest()).collect()
}

#[test]
fn the_newest_goes_first_and_a_late_group_counts_as_the_oldest_of_its_pass() {
    let mut retired_stack = RetiredStack::new();
    // A pass with nothing late, whose values still wait when the next one begins.
    retired_stack.append(&mut vec!["first a", "first b"]);
    let end = retired_stack.mark();
    retired_stack.end_pass(end);

    retired_stack.append(&mut vec!["leaf", "parent"]);
    let late = retired_stack.mark();
    retired_stack.append(&mut vec!["late leaf", "late parent"]);
    retired_stack.end_pass(late);

    assert_eq!(retired_stack.len(), 6);
    assert_eq!(
        taken(&mut retired_stack),
        [
            "parent",
            "leaf",
            "late parent",
            "late leaf",
            "first b",
            "first a"
        ]
    );
    assert!(retired_stack.is_empty());
}

/// Values taken in the middle of a pass leave the late group its place before what is left.
#[test]
fn a_late_group_keeps_its_place_when_values_were_taken_before_it() {
    let mut retired_stack = RetiredStack::new();
    retired_stack.append(&mut vec!["old", "older pass"]);
    let end = retired_stack.mark();
    retired_stack.end_pass(end);
    assert_eq!(retired_stack.take_newest(), Some("older pass"));

    retired_stack.push("parent");
    let late = retired_stack.mark();
    retired_stack.push("late");
    retired_stack.end_pass(late);
    assert_eq!(taken(&mut retired_stack), ["parent", "late", "old"]);
}

/// A mark from before the last pass ended takes no value of that pass along.
#[test]
fn a_mark_of_an_earlier_pass_moves_nothing_of_it() {
    let mut retired_stack = RetiredStack::new();
    let stale = retired_stack.mark();
    retired_stack.append(&mut vec!["leaf", "parent"]);
    let end = retired_stack.mark();
    retired_stack.end_pass(end);
    retired_stack.append(&mut vec!["next leaf", "next parent"]);
    retired_stack.end_pass(stale);
    assert_eq!(
        taken(&mut retired_stack),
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
    let mut retired_stack = RetiredStack::new();
    for name in ["oldest", "panics", "panics", "newest"] {
        retired_stack.push(DropLogger(name, Rc::clone(&log)));
    }
    let dropped = flui_foundation::panic::catch(|| drop(retired_stack));
    assert!(dropped.is_err());
    assert_eq!(*log.borrow(), ["newest", "panics", "panics", "oldest"]);
}

/// A late group longer than a page, over several pages, takes its place as a short one does.
#[test]
fn a_late_group_of_many_pages_counts_as_the_oldest_of_its_pass() {
    let mut retired_stack = RetiredStack::new();
    retired_stack.append(&mut (0..100).collect());
    let end = retired_stack.mark();
    retired_stack.end_pass(end);
    retired_stack.append(&mut (100..1_000).collect());
    let late = retired_stack.mark();
    retired_stack.append(&mut (1_000..1_401).collect());
    retired_stack.end_pass(late);
    assert!(
        taken(&mut retired_stack).into_iter().eq((100..1_000)
            .rev()
            .chain((1_000..1_401).rev())
            .chain((0..100).rev()))
    );
}
