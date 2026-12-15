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

/// Read time from `clock` for the run this thread starts, until the returned guard drops. Called
/// before anything of the run reads the time. Only the desktop runner's `main_window::start_loop`
/// installs one, so mobile and web builds carry none of it.
#[cfg(all(
    any(test, feature = "testing"),
    not(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))
))]
pub(super) fn install(clock: ClockSource) -> InstalledClock {
    APP_RUNTIME.with(|slot| slot.borrow_mut().clock = clock);
    InstalledClock(())
}

/// A run's clock installed on this thread: its drop gives the thread the system's clock back,
/// so a later run or runtime of the thread does not read a manual clock nobody advances.
#[cfg(all(
    any(test, feature = "testing"),
    not(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))
))]
#[must_use = "the thread reads the installed clock only until this guard drops"]
pub(crate) struct InstalledClock(());

#[cfg(all(
    any(test, feature = "testing"),
    not(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))
))]
impl Drop for InstalledClock {
    fn drop(&mut self) {
        // The thread's runtime is gone in its own teardown, and nothing reads a clock then; a
        // runtime still borrowed is a drop inside a runtime call, which keeps the run's clock.
        let _ = APP_RUNTIME.try_with(|slot| {
            if let Ok(mut runtime) = slot.try_borrow_mut() {
                // wall clock: the thread's clock outside a run.
                runtime.clock = ClockSource::Platform;
            }
        });
    }
}

#[cfg(test)]
#[path = "run_clock_tests.rs"]
mod run_clock_tests;
