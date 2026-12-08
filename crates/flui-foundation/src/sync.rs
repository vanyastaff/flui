//! The lock for state two threads share (ADR-0323 §5, ADR-0408).
//!
//! State only the owner thread touches lives in `Rc`, `Cell` and `RefCell`
//! (ADR-0323 §1). A lock belongs where two threads meet: the cross-thread half
//! of a waker (a ready queue, a frame latch), a host pool's queue, a handle's
//! shared state (ADR-0323 §2). [`CrossThreadLock`] is that lock, and
//! [`CrossThreadCondvar`] waits on it. Naming them at each such site states
//! that a second thread reaches the value, which a bare mutex does not.
//!
//! Both are `parking_lot`'s, re-wrapped with `#[repr(transparent)]`: the same
//! size and the same calls, each `#[inline]`. Neither poisons, so a panic
//! contained while the guard was held leaves the value usable by the next
//! caller (ADR-0408).

use std::fmt;
use std::ops::{Deref, DerefMut};
use std::time::{Duration, Instant};

/// A value two threads share, behind a lock that does not poison.
///
/// Use it only where a second thread reaches the value (ADR-0323 §2). State
/// the owner thread alone touches is `Cell` or `RefCell`, and a re-entry that
/// finds it busy gets a typed outcome, not a lock.
#[repr(transparent)]
#[derive(Default)]
pub struct CrossThreadLock<T: ?Sized>(parking_lot::Mutex<T>);

impl<T> CrossThreadLock<T> {
    /// A lock holding `value`.
    #[inline]
    pub const fn new(value: T) -> Self {
        Self(parking_lot::Mutex::new(value))
    }

    /// The value, with the lock consumed.
    #[inline]
    pub fn into_inner(self) -> T {
        self.0.into_inner()
    }
}

impl<T: ?Sized> CrossThreadLock<T> {
    /// Blocks until the lock is free, then holds it until the guard drops.
    #[inline]
    pub fn lock(&self) -> CrossThreadGuard<'_, T> {
        CrossThreadGuard(self.0.lock())
    }

    /// The guard when the lock is free now, `None` while another holder has
    /// it.
    ///
    /// Not a re-entrancy detector: owner-thread state that can be re-entered
    /// is a `RefCell` (ADR-0323 §1).
    #[inline]
    pub fn try_lock(&self) -> Option<CrossThreadGuard<'_, T>> {
        self.0.try_lock().map(CrossThreadGuard)
    }

    /// The value through `&mut self`, with no lock taken.
    #[inline]
    pub fn get_mut(&mut self) -> &mut T {
        self.0.get_mut()
    }
}

impl<T> From<T> for CrossThreadLock<T> {
    #[inline]
    fn from(value: T) -> Self {
        Self::new(value)
    }
}

impl<T: ?Sized + fmt::Debug> fmt::Debug for CrossThreadLock<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // `parking_lot`'s `Debug` reads through `try_lock` and prints
        // `<locked>` while a holder has it, so `{:?}` never blocks.
        fmt::Debug::fmt(&self.0, f)
    }
}

/// The held lock of a [`CrossThreadLock`]; dropping it releases the lock.
#[repr(transparent)]
#[must_use = "the lock is released when the guard drops"]
pub struct CrossThreadGuard<'a, T: ?Sized>(parking_lot::MutexGuard<'a, T>);

impl<'a, T: ?Sized> CrossThreadGuard<'a, T> {
    /// A guard over part of the value, such as one field, that keeps the
    /// lock held.
    #[inline]
    pub fn map<U: ?Sized>(
        guard: Self,
        part: impl FnOnce(&mut T) -> &mut U,
    ) -> MappedCrossThreadGuard<'a, U> {
        MappedCrossThreadGuard(parking_lot::MutexGuard::map(guard.0, part))
    }
}

impl<T: ?Sized> Deref for CrossThreadGuard<'_, T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: ?Sized> DerefMut for CrossThreadGuard<'_, T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

impl<T: ?Sized + fmt::Debug> fmt::Debug for CrossThreadGuard<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

/// A [`CrossThreadGuard`] narrowed to part of the value by
/// [`CrossThreadGuard::map`]. It cannot wait on a condvar.
#[repr(transparent)]
#[must_use = "the lock is released when the guard drops"]
pub struct MappedCrossThreadGuard<'a, T: ?Sized>(parking_lot::MappedMutexGuard<'a, T>);

impl<T: ?Sized> Deref for MappedCrossThreadGuard<'_, T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: ?Sized> DerefMut for MappedCrossThreadGuard<'_, T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

impl<T: ?Sized + fmt::Debug> fmt::Debug for MappedCrossThreadGuard<'_, T> {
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
    /// A notification, or a spurious wake-up, ended it before its time.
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

/// Waits for another thread to change the value of a [`CrossThreadLock`].
///
/// As with any condvar, a wait can end without a notification: the waiter
/// checks the state again under the guard.
#[derive(Default)]
#[repr(transparent)]
pub struct CrossThreadCondvar(parking_lot::Condvar);

impl CrossThreadCondvar {
    /// A condvar no thread waits on.
    #[inline]
    pub const fn new() -> Self {
        Self(parking_lot::Condvar::new())
    }

    /// Releases `guard`'s lock, blocks until notified, then holds the lock
    /// again.
    #[inline]
    pub fn wait<T: ?Sized>(&self, guard: &mut CrossThreadGuard<'_, T>) {
        self.0.wait(&mut guard.0);
    }

    /// [`wait`](Self::wait), ending at `deadline` at the latest.
    #[inline]
    pub fn wait_until<T: ?Sized>(
        &self,
        guard: &mut CrossThreadGuard<'_, T>,
        deadline: Instant,
    ) -> WaitEnd {
        WaitEnd::of(self.0.wait_until(&mut guard.0, deadline))
    }

    /// [`wait`](Self::wait), ending after `timeout` at the latest.
    #[inline]
    pub fn wait_for<T: ?Sized>(
        &self,
        guard: &mut CrossThreadGuard<'_, T>,
        timeout: Duration,
    ) -> WaitEnd {
        WaitEnd::of(self.0.wait_for(&mut guard.0, timeout))
    }

    /// Wakes one waiting thread; whether one was waiting.
    #[inline]
    pub fn notify_one(&self) -> bool {
        self.0.notify_one()
    }

    /// Wakes every waiting thread; how many were waiting.
    #[inline]
    pub fn notify_all(&self) -> usize {
        self.0.notify_all()
    }
}

impl fmt::Debug for CrossThreadCondvar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CrossThreadCondvar")
    }
}

// The wrappers add nothing to `parking_lot`'s layout.
const _: () = {
    use std::mem::size_of;
    assert!(size_of::<CrossThreadLock<u64>>() == size_of::<parking_lot::Mutex<u64>>());
    assert!(size_of::<CrossThreadLock<[u8; 3]>>() == size_of::<parking_lot::Mutex<[u8; 3]>>());
    assert!(
        size_of::<CrossThreadGuard<'static, u64>>()
            == size_of::<parking_lot::MutexGuard<'static, u64>>()
    );
    assert!(size_of::<CrossThreadCondvar>() == size_of::<parking_lot::Condvar>());
};
