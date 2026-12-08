use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use parking_lot::Mutex;

use super::{OwnerSignal, OwnerTurnSlot};

/// An owner-local wake registered in [`OwnerTurnSlot`] stays on the owner
/// thread, runs when woken from another thread, and drops on the owner thread
/// when its cross-thread handle drops elsewhere.
fn an_owner_wake_runs_on_the_owner_and_retires_there_when_dropped_off_thread() {
    let slot = OwnerTurnSlot::default();
    let signal = OwnerSignal::new(Arc::new(|| Ok(())));
    signal.start().expect("start");
    let runs = std::rc::Rc::new(std::cell::Cell::new(0_usize));
    let dropped_on = Arc::new(Mutex::new(None));
    struct OwnerOnly {
        runs: std::rc::Rc<std::cell::Cell<usize>>,
        dropped_on: Arc<Mutex<Option<std::thread::ThreadId>>>,
    }
    impl Drop for OwnerOnly {
        fn drop(&mut self) {
            *self.dropped_on.lock() = Some(std::thread::current().id());
        }
    }
    let guard = OwnerOnly {
        runs: std::rc::Rc::clone(&runs),
        dropped_on: Arc::clone(&dropped_on),
    };
    let wake = OwnerSignal::owner_wake(&signal, &slot, move || {
        guard.runs.set(guard.runs.get() + 1);
    });
    std::thread::spawn(move || {
        wake();
        wake();
    })
    .join()
    .expect("worker");
    assert_eq!(runs.get(), 0, "the closure never runs off the owner");
    assert!(!signal.drive_in(&slot));
    assert_eq!(runs.get(), 1, "coalesced into one owner-turn run");
    assert_eq!(
        *dropped_on.lock(),
        Some(std::thread::current().id()),
        "dropped on the owner thread once retired"
    );
    signal.close_in(&slot);
}

fn worker_burst_coalesces_and_reentrant_wake_gets_a_later_finite_turn() {
    let posts = Arc::new(AtomicUsize::new(0));
    let recorded = Arc::clone(&posts);
    let slot = std::rc::Rc::new(OwnerTurnSlot::default());
    let signal = OwnerSignal::new(Arc::new(move || {
        recorded.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }));
    let calls = Arc::new(AtomicUsize::new(0));
    let recorded = Arc::clone(&calls);
    let weak = Arc::downgrade(&signal);
    let weak_slot = std::rc::Rc::downgrade(&slot);
    signal
        .register_in(
            &slot,
            Box::new(move || {
                if recorded.fetch_add(1, Ordering::SeqCst) == 0 {
                    let signal = weak.upgrade().expect("live");
                    let slot = weak_slot.upgrade().expect("live");
                    signal.wake().expect("reentrant wake");
                    assert!(!signal.drive_in(&slot));
                }
            }),
        )
        .expect("register");
    signal.start().expect("start");
    let worker = Arc::clone(&signal);
    std::thread::spawn(move || {
        for _ in 0..100 {
            worker.wake().expect("wake");
        }
    })
    .join()
    .expect("worker");
    assert_eq!(posts.load(Ordering::SeqCst), 1);
    assert!(!signal.drive_in(&slot));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(posts.load(Ordering::SeqCst), 2);
    assert!(!signal.drive_in(&slot));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(posts.load(Ordering::SeqCst), 2);
    signal.close_in(&slot);
}

/// A loop that reads what wakes asked of it begins the turn, reads, then
/// drives. A wake that lands while it reads posts the next turn, and the
/// loop reads again there: a change recorded during the first read is not
/// left for an unrelated later wake.
fn a_wake_while_the_loop_reads_gets_a_turn_that_reads_again() {
    let posts = Arc::new(AtomicUsize::new(0));
    let recorded = Arc::clone(&posts);
    let slot = OwnerTurnSlot::default();
    let signal = OwnerSignal::new(Arc::new(move || {
        recorded.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }));
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&calls);
    signal
        .register_in(
            &slot,
            Box::new(move || {
                counted.fetch_add(1, Ordering::SeqCst);
            }),
        )
        .expect("register");
    signal.start().expect("start");
    // What a background source records for the loop to read, and wakes
    // the owner for.
    let changes = Arc::new(Mutex::new(Vec::<u32>::new()));
    changes.lock().push(1);
    signal.wake().expect("wake");
    assert_eq!(posts.load(Ordering::SeqCst), 1);

    let mut read = Vec::new();
    let mut turns = 0;
    // The loop: one pass per posted turn.
    while turns < posts.load(Ordering::SeqCst) {
        turns += 1;
        let turn = signal.begin_turn();
        read.extend(std::mem::take(&mut *changes.lock()));
        if turns == 1 {
            // The source records another change while the loop reads.
            changes.lock().push(2);
            signal.wake().expect("wake");
        }
        assert!(!turn.drive_in(&slot));
    }
    assert_eq!(
        read,
        [1, 2],
        "the change made during the read was never read"
    );
    assert_eq!(turns, 2);
    // The wake during the read was the first turn's to run: the second
    // turn only read.
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    signal.close_in(&slot);
}

/// A turn begun and dropped before it was driven (a read that unwinds, a
/// loop that returns early) posts the next turn for the work still owed,
/// so the application's turn never waits for an unrelated wake.
fn an_undriven_turn_posts_the_next_one() {
    let posts = Arc::new(AtomicUsize::new(0));
    let recorded = Arc::clone(&posts);
    let slot = OwnerTurnSlot::default();
    let signal = OwnerSignal::new(Arc::new(move || {
        recorded.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }));
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&calls);
    signal
        .register_in(
            &slot,
            Box::new(move || {
                counted.fetch_add(1, Ordering::SeqCst);
            }),
        )
        .expect("register");
    signal.start().expect("start");
    signal.wake().expect("wake");
    assert_eq!(posts.load(Ordering::SeqCst), 1);

    let unwound = catch_unwind(AssertUnwindSafe(|| {
        let _turn = signal.begin_turn();
        panic!("a read panics before the turn is driven");
    }));
    assert!(unwound.is_err());
    assert_eq!(
        posts.load(Ordering::SeqCst),
        2,
        "the undriven turn posted no turn for the work it left owed"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(!signal.drive_in(&slot));
    assert_eq!(calls.load(Ordering::SeqCst), 1, "the posted turn runs it");
    assert_eq!(posts.load(Ordering::SeqCst), 2);
    signal.close_in(&slot);
}

/// Work that reaches code the owner does not own runs once the turn released
/// its state, as a message taken from the queue would: a modal loop it opens
/// (a turn it drives) still runs the owner's work.
fn work_outside_the_turn_runs_after_it_released_its_state() {
    thread_local! {
        static SLOT: OwnerTurnSlot = OwnerTurnSlot::default();
    }
    let signal = OwnerSignal::new(Arc::new(|| Ok(())));
    signal.start().expect("start");
    let nested = Rc::new(Cell::new(0_usize));
    let counted = Rc::clone(&nested);
    let wake = SLOT.with(|slot| {
        OwnerSignal::owner_wake(&signal, slot, move || {
            counted.set(counted.get() + 1);
        })
    });
    let weak = Arc::downgrade(&signal);
    signal.run_outside_turn(Arc::new(move || {
        let Some(signal) = weak.upgrade() else {
            return;
        };
        wake();
        // The modal loop's own turn.
        SLOT.with(|slot| {
            let _quit = signal.drive_in(slot);
        });
    }));
    SLOT.with(|slot| {
        assert!(!signal.drive_in(slot));
        signal.close_in(slot);
    });
    assert_eq!(
        nested.get(),
        1,
        "a turn nested in the work ran the owner's work"
    );
}

/// An unwoken owner-wake handle dropped on another thread retires its
/// owner-local closure on the owner thread, both when an idle turn is driven
/// and when the next wake is registered.
fn an_unwoken_owner_wake_dropped_off_thread_retires_on_the_owner() {
    struct DropRecorder(Arc<Mutex<Option<std::thread::ThreadId>>>);
    impl Drop for DropRecorder {
        fn drop(&mut self) {
            *self.0.lock() = Some(std::thread::current().id());
        }
    }

    let slot = OwnerTurnSlot::default();
    let signal = OwnerSignal::new(Arc::new(|| Ok(())));
    signal.start().expect("start");
    let owner_thread = std::thread::current().id();

    let first_drop = Arc::new(Mutex::new(None));
    let guard = DropRecorder(Arc::clone(&first_drop));
    let wake = OwnerSignal::owner_wake(&signal, &slot, move || {
        let _ = &guard;
    });
    std::thread::spawn(move || drop(wake))
        .join()
        .expect("worker");
    assert!(
        first_drop.lock().is_none(),
        "never dropped on the worker thread"
    );
    assert!(!signal.drive_in(&slot));
    assert_eq!(
        *first_drop.lock(),
        Some(owner_thread),
        "retired on the owner thread even with no queued owner work"
    );

    let second_drop = Arc::new(Mutex::new(None));
    let guard = DropRecorder(Arc::clone(&second_drop));
    let wake = OwnerSignal::owner_wake(&signal, &slot, move || {
        let _ = &guard;
    });
    std::thread::spawn(move || drop(wake))
        .join()
        .expect("worker");
    assert!(second_drop.lock().is_none());
    let _replacement = OwnerSignal::owner_wake(&signal, &slot, || {});
    assert_eq!(
        *second_drop.lock(),
        Some(owner_thread),
        "swept on the owner thread when the next wake registers"
    );
    signal.close_in(&slot);
}

/// The owner signal's contracts: an owner-local wake stays and drops on the
/// owner thread; a burst coalesces and a re-entrant wake gets a later turn; a
/// wake that lands while the loop reads gets a turn that reads again; a begun
/// turn dropped undriven posts the next one.
#[test]
fn the_owner_signal_honours_its_contracts() {
    crate::table_test::run_table(
        "owner signal",
        &[
            (
                "an owner wake runs and retires on the owner thread",
                an_owner_wake_runs_on_the_owner_and_retires_there_when_dropped_off_thread,
            ),
            (
                "an unwoken owner wake dropped off thread retires on the owner",
                an_unwoken_owner_wake_dropped_off_thread_retires_on_the_owner,
            ),
            (
                "worker burst and reentrant wake",
                worker_burst_coalesces_and_reentrant_wake_gets_a_later_finite_turn,
            ),
            (
                "a wake while the loop reads",
                a_wake_while_the_loop_reads_gets_a_turn_that_reads_again,
            ),
            ("an undriven turn", an_undriven_turn_posts_the_next_one),
            (
                "work outside the turn",
                work_outside_the_turn_runs_after_it_released_its_state,
            ),
        ],
    );
}
