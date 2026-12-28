//! Monotonic time source — a foundational primitive for deadline- and
//! frame-driven subsystems.
//!
//! Production reads the OS clock ([`SystemClock`] = `Instant::now()`); a headless
//! frame driver swaps in a [`ManualClock`] it advances explicitly, so a deadline
//! (e.g. a gesture long-press timeout, or an animation tick) elapses
//! deterministically with no wall-clock sleep. A subsystem owns the clock and its
//! time-dependent code reads `now()`, so the production and headless paths run the
//! *same* code — only the injected time source differs.
//!
//! Lives in `flui-foundation` (not a single consumer crate) because more than one
//! layer needs it: the gesture arena (`flui-interaction`) injects it for deadline
//! resolution, and the headless binding (`flui-testing`) advances it to drive
//! frames — and the scheduler/animation layers can read it without reaching
//! sideways across the crate graph.

use parking_lot::{Mutex, MutexGuard};
use std::fmt;
use std::sync::{Arc, LazyLock};
// `std::time::{Duration, Instant}` on native targets; on wasm32 an
// `Instant` backed by `performance.now()` — the std one panics there,
// and this clock is what the gesture arena reads on every pointer event.
use web_time::{Duration, Instant};

/// A monotonic time source — the single authority a deadline- or frame-driven
/// subsystem reads `now()` from.
///
/// The default ([`SystemClock`]) is the OS clock; a headless frame driver uses
/// [`ManualClock`] to advance a virtual timeline deterministically. Injected once
/// at construction (mirroring how an `AnimationController` holds its `UpdateScheduler`),
/// so per-call signatures stay unchanged.
pub trait MonotonicClock: fmt::Debug {
    /// The current instant on this clock's timeline. Must be non-decreasing
    /// across calls.
    fn now(&self) -> Instant;

    /// The instant this timeline counts input event times from (ADR-0207 §2).
    ///
    /// An `EventTime` of `n` nanoseconds names `epoch() + n`. The OS clock
    /// uses the process's [`event_epoch`], which every native backend stamps
    /// events against; a virtual clock uses its own start, so headless event
    /// times count from the moment its timeline began.
    fn epoch(&self) -> Instant {
        event_epoch()
    }
}

/// The process's event epoch: the instant native input timestamps count from.
///
/// Read once and fixed for the life of the process, so two events stamped by
/// different backends or windows compare directly.
#[must_use]
pub fn event_epoch() -> Instant {
    *EVENT_EPOCH
}

static EVENT_EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);

/// The real OS clock — `Instant::now()`. The default; production is unchanged.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl MonotonicClock for SystemClock {
    #[inline]
    fn now(&self) -> Instant {
        Instant::now()
    }
}

/// A virtual clock advanced explicitly by a frame driver.
///
/// `now()` is `base + elapsed`; [`advance`](Self::advance) moves the timeline
/// forward. Clones share the same timeline (the elapsed counter is `Arc`-backed),
/// so a driver holding one handle and a subsystem holding another observe a single
/// clock. `now()` returns a real [`Instant`] on the virtual timeline, so types
/// that already store an `Instant` (e.g. a recognizer's captured down-time) need
/// no change — only their source does.
#[derive(Debug, Clone)]
pub struct ManualClock {
    base: Instant,
    elapsed: Arc<Mutex<Duration>>,
}

impl ManualClock {
    /// A virtual clock starting at the construction instant with zero elapsed.
    #[must_use]
    pub fn new() -> Self {
        Self {
            base: Instant::now(),
            elapsed: Arc::new(Mutex::new(Duration::ZERO)),
        }
    }

    /// A virtual clock whose timeline begins at `start`, with zero elapsed: the clock of a host
    /// whose application says what time it is, which may be a moment long past or one still to
    /// come.
    #[must_use]
    pub fn starting_at(start: Instant) -> Self {
        Self {
            base: start,
            elapsed: Arc::new(Mutex::new(Duration::ZERO)),
        }
    }

    fn elapsed_guard(&self) -> MutexGuard<'_, Duration> {
        // A `Duration` is always valid, including when an earlier addition
        // panicked before assigning a new one.
        self.elapsed.lock()
    }

    /// Move the virtual timeline forward by `dt`.
    ///
    /// # Panics
    ///
    /// Panics if the elapsed time overflows [`Duration`]. A later
    /// [`now`](MonotonicClock::now) also panics once the epoch plus the
    /// elapsed time overflows [`Instant`].
    pub fn advance(&self, dt: Duration) {
        *self.elapsed_guard() += dt;
    }

    /// The elapsed virtual time since construction.
    #[must_use]
    pub fn elapsed(&self) -> Duration {
        *self.elapsed_guard()
    }
}

impl Default for ManualClock {
    fn default() -> Self {
        Self::new()
    }
}

impl MonotonicClock for ManualClock {
    #[inline]
    fn now(&self) -> Instant {
        self.base + *self.elapsed_guard()
    }

    fn epoch(&self) -> Instant {
        self.base
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_clock_advances_deterministically() {
        let clock = ManualClock::new();
        let t0 = clock.now();
        clock.advance(Duration::from_millis(500));
        let t1 = clock.now();
        assert_eq!(t1.duration_since(t0), Duration::from_millis(500));
        // Clones share the timeline.
        let other = clock.clone();
        clock.advance(Duration::from_millis(100));
        assert_eq!(other.elapsed(), Duration::from_millis(600));
    }
}
