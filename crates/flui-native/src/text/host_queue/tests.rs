//! The host queue, run on every host.

use super::HostQueue;

#[test]
fn a_request_outside_a_store_call_runs_now() {
    let queue = HostQueue::<u32>::new();
    assert!(!queue.is_entered());
    assert_eq!(
        queue.defer(1),
        Some(1),
        "nothing is on the stack to wait for"
    );
    assert_eq!(queue.next(), None);
}

#[test]
fn requests_inside_a_store_call_wait_for_the_outermost_to_return() {
    let queue = HostQueue::<u32>::new();
    let outer = queue.enter();
    assert_eq!(queue.defer(1), None);
    let inner = queue.enter();
    assert_eq!(queue.defer(2), None);
    drop(inner);
    assert_eq!(queue.next(), None, "the outer call is still running");
    drop(outer);
    // A drained request that calls into a store queues behind the rest.
    let first = queue.next();
    let during = queue.enter();
    assert_eq!(queue.defer(3), None);
    assert_eq!(queue.next(), None, "not while the drained request runs");
    drop(during);
    assert_eq!(
        [first, queue.next(), queue.next(), queue.next()],
        [Some(1), Some(2), Some(3), None]
    );
}

#[test]
fn a_store_call_that_unwinds_still_ends() {
    let queue = HostQueue::<u32>::new();
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _entered = queue.enter();
        assert_eq!(queue.defer(1), None);
        panic!("a store callback panics");
    }));
    assert!(unwound.is_err());
    assert!(!queue.is_entered());
    assert_eq!(queue.next(), Some(1), "the next host operation drains it");
}

#[test]
fn enter_and_drain_drains_queued_ops_on_return_and_on_unwind() {
    use std::cell::RefCell;

    let queue = HostQueue::<u32>::new();
    let drained = RefCell::new(Vec::new());
    let result = queue.enter_and_drain(
        || {
            assert_eq!(queue.defer(10), None);
            assert_eq!(queue.defer(20), None);
            42
        },
        || {
            while let Some(op) = queue.next() {
                drained.borrow_mut().push(op);
            }
        },
    );
    assert_eq!(result, 42);
    assert!(!queue.is_entered());
    assert_eq!(*drained.borrow(), vec![10, 20]);

    let unwound_drained = RefCell::new(Vec::new());
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        queue.enter_and_drain(
            || {
                assert_eq!(queue.defer(30), None);
                panic!("body panic");
            },
            || {
                while let Some(op) = queue.next() {
                    unwound_drained.borrow_mut().push(op);
                }
            },
        );
    }));
    assert!(panicked.is_err());
    assert!(!queue.is_entered());
    assert_eq!(*unwound_drained.borrow(), vec![30]);
}
