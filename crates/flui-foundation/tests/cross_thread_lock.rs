//! `flui_foundation::sync`: the lock and condvar for state two threads share.

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use flui_foundation::panic::catch;
use flui_foundation::sync::{CrossThreadCondvar, CrossThreadMutex, CrossThreadMutexGuard, WaitEnd};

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

/// A waiter on another thread wakes when it is notified, and a wait nobody
/// notifies ends at its deadline. The waiter marks itself waiting under the
/// lock before it waits, so the notification always finds it inside `wait`.
#[test]
fn the_condvar_wakes_a_waiter_on_another_thread_and_times_out_otherwise() {
    #[derive(Default)]
    struct Handshake {
        waiting: bool,
        ready: bool,
    }
    let shared = Arc::new((
        CrossThreadMutex::new(Handshake::default()),
        CrossThreadCondvar::new(),
    ));
    let waiter = {
        let shared = Arc::clone(&shared);
        thread::spawn(move || {
            let (state, changed) = &*shared;
            let mut state = state.lock();
            state.waiting = true;
            changed.notify_all();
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
            changed.wait(&mut state);
        }
        state.ready = true;
        // The waiter set `waiting` under this lock and released it only by
        // entering its wait, so it is parked now.
        assert!(changed.notify_one(), "the waiter was parked on the condvar");
    }
    assert!(
        waiter.join().expect("the waiter does not panic"),
        "woken before its deadline"
    );

    let (state, changed) = &*shared;
    let mut state = state.lock();
    assert_eq!(
        changed.wait_until(&mut state, Instant::now() + Duration::from_millis(10)),
        WaitEnd::TimedOut
    );
}
