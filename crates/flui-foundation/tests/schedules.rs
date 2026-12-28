//! `testing::schedules` finds the classic failures of threads that meet, each
//! in the order it names, and passes the same scenario written right.

use std::sync::Arc;

use flui_foundation::sync::{
    CrossThreadCondvar, CrossThreadMutex, CrossThreadReentrantMutex, WaitEnd,
    atomic::{AtomicBool, AtomicUsize, Ordering},
    crossing, spin, thread,
};
use flui_foundation::testing::schedules::{FailedOrder, Schedules};

const RUNS: u64 = 300;

/// The order `scenario` fails in, which fails again by its seed alone.
fn failed(scenario: impl Fn() + Send + Sync + Clone + 'static) -> FailedOrder {
    let found = Schedules::new(RUNS)
        .explore(scenario.clone())
        .expect_err("one of the orders fails");
    let again = Schedules::only(found.seed).explore(scenario);
    assert_eq!(
        again.as_ref(),
        Err(&found),
        "the seed gives the order again"
    );
    found
}

#[test]
fn an_update_lost_between_a_read_and_a_write_is_found() {
    let found = failed(|| {
        let count = Arc::new(AtomicUsize::new(0));
        let other = Arc::clone(&count);
        let adder = thread::start("adder", move || {
            let seen = other.load(Ordering::SeqCst);
            other.store(seen + 1, Ordering::SeqCst);
        })
        .expect("it starts");
        let seen = count.load(Ordering::SeqCst);
        count.store(seen + 1, Ordering::SeqCst);
        adder.join().expect("it does not panic");
        assert_eq!(count.load(Ordering::SeqCst), 2, "an update was lost");
    });
    assert!(found.what.contains("an update was lost"), "{}", found.what);

    let explored = Schedules::new(RUNS).run(|| {
        let count = Arc::new(AtomicUsize::new(0));
        let other = Arc::clone(&count);
        let adder = thread::start("adder", move || other.fetch_add(1, Ordering::SeqCst))
            .expect("it starts");
        count.fetch_add(1, Ordering::SeqCst);
        adder.join().expect("it does not panic");
        assert_eq!(count.load(Ordering::SeqCst), 2);
    });
    assert_eq!(explored.runs, RUNS);
    assert!(explored.orders > 1, "one order alone: {explored:?}");
}

#[test]
fn two_locks_taken_in_opposite_orders_are_found() {
    let found = failed(|| {
        let left = Arc::new(CrossThreadMutex::new(()));
        let right = Arc::new(CrossThreadMutex::new(()));
        let (l, r) = (Arc::clone(&left), Arc::clone(&right));
        let other = thread::start("other", move || {
            let _right = r.lock();
            let _left = l.lock();
        })
        .expect("it starts");
        {
            let _left = left.lock();
            let _right = right.lock();
        }
        other.join().expect("it does not panic");
    });
    assert_eq!(
        found.what,
        "no thread can go on: `scenario` waits for a held lock, `other` waits for a held lock"
    );
}

/// A flag set outside the lock its waiter checks it under: the notification
/// falls between the check and the wait. A timed wait hides it in the
/// application, and here does not.
#[test]
fn a_wake_up_lost_before_the_wait_is_found_behind_a_timeout() {
    fn scenario(sets_under_the_lock: bool) {
        struct Bell {
            rung: AtomicBool,
            lock: CrossThreadMutex<()>,
            changed: CrossThreadCondvar,
        }
        let bell = Arc::new(Bell {
            rung: AtomicBool::new(false),
            lock: CrossThreadMutex::new(()),
            changed: CrossThreadCondvar::new(),
        });
        let rings = Arc::clone(&bell);
        let ringer = thread::start("ringer", move || {
            let held = sets_under_the_lock.then(|| rings.lock.lock());
            rings.rung.store(true, Ordering::SeqCst);
            drop(held);
            rings.changed.notify_all();
        })
        .expect("it starts");
        let mut held = bell.lock.lock();
        while !bell.rung.load(Ordering::SeqCst) {
            let end = bell
                .changed
                .wait_for(&mut held, std::time::Duration::from_secs(1));
            assert_eq!(end, WaitEnd::Woken, "no time passes in a run");
        }
        drop(held);
        ringer.join().expect("it does not panic");
    }
    let found = failed(|| scenario(false));
    assert_eq!(
        found.what,
        "no thread can go on: `scenario` waits for a notification, `ringer` ended"
    );
    Schedules::new(RUNS).run(|| scenario(true));
}

/// What is no operation of the module takes part through `crossing`.
#[test]
fn a_crossing_lets_another_thread_go_on() {
    fn scenario(names_the_crossing: bool) {
        let first = Arc::new(std::sync::OnceLock::new());
        let other = Arc::clone(&first);
        let setter = thread::start("setter", move || {
            let _set = other.set(());
        })
        .expect("it starts");
        let before = first.get().is_some();
        if names_the_crossing {
            crossing();
        }
        let after = first.get().is_some();
        setter.join().expect("it does not panic");
        assert_eq!(before, after, "it was set between the two reads");
    }
    let found = failed(|| scenario(true));
    assert!(
        found.what.contains("between the two reads"),
        "{}",
        found.what
    );
    Schedules::new(RUNS).run(|| scenario(false));
}

/// A thread that looks again until another is done lets it get done, in every
/// kind of order; one that waits for nothing is stopped.
#[test]
fn a_loop_that_looks_again_ends_and_an_endless_one_fails() {
    Schedules::new(RUNS).at_most_steps(5_000).run(|| {
        let done = Arc::new(AtomicBool::new(false));
        let sets = Arc::clone(&done);
        let other =
            thread::start("other", move || sets.store(true, Ordering::SeqCst)).expect("it starts");
        while !done.load(Ordering::SeqCst) {
            spin();
        }
        other.join().expect("it does not panic");
    });
    let found = Schedules::new(1)
        .at_most_steps(100)
        .explore(|| {
            loop {
                spin();
            }
        })
        .expect_err("it does not end");
    assert_eq!(
        found.what,
        "the threads were still at work after 100 steps: `scenario` can go on"
    );
}

/// A panic is told by a thread's handle, and a holder that locks again is let.
#[test]
fn a_panic_reaches_the_join_and_a_reentrant_lock_its_holder() {
    Schedules::new(RUNS).run(|| {
        let lock = Arc::new(CrossThreadReentrantMutex::new(()));
        let other = Arc::clone(&lock);
        let panics = thread::start("panics", move || {
            let _once = other.lock();
            let _twice = other.lock();
            std::panic::resume_unwind(Box::new(7_u8));
        })
        .expect("it starts");
        drop(lock.lock());
        let payload = panics.join().expect_err("it panicked");
        assert_eq!(payload.downcast_ref::<u8>(), Some(&7));
        drop(lock.lock());
    });
}

/// The scenario's own handle may be dropped, and what the thread asserts still
/// counts.
#[test]
fn a_panic_of_a_thread_nobody_joins_fails_the_run() {
    let found = failed(|| {
        drop(thread::start("dies", || {
            std::panic::resume_unwind(Box::new(7_u8))
        }));
    });
    assert_eq!(found.what, "`dies` panicked, and no thread joined it");
}

/// An assertion that fails ahead of a guard that waits for ever is not told as
/// a plain deadlock.
#[test]
fn a_panic_whose_unwinding_cannot_go_on_is_named() {
    struct JoinsAtDrop(Option<thread::StartedThread<()>>);
    impl Drop for JoinsAtDrop {
        fn drop(&mut self) {
            if let Some(started) = self.0.take() {
                let _ended = started.join();
            }
        }
    }
    let found = failed(|| {
        let waits = thread::start("waits", || {
            let lock = CrossThreadMutex::new(());
            CrossThreadCondvar::new().wait(&mut lock.lock());
        })
        .expect("it starts");
        let _joins = JoinsAtDrop(Some(waits));
        std::panic::resume_unwind(Box::new("the cause"));
    });
    assert_eq!(
        found.what,
        "no thread can go on: `scenario` waits for `waits` to end while a panic unwinds it, \
         `waits` waits for a notification"
    );
}

/// A failed scenario ends its run: a thread that would go on for ever over what
/// the failure left does not, and the failure is the one told.
#[test]
fn nothing_runs_after_the_scenario_failed() {
    let turns_taken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counts = Arc::clone(&turns_taken);
    let found = Schedules::new(1)
        .explore(move || {
            let counts = Arc::clone(&counts);
            let _left_to_run = thread::start("endless", move || {
                loop {
                    counts.fetch_add(1, Ordering::SeqCst);
                    spin();
                }
            });
            std::panic::resume_unwind(Box::new("the cause"));
        })
        .expect_err("the scenario panics");
    assert!(found.what.contains("the cause"), "{}", found.what);
    let taken = turns_taken.load(Ordering::SeqCst);
    assert!(taken < 100, "it went on for {taken} turns");
}

/// A start that panics, on a name no thread can have, leaves no thread behind
/// that the run would wait for.
#[test]
fn a_start_that_panics_leaves_no_thread_in_the_run() {
    Schedules::new(RUNS).run(|| {
        let refused = flui_foundation::panic::catch(|| thread::start("a\0b", || ()));
        assert!(refused.is_err());
        let other = thread::start("other", crossing).expect("it starts");
        other.join().expect("it does not panic");
    });
}

/// A wait whose time is over looks at its value once more, as outside a run.
#[test]
fn a_wait_that_ran_out_looks_once_more() {
    fn looks() -> usize {
        let (lock, changed) = (CrossThreadMutex::new(0), CrossThreadCondvar::new());
        let mut held = lock.lock();
        let end = changed.wait_while_until(
            &mut held,
            |looks| {
                *looks += 1;
                *looks < 2
            },
            std::time::Instant::now(),
        );
        assert_eq!(end, WaitEnd::Woken);
        *held
    }
    assert_eq!(looks(), 2);
    Schedules::new(1).run(|| assert_eq!(looks(), 2));
}

/// Every seed a caller may name runs its order.
#[test]
fn the_last_seed_runs_too() {
    let found = Schedules::only(u64::MAX)
        .explore(|| std::panic::resume_unwind(Box::new("reached")))
        .expect_err("the scenario panics");
    assert_eq!(found.seed, u64::MAX);
}

/// Outside a run the same types are the operating system's.
#[test]
fn a_thread_of_no_run_is_a_plain_thread() {
    let lock = Arc::new(CrossThreadMutex::new(1));
    let other = Arc::clone(&lock);
    let adds = thread::start("adds", move || {
        *other.lock() += 1;
        std::thread::current().name().map(str::to_owned)
    })
    .expect("it starts");
    assert_eq!(
        adds.join().expect("it does not panic").as_deref(),
        Some("adds")
    );
    assert_eq!(*lock.lock(), 2);
}
