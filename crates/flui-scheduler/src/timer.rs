//! [`TimerHandle`] and [`Sleep`]: deadlines on the UI runtime's clock.
//!
//! A UI runtime's deadlines live beside its owner-local tasks, in the store
//! its [`OwnerFrame`](crate::OwnerFrame) owns, and read the clock its
//! scheduler reads: the platform clock in production, the testing kit's
//! virtual clock in a test. A widget reaches them through its
//! [`AsyncDriver`](crate::AsyncDriver) ([`AsyncDriver::timer`](crate::AsyncDriver::timer)).
//!
//! # Firing
//!
//! A [`Sleep`] registers its deadline and waker when it is polled before the
//! deadline. Every owner turn that polls tasks first fires the deadlines
//! already due, one at a time: the entry is removed and the borrow released
//! before its waker is woken, so a waker that panics loses no later entry.
//! The earliest armed deadline is the UI runtime's
//! [`next_deadline`](crate::OwnerFrame::next_deadline), which the host's
//! wait honours.
//!
//! # Teardown
//!
//! The store goes with the owner frame. Its wakers are dropped, never woken:
//! the tasks they would wake go with the same owner. A [`Sleep`] polled after
//! that stays pending and keeps no waker; dropping it does nothing.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::rc::{Rc, Weak};
use std::task::{Context, Poll, Waker};

use flui_foundation::MonotonicClock as _;
use web_time::{Duration, Instant};

use crate::frame_clock::ClockSource;

/// One armed deadline: its instant, then the [`Sleep`] it belongs to.
type DeadlineKey = (Instant, u64);

/// The deadlines of one UI runtime.
#[derive(Default)]
pub(crate) struct Deadlines {
    /// The clock the deadlines are read against: the scheduler's.
    clock: RefCell<ClockSource>,
    /// Each polled, pending [`Sleep`]'s waker, earliest first.
    armed: RefCell<BTreeMap<DeadlineKey, Waker>>,
    /// Set when the owner retires: nothing is armed after it.
    closed: Cell<bool>,
    /// The id the next [`Sleep`] gets.
    next_id: Cell<u64>,
    /// Reusable scratch buffer for `fire_due` so steady-state timer firing allocates nothing.
    spare: RefCell<Vec<DeadlineKey>>,
}

impl Deadlines {
    /// Read time from `clock` from now on.
    pub(crate) fn set_clock(&self, clock: ClockSource) {
        *self.clock.borrow_mut() = clock;
    }

    /// The earliest armed deadline, if any.
    pub(crate) fn next_deadline(&self) -> Option<Instant> {
        self.armed
            .borrow()
            .keys()
            .next()
            .map(|(deadline, _)| *deadline)
    }

    /// Wake every deadline armed at entry that is due by the clock's now,
    /// earliest first, removing each before it is woken; deadlines armed
    /// re-entrantly inside a waker wait for the next turn. Returns how many
    /// were woken.
    pub(crate) fn fire_due(&self) -> usize {
        let now = self.clock.borrow().now();
        let mut due_keys = {
            let armed = self.armed.borrow();
            if armed
                .first_key_value()
                .is_none_or(|((deadline, _), _)| *deadline > now)
            {
                return 0;
            }
            let mut keys = std::mem::take(&mut *self.spare.borrow_mut());
            keys.clear();
            keys.extend(
                armed
                    .keys()
                    .take_while(|(deadline, _)| *deadline <= now)
                    .copied(),
            );
            keys
        };
        let mut fired = 0;
        let mut first = flui_foundation::panic::FirstPanic::new();
        for key in due_keys.drain(..) {
            let Some(waker) = self.armed.borrow_mut().remove(&key) else {
                continue;
            };
            fired += 1;
            first.contain(move || waker.wake());
        }
        *self.spare.borrow_mut() = due_keys;
        first.resume();
        fired
    }

    /// Close the deadlines as the owner retires: hand back every armed
    /// waker, unwoken, for the retirement to drop, and arm nothing again.
    pub(crate) fn close(&self) -> Vec<Waker> {
        self.closed.set(true);
        std::mem::take(&mut *self.armed.borrow_mut())
            .into_values()
            .collect()
    }

    fn mint_id(&self) -> u64 {
        let id = self.next_id.get();
        self.next_id.set(
            id.checked_add(1)
                .expect("BUG: a UI runtime made 2^64 sleeps"),
        );
        id
    }
}

/// A widget's handle to its UI runtime's deadlines: [`Sleep`] futures that
/// resolve on the UI runtime's clock.
///
/// Owner-local (`!Send`) and weak: it keeps nothing alive past the UI
/// runtime. Cheap to clone.
#[derive(Clone)]
pub struct TimerHandle {
    deadlines: Weak<Deadlines>,
    clock: ClockSource,
}

impl fmt::Debug for TimerHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TimerHandle").finish_non_exhaustive()
    }
}

impl TimerHandle {
    pub(crate) fn new(deadlines: &Rc<Deadlines>) -> Self {
        let clock = deadlines.clock.borrow().clone();
        Self {
            deadlines: Rc::downgrade(deadlines),
            clock,
        }
    }

    /// The UI runtime's clock reading now.
    #[must_use]
    pub fn now(&self) -> Instant {
        self.clock.now()
    }

    /// The UI runtime's clock itself: its epoch is the one input event times
    /// and the times of a scene's motion tracks count from (ADR-0207 §2,
    /// ADR-0439 §1), so a widget that starts a track reads its start here.
    #[must_use]
    pub fn clock(&self) -> &ClockSource {
        &self.clock
    }

    /// A future that resolves once `duration` has passed on the UI runtime's
    /// clock, counted from now.
    pub fn sleep(&self, duration: Duration) -> Sleep {
        self.sleep_until_or_never(self.now().checked_add(duration))
    }

    /// A future that resolves at `deadline` on the UI runtime's clock; at
    /// once when `deadline` has passed.
    pub fn sleep_until(&self, deadline: Instant) -> Sleep {
        self.sleep_until_or_never(Some(deadline))
    }

    /// `None` is a deadline past what the clock can represent.
    fn sleep_until_or_never(&self, deadline: Option<Instant>) -> Sleep {
        let id = self.deadlines.upgrade().map_or(0, |store| store.mint_id());
        Sleep {
            deadlines: Weak::clone(&self.deadlines),
            clock: self.clock.clone(),
            key: deadline.map(|deadline| (deadline, id)),
        }
    }
}

/// Resolves at a deadline on the UI runtime's clock; see
/// [`TimerHandle::sleep`].
///
/// Polled only on the owner thread. Dropping it disarms its deadline. Once
/// the UI runtime is gone it never resolves and keeps no waker.
#[must_use = "a future does nothing unless polled"]
pub struct Sleep {
    deadlines: Weak<Deadlines>,
    clock: ClockSource,
    /// `None` for a deadline the clock never reaches.
    key: Option<DeadlineKey>,
}

impl fmt::Debug for Sleep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sleep")
            .field("deadline", &self.key.map(|(deadline, _)| deadline))
            .finish_non_exhaustive()
    }
}

impl Future for Sleep {
    type Output = ();

    fn poll(self: Pin<&mut Self>, ctx: &mut Context<'_>) -> Poll<()> {
        let Some(store) = self.deadlines.upgrade() else {
            return Poll::Pending;
        };
        let (Some(key), false) = (self.key, store.closed.get()) else {
            return Poll::Pending;
        };
        // A waker's clone and drop are foreign code: they run with no borrow
        // of the store held, and may themselves read or change it.
        if self.clock.now() >= key.0 {
            let removed = store.armed.borrow_mut().remove(&key);
            drop(removed);
            return Poll::Ready(());
        }
        let known = store
            .armed
            .borrow()
            .get(&key)
            .is_some_and(|known| known.will_wake(ctx.waker()));
        if known {
            return Poll::Pending;
        }
        let waker = ctx.waker().clone();
        // The clone may have retired the owner: nothing is armed after that.
        let released = if store.closed.get() {
            Some(waker)
        } else {
            store.armed.borrow_mut().insert(key, waker)
        };
        drop(released);
        Poll::Pending
    }
}

impl Drop for Sleep {
    fn drop(&mut self) {
        if let (Some(store), Some(key)) = (self.deadlines.upgrade(), self.key) {
            let removed = store.armed.borrow_mut().remove(&key);
            // A waker's drop is foreign code: no borrow is held.
            drop(removed);
        }
    }
}

#[cfg(test)]
mod fire_due_tests {
    use super::*;
    use flui_foundation::ManualClock;
    use std::sync::Arc;

    #[test]
    fn fire_due_contains_panicking_waker_and_still_wakes_remaining_due_timers() {
        let manual = ManualClock::new();
        let deadlines = Rc::new(Deadlines::default());
        deadlines.set_clock(ClockSource::Manual(manual.clone()));
        let handle = TimerHandle::new(&deadlines);

        let mut first_sleep = std::pin::pin!(handle.sleep(Duration::from_millis(10)));
        let mut second_sleep = std::pin::pin!(handle.sleep(Duration::from_millis(10)));

        let panic_waker = flui_foundation::testing::CountingWaker::calling(|| {
            panic!("first timer waker panicked");
        })
        .shared()
        .waker();
        let second_woke = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let second_woke_cb = Arc::clone(&second_woke);
        let second_waker = flui_foundation::testing::CountingWaker::calling(move || {
            second_woke_cb.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        })
        .shared()
        .waker();

        assert_eq!(
            first_sleep
                .as_mut()
                .poll(&mut Context::from_waker(&panic_waker)),
            Poll::Pending
        );
        assert_eq!(
            second_sleep
                .as_mut()
                .poll(&mut Context::from_waker(&second_waker)),
            Poll::Pending
        );

        manual.advance(Duration::from_millis(10));
        let caught =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| deadlines.fire_due()));
        assert!(caught.is_err(), "the first waker's panic must still resume");
        assert_eq!(
            second_woke.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "a panicking due timer waker must not starve remaining due timers on the same tick"
        );

        // Also guard against single-turn livelock if a waker inserts a due key re-entrantly.
        thread_local! {
            static REENTRY_STORE: std::cell::RefCell<Option<Rc<Deadlines>>> = const { std::cell::RefCell::new(None) };
        }
        REENTRY_STORE.with(|slot| *slot.borrow_mut() = Some(Rc::clone(&deadlines)));
        let reentries = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let reentries_for_cb = Arc::clone(&reentries);
        let due_now = manual.now();
        let reentrant_waker = flui_foundation::testing::CountingWaker::calling(move || {
            let count = reentries_for_cb.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            if count < 10 {
                REENTRY_STORE.with(|slot| {
                    if let Some(store) = slot.borrow().as_ref() {
                        let id = store.mint_id();
                        let inner = flui_foundation::testing::CountingWaker::new()
                            .shared()
                            .waker();
                        store.armed.borrow_mut().insert((due_now, id), inner);
                    }
                });
            }
        })
        .shared()
        .waker();
        let seed_id = deadlines.mint_id();
        deadlines
            .armed
            .borrow_mut()
            .insert((due_now, seed_id), reentrant_waker);
        let fired_once = deadlines.fire_due();
        REENTRY_STORE.with(|slot| *slot.borrow_mut() = None);
        assert_eq!(
            fired_once, 1,
            "fire_due must fire only deadlines armed before the turn started"
        );
    }
}
