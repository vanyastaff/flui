//! How a raster thread shows that it is alive inside a turn.
//!
//! An owner that waits for the thread (ADR-0305 §9) sees no turn end while the
//! thread draws a first frame on Direct3D 12, which takes seconds until its
//! pipelines are built, and none while a driver hangs. Only the second of them is
//! lost. So a thread beats each time a call that may take long returned, and the
//! owner's deadline counts from the last beat.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use flui_foundation::sync::CrossThreadMutex;
use web_time::{Duration, Instant};

thread_local! {
    /// The pulse this thread beats; `None` on a thread nobody waits for.
    static OWN: RefCell<Option<Arc<Pulse>>> = const { RefCell::new(None) };
}

/// When a thread last showed that it is alive.
#[derive(Debug)]
pub(crate) struct Pulse {
    started: Instant,
    /// Nanoseconds from `started` to the last beat.
    last: AtomicU64,
    /// The pulse of the thread this one stands still for. That one's beats are
    /// signs of life of this one too, and only for so long.
    awaited: CrossThreadMutex<Option<Arc<Pulse>>>,
}

impl Default for Pulse {
    fn default() -> Self {
        Self {
            started: Instant::now(),
            last: AtomicU64::new(0),
            awaited: CrossThreadMutex::new(None),
        }
    }
}

impl Pulse {
    /// What this thread gets done is a beat of `self` from now on.
    pub(crate) fn bind_to_this_thread(self: &Arc<Self>) {
        OWN.set(Some(Arc::clone(self)));
    }

    /// How long the thread has shown nothing to an owner that has waited for it
    /// since `asked`.
    pub(crate) fn still_since(&self, asked: Instant) -> Duration {
        let awaited = self.awaited.lock().as_deref().map(Self::last_beat);
        asked
            .max(self.last_beat())
            .max(awaited.unwrap_or(asked))
            .elapsed()
    }

    /// Whether the thread stands still for the one of `other`.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn lives_by(&self, other: &Arc<Self>) -> bool {
        let awaited = self.awaited.lock();
        awaited
            .as_ref()
            .is_some_and(|awaited| Arc::ptr_eq(awaited, other))
    }

    /// Whether the thread has beaten since `asked`.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn beat_since(&self, asked: Instant) -> bool {
        self.last_beat() > asked
    }

    fn last_beat(&self) -> Instant {
        self.started + Duration::from_nanos(self.last.load(Ordering::Relaxed))
    }
}

/// A call of this thread that may take long returned.
pub(crate) fn beat() {
    OWN.with_borrow(|own| {
        if let Some(own) = own {
            let now = u64::try_from(own.started.elapsed().as_nanos()).unwrap_or(u64::MAX);
            own.last.store(now, Ordering::Relaxed);
        }
    });
}

/// Answer `wait`, in which this thread stands still for the thread of `other`:
/// whoever waits for this one sees it alive while that one gets on.
pub(crate) fn standing_still_for<R>(other: &Arc<Pulse>, wait: impl FnOnce() -> R) -> R {
    struct Awaits(Option<Arc<Pulse>>);
    impl Drop for Awaits {
        fn drop(&mut self) {
            if let Some(own) = &self.0 {
                // Before the other's pulse goes: an owner that finds it gone finds
                // this beat, and not a thread that did nothing for the whole wait.
                beat();
                *own.awaited.lock() = None;
            }
        }
    }
    let awaits = Awaits(OWN.with_borrow(Clone::clone));
    if let Some(own) = &awaits.0 {
        *own.awaited.lock() = Some(Arc::clone(other));
    }
    wait()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use web_time::{Duration, Instant};

    use super::{Pulse, beat, standing_still_for};

    const PART: Duration = Duration::from_millis(30);

    /// A part of a wait in which nobody gets on.
    fn stand_still() {
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0634: a pulse is read by the machine's clock, so a wait takes real time"
        )]
        std::thread::sleep(PART);
    }

    /// How much of an owner's wait since `asked` the thread of `pulse` made good.
    fn forgiven(pulse: &Pulse, asked: Instant) -> Duration {
        let still = pulse.still_since(asked);
        asked.elapsed().saturating_sub(still)
    }

    /// The owner's wait counts from the later of its own start and the thread's
    /// last beat, and another thread's work is no beat.
    ///
    /// Red-check: count from the start of the wait alone, and the beat takes
    /// nothing off it.
    /// ```diff
    /// src/pulse.rs
    /// -            .max(self.last_beat())
    /// ```
    #[test]
    fn a_wait_counts_from_the_threads_last_beat() {
        let pulse = Arc::new(Pulse::default());
        let asked = Instant::now();
        stand_still();
        beat();
        assert!(pulse.still_since(asked) >= PART, "not this thread's pulse");

        std::thread::scope(|threads| {
            threads.spawn(|| {
                pulse.bind_to_this_thread();
                beat();
            });
        });
        assert!(
            forgiven(&pulse, asked) >= PART,
            "what came before the beat is forgiven"
        );
        stand_still();
        assert!(
            pulse.still_since(asked) >= PART,
            "what comes after it is not"
        );
        let later = Instant::now();
        assert!(
            pulse.still_since(later) <= later.elapsed(),
            "a wait is no longer than it is"
        );
    }

    /// A thread that stands still for another is as alive as that one: its beats
    /// count, and a worker that is stuck leaves both of them stuck. Once the wait
    /// is over they are two threads again.
    ///
    /// Red-check: leave the other's pulse out of `still_since`, and its beat
    /// forgives nothing; keep it past the wait, and it goes on to.
    /// ```diff
    /// src/pulse.rs
    /// -            .max(awaited.unwrap_or(asked))
    /// ```
    /// ```diff
    /// src/pulse.rs
    /// -                *own.awaited.lock() = None;
    /// ```
    #[test]
    fn a_thread_that_waits_for_another_lives_by_its_beats() {
        let (own, worker) = (Arc::new(Pulse::default()), Arc::new(Pulse::default()));
        let work = || {
            std::thread::scope(|threads| {
                threads.spawn(|| {
                    worker.bind_to_this_thread();
                    beat();
                });
            });
        };
        own.bind_to_this_thread();
        standing_still_for(&worker, || {
            let asked = Instant::now();
            stand_still();
            assert!(own.still_since(asked) >= PART, "both are stuck");
            work();
            assert!(forgiven(&own, asked) >= PART, "the worker got on");
        });
        let asked = Instant::now();
        stand_still();
        work();
        assert!(
            own.still_since(asked) >= PART,
            "nobody waits for the worker"
        );
    }
}
