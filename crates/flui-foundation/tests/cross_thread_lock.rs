//! `flui_foundation::sync`: the lock and condvar for state two threads share.

use std::cell::Cell;
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use flui_foundation::panic::catch;
use flui_foundation::sync::{
    CrossThreadCondvar, CrossThreadMutex, CrossThreadMutexGuard, CrossThreadReentrantMutex, WaitEnd,
};

/// A panic contained while the guard is held releases the lock without
/// poisoning it: the next caller reads the value as the panic left it.
#[test]
fn a_panic_under_the_guard_leaves_the_lock_usable() {
    let lock = CrossThreadMutex::new(vec![1]);
    let caught = catch(|| {
        let mut held = lock.lock();
        held.push(2);
        panic!("contained while the guard is held");
    });
    drop(caught);
    assert!(lock.try_lock().is_some(), "the unwind released the lock");
    assert_eq!(*lock.lock(), [1, 2]);
}

/// `try_lock` refuses while another guard holds the lock and succeeds after
/// it drops.
#[test]
fn try_lock_answers_none_while_held() {
    let lock = CrossThreadMutex::new(0_u32);
    let held = lock.lock();
    assert!(lock.try_lock().is_none());
    drop(held);
    *lock.try_lock().expect("free once the guard dropped") += 1;
    assert_eq!(*lock.lock(), 1);
}

/// A mapped guard reaches one field and keeps the whole value locked.
#[test]
fn a_mapped_guard_keeps_the_lock_held() {
    let lock = CrossThreadMutex::new((1_u8, String::from("a")));
    let mut name = CrossThreadMutexGuard::map(lock.lock(), |pair| &mut pair.1);
    name.push('b');
    assert!(lock.try_lock().is_none(), "the mapped guard holds the lock");
    drop(name);
    assert_eq!(lock.lock().1, "ab");
}

#[derive(Default)]
struct Handshake {
    waiting: bool,
    ready: bool,
}

type Shared = Arc<(CrossThreadMutex<Handshake>, CrossThreadCondvar)>;

/// Starts a thread that marks itself waiting under the lock and then waits
/// for `ready`, and returns once it is parked: it set `waiting` under the
/// lock and released the lock only by entering its wait. The thread answers
/// whether it was woken before its 30 s deadline.
fn park_one_waiter() -> (Shared, thread::JoinHandle<bool>) {
    let shared = Shared::default();
    let waiter = {
        let shared = Arc::clone(&shared);
        thread::spawn(move || {
            let (state, changed) = &*shared;
            let mut state = state.lock();
            state.waiting = true;
            let _ = changed.notify_all();
            let deadline = Instant::now() + Duration::from_secs(30);
            while !state.ready {
                if changed.wait_until(&mut state, deadline) == WaitEnd::TimedOut {
                    return false;
                }
            }
            true
        })
    };
    {
        let (state, changed) = &*shared;
        let mut state = state.lock();
        while !state.waiting {
            let _ = changed.wait_until(&mut state, Instant::now() + Duration::from_secs(30));
        }
    }
    (shared, waiter)
}

/// `notify_all` wakes the parked waiter and counts it; with nobody waiting
/// it counts none, and a wait nobody notifies ends at its deadline.
#[test]
fn the_condvar_wakes_a_waiter_on_another_thread_and_times_out_otherwise() {
    let (shared, waiter) = park_one_waiter();
    {
        let (state, changed) = &*shared;
        let mut state = state.lock();
        state.ready = true;
        assert_eq!(changed.notify_all(), 1, "the waiter was parked");
    }
    assert!(
        waiter.join().expect("the waiter does not panic"),
        "woken before its deadline"
    );

    let (state, changed) = &*shared;
    assert_eq!(changed.notify_all(), 0, "nobody waits once the waiter left");
    let mut state = state.lock();
    assert_eq!(
        changed.wait_until(&mut state, Instant::now() + Duration::from_millis(10)),
        WaitEnd::TimedOut
    );
    assert_eq!(
        changed.wait_for(&mut state, Duration::from_millis(10)),
        WaitEnd::TimedOut
    );
}

/// `{:?}` prints the value, never blocks on a held lock, and names the
/// condvar.
#[test]
fn debug_prints_the_value_and_never_blocks() {
    let lock = CrossThreadMutex::new((1_u8, "a"));
    assert_eq!(
        format!("{lock:?}"),
        r#"CrossThreadMutex { data: (1, "a") }"#
    );
    let held = lock.lock();
    assert_eq!(format!("{held:?}"), r#"(1, "a")"#);
    assert_eq!(format!("{lock:?}"), "CrossThreadMutex { data: <locked> }");
    let part = CrossThreadMutexGuard::map(held, |pair| &mut pair.1);
    assert_eq!(format!("{part:?}"), r#""a""#);
    assert_eq!(
        format!("{:?}", CrossThreadCondvar::new()),
        "CrossThreadCondvar"
    );
}

/// `get_mut` reaches the value through the exclusive borrow, with no guard.
#[test]
fn get_mut_changes_the_value_without_a_guard() {
    let mut lock = CrossThreadMutex::new(1_u32);
    *lock.get_mut() += 1;
    assert_eq!(*lock.lock(), 2);
}

/// `wait_while_until` decides by the condition, not by how the wait ended:
/// a condition already clear does not wait, one still holding at the
/// deadline times out, and one that clears as the time runs out is `Woken`.
#[test]
fn wait_while_until_ends_on_the_condition_not_on_the_wake() {
    let lock = CrossThreadMutex::new(Handshake {
        waiting: false,
        ready: true,
    });
    let changed = CrossThreadCondvar::new();
    let mut held = lock.lock();
    assert_eq!(
        changed.wait_while_until(&mut held, |state| !state.ready, Instant::now()),
        WaitEnd::Woken,
        "a condition already clear does not wait"
    );
    assert_eq!(
        changed.wait_while_until(&mut held, |state| state.ready, Instant::now()),
        WaitEnd::TimedOut,
        "a condition still holding at the deadline times out"
    );
    let mut checks = 0;
    assert_eq!(
        changed.wait_while_until(
            &mut held,
            |_| {
                checks += 1;
                checks == 1
            },
            Instant::now(),
        ),
        WaitEnd::Woken,
        "a condition that clears as the deadline passes is not a timeout"
    );
    assert_eq!(checks, 2, "a timeout checks the condition once more");
}

/// The holder locks the reentrant mutex again on its own thread without
/// blocking, another thread waits until every guard of the holder has
/// dropped, and `{:?}` prints `<locked>` from a third thread meanwhile. Each
/// blocking step runs off the test thread behind a timed receive, so a lock
/// that does not re-enter, or a `{:?}` that waits, fails instead of hanging.
#[test]
fn a_reentrant_lock_admits_its_holder_and_blocks_another_thread() {
    let lock = Arc::new(CrossThreadReentrantMutex::new(Cell::new(0_u32)));
    let (holding, holding_rx) = mpsc::channel();
    let (release, release_rx) = mpsc::channel::<()>();
    let holder = {
        let lock = Arc::clone(&lock);
        thread::spawn(move || {
            let outer = lock.lock();
            let inner = lock.lock();
            inner.set(1);
            holding.send(outer.get()).expect("the test thread listens");
            drop(inner);
            release_rx
                .recv()
                .expect("the test thread releases the holder");
            outer.set(2);
        })
    };
    assert_eq!(
        holding_rx.recv_timeout(Duration::from_secs(10)),
        Ok(1),
        "the holder locks again at once, and both guards reach the one value"
    );

    let (trying, trying_rx) = mpsc::channel();
    let (entered, entered_rx) = mpsc::channel();
    let other = {
        let lock = Arc::clone(&lock);
        thread::spawn(move || {
            trying.send(()).expect("the test thread listens");
            let held = lock.lock();
            entered.send(held.get()).expect("the test thread listens");
        })
    };
    trying_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("the other thread starts");
    assert!(
        entered_rx.recv_timeout(Duration::from_millis(100)).is_err(),
        "the other thread waits while the holder keeps one guard"
    );
    let (printed, printed_rx) = mpsc::channel();
    let printer = {
        let lock = Arc::clone(&lock);
        thread::spawn(move || {
            printed
                .send(format!("{lock:?}"))
                .expect("the test thread listens");
        })
    };
    assert_eq!(
        printed_rx.recv_timeout(Duration::from_secs(10)).as_deref(),
        Ok("CrossThreadReentrantMutex { data: <locked> }"),
        "`{{:?}}` does not wait for a lock another thread holds"
    );
    printer.join().expect("the printer ends");

    release.send(()).expect("the holder listens");
    assert_eq!(
        entered_rx.recv_timeout(Duration::from_secs(10)),
        Ok(2),
        "the other thread enters once the last guard dropped"
    );
    holder.join().expect("the holder ends");
    other.join().expect("the other thread ends");

    let guard = lock.lock();
    assert_eq!(format!("{guard:?}"), "Cell { value: 2 }");
    assert_eq!(
        format!("{lock:?}"),
        "CrossThreadReentrantMutex { data: Cell { value: 2 } }",
        "the holder's own thread reads the value through `{{:?}}`"
    );
}
