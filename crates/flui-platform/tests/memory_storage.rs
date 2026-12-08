//! `MemoryStorage`'s holds against the code a caller's waker runs.

use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::pin;

use std::sync::{Arc, mpsc};
use std::task::{Context, RawWaker, RawWakerVTable, Waker};
use std::thread;
use std::time::Duration;

use flui_foundation::testing::{CountingWaker, panicking_waker};
use flui_platform::testing::MemoryStorage;
use flui_platform::{Storage, StorageName};

const NOTES: StorageName = StorageName::from_static("notes");
const LOG: StorageName = StorageName::from_static("log");

/// What a [`cloning_waker`] runs each time it is cloned.
struct CloneExecutor(Box<dyn Fn() + Send + Sync>);

/// A waker that runs `action` on every clone, as an executor's may: the one
/// behavior the safe `Wake` trait cannot customize. Each raw waker owns one
/// strong reference to its executor.
#[expect(
    unsafe_code,
    reason = "exercise an executor's clone through the public Future API"
)]
fn cloning_waker(action: impl Fn() + Send + Sync + 'static) -> Waker {
    unsafe fn clone(data: *const ()) -> RawWaker {
        // SAFETY: the raw waker this clones owns a live strong reference for
        // the whole call. The new reference is taken only after the action
        // returns, so a panicking action leaves no unowned reference.
        let executor = unsafe { &*data.cast::<CloneExecutor>() };
        (executor.0)();
        // SAFETY: `data` still points at the live `Arc<CloneExecutor>` the
        // input waker owns; the strong reference taken here is the clone's.
        unsafe { Arc::increment_strong_count(data.cast::<CloneExecutor>()) };
        RawWaker::new(data, &VTABLE)
    }
    unsafe fn release(data: *const ()) {
        // SAFETY: a consuming wake or a drop receives the one reference this
        // raw waker owns, exactly once.
        drop(unsafe { Arc::from_raw(data.cast::<CloneExecutor>()) });
    }
    unsafe fn wake_by_ref(_: *const ()) {}
    const VTABLE: RawWakerVTable = RawWakerVTable::new(clone, release, wake_by_ref, release);
    let data = Arc::into_raw(Arc::new(CloneExecutor(Box::new(action)))).cast();
    // SAFETY: `data` is an `Arc` allocation whose one strong reference passes
    // to the waker, and the vtable keeps that ownership as above.
    unsafe { Waker::from_raw(RawWaker::new(data, &VTABLE)) }
}

#[test]
fn a_held_copy_polled_with_a_waker_that_reads_the_storage_answers() {
    let storage = MemoryStorage::new();
    storage.put(&NOTES, "old");
    let (answered, answer) = mpsc::channel();
    // A waker that re-entered the storage under its lock would deadlock this
    // thread, so it runs apart and the test waits a bounded time.
    thread::spawn(move || {
        let reader = storage.clone();
        let waker = cloning_waker(move || {
            let _ = reader.contents(&NOTES);
        });
        let mut ctx = Context::from_waker(&waker);
        let held = storage.hold_copies();
        let mut copy = pin!(storage.copy_aside(&NOTES));
        let first = copy.as_mut().poll(&mut ctx).is_pending();
        drop(held);
        let second = copy.as_mut().poll(&mut ctx).is_ready();
        let _ = answered.send((first, second, storage.kept_aside(&NOTES)));
    });
    assert_eq!(
        answer.recv_timeout(Duration::from_secs(30)),
        Ok((true, true, vec![b"old".to_vec()])),
        "the held copy waits, then answers, without deadlocking"
    );
}

#[test]
fn a_panicking_waker_leaves_the_other_held_copies_woken() {
    let storage = MemoryStorage::new();
    storage.put(&NOTES, "old");
    let held = storage.hold_copies();
    let panics = panicking_waker("the first waiting copy's waker panics");
    let woken = CountingWaker::new().shared();
    let told = woken.waker();
    let mut first = pin!(storage.copy_aside(&NOTES));
    let mut second = pin!(storage.copy_aside(&NOTES));
    assert!(
        first
            .as_mut()
            .poll(&mut Context::from_waker(&panics))
            .is_pending()
    );
    assert!(
        second
            .as_mut()
            .poll(&mut Context::from_waker(&told))
            .is_pending()
    );

    let released = catch_unwind(AssertUnwindSafe(|| drop(held)));
    assert!(released.is_err(), "the waker's panic reaches the release");
    assert!(woken.was_woken(), "the second copy is woken all the same");
    assert!(
        second
            .as_mut()
            .poll(&mut Context::from_waker(&told))
            .is_ready()
    );
}

#[test]
fn competing_waker_panics_keep_the_first_and_wake_the_rest() {
    let storage = MemoryStorage::new();
    storage.put(&NOTES, "old");
    let held = storage.hold_copies();
    let first_waker = panicking_waker("the first waiting copy's waker panics");
    let second_waker = panicking_waker("the second waiting copy's waker panics");
    let woken = CountingWaker::new().shared();
    let third_waker = woken.waker();
    let mut first = pin!(storage.copy_aside(&NOTES));
    let mut second = pin!(storage.copy_aside(&NOTES));
    let mut third = pin!(storage.copy_aside(&NOTES));
    for (copy, waker) in [
        (first.as_mut(), &first_waker),
        (second.as_mut(), &second_waker),
        (third.as_mut(), &third_waker),
    ] {
        assert!(copy.poll(&mut Context::from_waker(waker)).is_pending());
    }

    let released = catch_unwind(AssertUnwindSafe(|| drop(held)));
    let payload = released.expect_err("the first waker's panic reaches the release");
    assert_eq!(
        payload.downcast_ref::<&str>(),
        Some(&"the first waiting copy's waker panics"),
        "the first failure is the one resumed"
    );
    assert!(woken.was_woken(), "the third copy is woken all the same");
}

/// Under a write hold a newer value of a name from the same handle replaces
/// the waiting one, whose future resolves to `Superseded`.
#[test]
fn a_held_write_is_superseded_by_a_newer_value_of_its_name() {
    use flui_platform::{StorageError, WriteMode};

    let storage = MemoryStorage::new();
    let hold = storage.hold_writes();
    let mut first = storage.publish(&NOTES, b"first".to_vec(), WriteMode::Replace);
    let mut second = storage.publish(&NOTES, b"second".to_vec(), WriteMode::Replace);
    let mut ctx = std::task::Context::from_waker(std::task::Waker::noop());
    assert!(matches!(
        first.as_mut().poll(&mut ctx),
        std::task::Poll::Ready(Err(StorageError::Superseded))
    ));
    drop(hold);
    assert!(second.as_mut().poll(&mut ctx).is_ready());
    assert_eq!(storage.contents(&NOTES).as_deref(), Some(&b"second"[..]));
}

/// A dropped write future is no longer counted as live, answered or not.
#[test]
fn a_dropped_write_is_no_longer_a_live_request() {
    use flui_platform::WriteMode;

    let storage = MemoryStorage::new();
    let hold = storage.hold_writes();
    let waiting = storage.publish(&NOTES, b"waiting".to_vec(), WriteMode::Replace);
    let mut answered = storage.publish(&LOG, b"answered".to_vec(), WriteMode::Replace);
    assert_eq!(storage.live_requests(), 2);
    drop(waiting);
    assert_eq!(
        storage.live_requests(),
        1,
        "an unanswered write is released"
    );
    drop(hold);
    let mut ctx = std::task::Context::from_waker(std::task::Waker::noop());
    assert!(answered.as_mut().poll(&mut ctx).is_ready());
    drop(answered);
    assert_eq!(storage.live_requests(), 0, "an answered write is released");
}
