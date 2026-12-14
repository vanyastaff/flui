//! The raster executor's idle release through the desktop runner: an
//! application run on the headless platform draws its window, and the loop is
//! asked for the owner's turn that gives the executor's transient GPU pools
//! back. The run is timed on a clock the test turns.

use std::time::Duration;

use flui_foundation::{ManualClock, MonotonicClock};

use crate::app::Application;
use crate::app::runner::host::APP_RUNTIME;
use crate::app::runner::raster_host::RasterHost;
use crate::testing::HeadlessRun;

/// The release the running application's raster host reads from its executor.
fn idle_release_at() -> Option<web_time::Instant> {
    let host = APP_RUNTIME.with(|slot| slot.borrow().raster_host.clone());
    host.try_read(RasterHost::idle_release_at)
        .expect("no turn of the host is running")
}

/// A window that drew owes its executor's idle release as the loop's turn
/// deadline, which no wake for a frame counts. A turn before it leaves it
/// owed; the owner's turn at it turns the executor, which releases, and the
/// loop is asked for nothing more.
///
/// Fails if `AppRuntime::turn_deadline` leaves the release out, so a resting
/// application never turns its executor again, or if the owner's turn does
/// not serve it, so the deadline stands in the past with the pools held.
#[test]
fn the_owners_turn_at_the_idle_release_gives_the_pools_back() {
    let clock = ManualClock::new();
    let drawn_at = clock.now();
    let run = HeadlessRun::start_on_clock(
        Application::new(),
        flui_widgets::SizedBox::shrink(),
        flui_native::testing::HeadlessPlatform::new(),
        clock.clone(),
    );
    let release = idle_release_at().expect("the window drew its first frame");
    assert!(release > drawn_at, "the release follows the frame");
    assert_eq!(run.turn_deadline(), Some(release));
    assert_eq!(run.wake_deadline(), None, "no frame is asked for");

    let short = release
        .duration_since(clock.now())
        .saturating_sub(Duration::from_millis(1));
    clock.advance(short);
    run.run_owner_turn_at(clock.now());
    assert_eq!(
        run.turn_deadline(),
        Some(release),
        "a turn before the release leaves it owed"
    );

    clock.advance(Duration::from_millis(1));
    run.run_owner_turn_at(clock.now());
    assert_eq!(idle_release_at(), None, "the turn at the release took it");
    assert_eq!(
        run.turn_deadline(),
        None,
        "a release taken asks for no turn"
    );
    run.join().expect("the run ends");
}
