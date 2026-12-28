//! The lock for state two threads share (ADR-0323 §5, ADR-0408).
//!
//! State only the owner thread touches lives in `Rc`, `Cell` and `RefCell`
//! (ADR-0323 §1). A lock belongs where two threads meet: the cross-thread half
//! of a waker (a ready queue, a frame latch), a host pool's queue, a handle's
//! shared state (ADR-0323 §2). [`CrossThreadMutex`] is that lock, and
//! [`CrossThreadCondvar`] waits on it. Naming them at each such site states
//! that a second thread reaches the value, which a bare mutex does not.
//! [`CrossThreadReentrantMutex`] is the same lock for a holder whose own
//! thread may lock it again.
//!
//! Each is `parking_lot`'s, re-wrapped with `#[repr(transparent)]`: the same
//! size and the same calls, each `#[inline]`. None poisons, so a panic
//! contained while the guard was held leaves the value usable by the next
//! caller (ADR-0408).

pub mod atomic;
pub mod thread;
#[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
pub(crate) mod turns;
#[cfg(not(all(feature = "testing", not(target_arch = "wasm32"))))]
#[path = "sync/no_turns.rs"]
mod turns;

use std::fmt;
use std::ops::{Deref, DerefMut};
use std::time::{Duration, Instant};

/// Says that what comes next meets another thread through something that is
/// not of this module: a send on a channel, a read of a `OnceLock`.
///
/// It does nothing, except in a run of `testing::schedules`, where another
/// thread may go on here.
#[inline]
pub fn crossing() {
    turns::step();
}

/// Whether the caller runs in `testing::schedules`, where no time passes: a
/// wait that follows the clock by itself asks, and waits for its notification
/// alone there. Always `false` without the `testing` feature.
#[inline]
#[must_use]
pub fn is_explored() -> bool {
    turns::is_explored()
}

/// Says that the thread looks again, in a loop, at what another thread has to
/// change first; the processor is told so, as by `std::hint::spin_loop`.
#[inline]
pub fn spin() {
    turns::spin();
    std::hint::spin_loop();
}

/// A value two threads share, behind a lock that does not poison.
///
/// Use it only where a second thread reaches the value (ADR-0323 §2). State
/// the owner thread alone touches is `Cell` or `RefCell`, and a re-entry that
/// finds it busy gets a typed outcome, not a lock.
///
/// `T: Send` is the least a crossing needs, so a value that can never leave
/// its thread does not compile here:
///
/// `tests/ui/cross_thread_mutex_needs_send.rs` pins the diagnostic (`tests/compiler_guards.rs`).
#[repr(transparent)]
pub struct CrossThreadMutex<T: ?Sized + Send>(parking_lot::Mutex<T>);

impl<T: Send> CrossThreadMutex<T> {
    /// A lock holding `value`.
    #[inline]
    pub const fn new(value: T) -> Self {
        Self(parking_lot::Mutex::new(value))
    }
}

impl<T: ?Sized + Send> CrossThreadMutex<T> {
    /// Blocks until the lock is free, then holds it until the guard drops.
    #[inline]
    pub fn lock(&self) -> CrossThreadMutexGuard<'_, T> {
        if let Some(guard) = turns::take(|| self.0.try_lock()) {
            return CrossThreadMutexGuard(guard);
        }
        CrossThreadMutexGuard(self.0.lock())
    }

    /// The guard when the lock is free now, `None` while another holder has
    /// it.
    ///
    /// Not a re-entrancy detector: owner-thread state that can be re-entered
    /// is a `RefCell` (ADR-0323 §1).
    #[inline]
    pub fn try_lock(&self) -> Option<CrossThreadMutexGuard<'_, T>> {
        turns::step();
        self.0.try_lock().map(CrossThreadMutexGuard)
    }

    /// The value, through the exclusive borrow that proves no other holder
    /// exists, so no lock is taken.
    #[inline]
    pub fn get_mut(&mut self) -> &mut T {
        self.0.get_mut()
    }
}

impl<T: Default + Send> Default for CrossThreadMutex<T> {
    #[inline]
    fn default() -> Self {
        Self::new(T::default())
    }
}
impl<T: ?Sized + Send + fmt::Debug> fmt::Debug for CrossThreadMutex<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Read through `try_lock`, so `{:?}` never blocks: a held lock prints
        // `<locked>`. `T`'s `Debug` runs under the guard and must not lock
        // this mutex.
        let mut out = f.debug_struct("CrossThreadMutex");
        match self.0.try_lock() {
            Some(value) => out.field("data", &&*value),
            None => out.field("data", &format_args!("<locked>")),
        };
        out.finish()
    }
}

/// The held lock of a [`CrossThreadMutex`]; dropping it releases the lock.
#[repr(transparent)]
#[must_use = "the lock is released when the guard drops"]
pub struct CrossThreadMutexGuard<'a, T: ?Sized>(parking_lot::MutexGuard<'a, T>);

impl<'a, T: ?Sized> CrossThreadMutexGuard<'a, T> {
    /// A guard over part of the value, such as one field, that keeps the
    /// lock held.
    #[inline]
    pub fn map<U: ?Sized>(
        guard: Self,
        part: impl FnOnce(&mut T) -> &mut U,
    ) -> MappedCrossThreadMutexGuard<'a, U> {
        MappedCrossThreadMutexGuard(parking_lot::MutexGuard::map(guard.0, part))
    }
}

impl<T: ?Sized> Deref for CrossThreadMutexGuard<'_, T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: ?Sized> DerefMut for CrossThreadMutexGuard<'_, T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

impl<T: ?Sized + fmt::Debug> fmt::Debug for CrossThreadMutexGuard<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

/// A [`CrossThreadMutexGuard`] narrowed to part of the value by
/// [`CrossThreadMutexGuard::map`]. It cannot wait on a condvar.
#[repr(transparent)]
#[must_use = "the lock is released when the guard drops"]
pub struct MappedCrossThreadMutexGuard<'a, T: ?Sized>(parking_lot::MappedMutexGuard<'a, T>);

impl<T: ?Sized> Deref for MappedCrossThreadMutexGuard<'_, T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: ?Sized> DerefMut for MappedCrossThreadMutexGuard<'_, T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

impl<T: ?Sized + fmt::Debug> fmt::Debug for MappedCrossThreadMutexGuard<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

/// A value two threads share whose holder may lock it again on its own
/// thread, as when the code it calls under the guard calls back in.
///
/// A second thread blocks until the first releases every guard it holds. The
/// guard gives `&T` only, since two guards of one thread may live at once:
/// mutation goes through a `Cell` or `RefCell` inside, whose borrow states
/// what a re-entered call finds.
///
/// `T: Send`, as for [`CrossThreadMutex`]:
///
/// `tests/ui/cross_thread_reentrant_mutex_needs_send.rs` pins the diagnostic (`tests/compiler_guards.rs`).
#[repr(transparent)]
pub struct CrossThreadReentrantMutex<T: ?Sized + Send>(parking_lot::ReentrantMutex<T>);

impl<T: Send> CrossThreadReentrantMutex<T> {
    /// A lock holding `value`.
    #[inline]
    pub const fn new(value: T) -> Self {
        Self(parking_lot::ReentrantMutex::new(value))
    }
}

impl<T: ?Sized + Send> CrossThreadReentrantMutex<T> {
    /// Blocks until no other thread holds the lock, then holds it until the
    /// guard drops. The thread that already holds it gets a second guard at
    /// once.
    #[inline]
    pub fn lock(&self) -> CrossThreadReentrantMutexGuard<'_, T> {
        if let Some(guard) = turns::take(|| self.0.try_lock()) {
            return CrossThreadReentrantMutexGuard(guard);
        }
        CrossThreadReentrantMutexGuard(self.0.lock())
    }
}

impl<T: ?Sized + Send + fmt::Debug> fmt::Debug for CrossThreadReentrantMutex<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Read through `try_lock`, so `{:?}` never blocks: a lock another
        // thread holds prints `<locked>`; the holder's own thread reads it.
        let mut out = f.debug_struct("CrossThreadReentrantMutex");
        match self.0.try_lock() {
            Some(value) => out.field("data", &&*value),
            None => out.field("data", &format_args!("<locked>")),
        };
        out.finish()
    }
}

/// A held lock of a [`CrossThreadReentrantMutex`]; the lock is free to other
/// threads once every guard of its holder has dropped.
#[repr(transparent)]
#[must_use = "the lock is released when the guard drops"]
pub struct CrossThreadReentrantMutexGuard<'a, T: ?Sized>(parking_lot::ReentrantMutexGuard<'a, T>);

impl<T: ?Sized> Deref for CrossThreadReentrantMutexGuard<'_, T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: ?Sized + fmt::Debug> fmt::Debug for CrossThreadReentrantMutexGuard<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

/// How a timed wait on a [`CrossThreadCondvar`] ended.
#[expect(
    clippy::exhaustive_enums,
    reason = "a timed wait ends by a notification or by its time; there is no third end"
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use = "a wait can end without a notification: check the state the condvar guards"]
pub enum WaitEnd {
    /// A notification, or a spurious wake-up, ended it before its time; for
    /// [`CrossThreadCondvar::wait_while_until`], the condition no longer holds.
    Woken,
    /// Its deadline or timeout passed.
    TimedOut,
}

impl WaitEnd {
    #[inline]
    fn of(result: parking_lot::WaitTimeoutResult) -> Self {
        if result.timed_out() {
            Self::TimedOut
        } else {
            Self::Woken
        }
    }
}

/// Waits for another thread to change the value of a [`CrossThreadMutex`].
///
/// As with any condvar, a wait can end without a notification: the waiter
/// checks the state again under the guard.
#[repr(transparent)]
#[derive(Default)]
pub struct CrossThreadCondvar(parking_lot::Condvar);

impl CrossThreadCondvar {
    /// A condvar no thread waits on.
    #[inline]
    pub const fn new() -> Self {
        Self(parking_lot::Condvar::new())
    }

    /// What an explored run knows the condvar by.
    #[inline]
    fn place(&self) -> usize {
        std::ptr::from_ref(self).addr()
    }

    /// A wait in an explored run (`testing::schedules`): the notification alone
    /// ends it, unless its time `is_past` already. Time does not pass there, so
    /// a wake-up only a timeout made up for shows as a run that cannot go on.
    fn explored_wait<T: ?Sized>(
        &self,
        guard: &mut CrossThreadMutexGuard<'_, T>,
        is_past: bool,
    ) -> WaitEnd {
        // A notification may come between the caller's check and the release.
        turns::step();
        if is_past {
            return WaitEnd::TimedOut;
        }
        let lock = parking_lot::MutexGuard::mutex(&guard.0);
        parking_lot::MutexGuard::unlocked(&mut guard.0, || {
            turns::wait(self.place(), || !lock.is_locked());
        });
        WaitEnd::Woken
    }

    /// Releases `guard`'s lock and blocks until notified, then holds the lock
    /// again. A wake-up can be spurious: the caller checks its condition again.
    #[inline]
    pub fn wait<T: ?Sized>(&self, guard: &mut CrossThreadMutexGuard<'_, T>) {
        if turns::is_explored() {
            let _woken = self.explored_wait(guard, false);
            return;
        }
        self.0.wait(&mut guard.0);
    }

    /// Releases `guard`'s lock and blocks until notified or for `timeout`,
    /// whichever comes first, then holds the lock again. A timeout past what
    /// the clock can name waits for the notification alone.
    #[inline]
    pub fn wait_for<T: ?Sized>(
        &self,
        guard: &mut CrossThreadMutexGuard<'_, T>,
        timeout: Duration,
    ) -> WaitEnd {
        if turns::is_explored() {
            return self.explored_wait(guard, timeout.is_zero());
        }
        WaitEnd::of(self.0.wait_for(&mut guard.0, timeout))
    }

    /// Releases `guard`'s lock and blocks until notified or until
    /// `deadline`, whichever comes first, then holds the lock again.
    #[inline]
    pub fn wait_until<T: ?Sized>(
        &self,
        guard: &mut CrossThreadMutexGuard<'_, T>,
        deadline: Instant,
    ) -> WaitEnd {
        if turns::is_explored() {
            return self.explored_wait(guard, deadline <= Instant::now());
        }
        WaitEnd::of(self.0.wait_until(&mut guard.0, deadline))
    }

    /// Releases `guard`'s lock and blocks while `blocked` holds of the value,
    /// checking it again under the lock after each wake-up, until `deadline`.
    /// `TimedOut` only when `blocked` still holds once the deadline passed: a
    /// value that changed just as the time ran out ends the wait `Woken`, so
    /// after a timeout `blocked` runs once more.
    #[inline]
    pub fn wait_while_until<T: ?Sized>(
        &self,
        guard: &mut CrossThreadMutexGuard<'_, T>,
        mut blocked: impl FnMut(&mut T) -> bool,
        deadline: Instant,
    ) -> WaitEnd {
        if turns::is_explored() {
            while blocked(&mut guard.0) {
                if self.wait_until(guard, deadline) == WaitEnd::TimedOut {
                    return if blocked(&mut guard.0) {
                        WaitEnd::TimedOut
                    } else {
                        WaitEnd::Woken
                    };
                }
            }
            return WaitEnd::Woken;
        }
        let end = self
            .0
            .wait_while_until(&mut guard.0, &mut blocked, deadline);
        if end.timed_out() && blocked(&mut guard.0) {
            WaitEnd::TimedOut
        } else {
            WaitEnd::Woken
        }
    }

    /// Wakes every waiting thread; how many were waiting.
    #[inline]
    pub fn notify_all(&self) -> usize {
        turns::notify(self.place()).unwrap_or_else(|| self.0.notify_all())
    }
}

impl fmt::Debug for CrossThreadCondvar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CrossThreadCondvar")
    }
}

// `repr(transparent)` gives each wrapper `parking_lot`'s layout; these state it
// where a reader of the zero-cost claim looks.
const _: () = {
    use std::mem::size_of;
    assert!(size_of::<CrossThreadMutex<u64>>() == size_of::<parking_lot::Mutex<u64>>());
    assert!(size_of::<CrossThreadMutex<[u8; 3]>>() == size_of::<parking_lot::Mutex<[u8; 3]>>());
    assert!(
        size_of::<CrossThreadMutexGuard<'static, u64>>()
            == size_of::<parking_lot::MutexGuard<'static, u64>>()
    );
    assert!(
        size_of::<MappedCrossThreadMutexGuard<'static, u64>>()
            == size_of::<parking_lot::MappedMutexGuard<'static, u64>>()
    );
    assert!(size_of::<CrossThreadCondvar>() == size_of::<parking_lot::Condvar>());
    assert!(
        size_of::<CrossThreadReentrantMutex<u64>>()
            == size_of::<parking_lot::ReentrantMutex<u64>>()
    );
    assert!(
        size_of::<CrossThreadReentrantMutexGuard<'static, u64>>()
            == size_of::<parking_lot::ReentrantMutexGuard<'static, u64>>()
    );
};
