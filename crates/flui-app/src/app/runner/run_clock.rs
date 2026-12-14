//! The clock a run reads time from.
//!
//! Every deadline, backoff, frame time and wake the loop measures reads this clock, and so do the
//! UI runtimes it builds (their `ClockSource`), the placement host, the clipboard's expiries and
//! the inline raster executor. It is the system's in every runner. A headless run started on a
//! `ManualClock` (`HeadlessRun::start_on_clock`) reads that one, so a test moves time by
//! advancing the clock and never depends on how long a turn took.
//!
//! What waits on another thread or on the operating system (a flush, a join, a shutdown bound)
//! measures its bound on the wall clock, since a manual clock does not move while it waits: such
//! a site reads `std::time::Instant::now()` with a `// wall clock:` comment naming the wait.
//! flui-app's `the_runner_reads_the_run_clock` refuses any other read of the system clock under
//! this module's directory.

use flui_foundation::MonotonicClock;
use flui_scheduler::ClockSource;
use web_time::Instant;

use super::host::APP_RUNTIME;

/// The clock this thread's run reads time from.
pub(crate) fn run_clock() -> ClockSource {
    APP_RUNTIME.with(|slot| slot.borrow().clock.clone())
}

/// Now, on this thread's run clock.
pub(crate) fn now() -> Instant {
    run_clock().now()
}

/// Read time from `clock` for the run this thread starts. Called before anything of the run
/// reads the time.
#[cfg(any(test, feature = "testing"))]
pub(super) fn install(clock: ClockSource) {
    APP_RUNTIME.with(|slot| slot.borrow_mut().clock = clock);
}

#[cfg(test)]
#[path = "run_clock_tests.rs"]
mod run_clock_tests;
