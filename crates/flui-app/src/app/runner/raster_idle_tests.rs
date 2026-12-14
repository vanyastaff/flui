//! The raster executor's idle release through the desktop runner: an
//! application run on the headless platform draws its window, and the loop is
//! asked for the owner's turn that gives the executor's transient GPU pools
//! back.

use crate::app::Application;
use crate::app::runner::host::{APP_RUNTIME, release_raster_idle_now};
use crate::app::runner::raster_host::RasterHost;
use crate::testing::HeadlessRun;

/// The release the running application's raster host reads from its executor.
fn idle_release_at() -> Option<web_time::Instant> {
    let host = APP_RUNTIME.with(|slot| slot.borrow().raster_host.clone());
    host.try_read(RasterHost::idle_release_at)
        .expect("no turn of the host is running")
}

/// A window that drew owes its executor's idle release as the loop's turn
/// deadline, which a turn before it leaves owed and no wake for a frame
/// counts; once the pools are given back the loop is asked for nothing.
///
/// Fails if `AppRuntime::turn_deadline` leaves the release out, so a resting
/// application never turns its executor again and keeps its pools.
#[test]
fn a_window_that_drew_asks_the_loop_for_the_turn_that_releases() {
    let before = web_time::Instant::now();
    let run = HeadlessRun::start(Application::new(), flui_widgets::SizedBox::shrink());
    let release = idle_release_at().expect("the window drew its first frame");
    assert!(release > before, "the release follows the frame");
    assert_eq!(run.turn_deadline(), Some(release));
    assert_eq!(run.wake_deadline(), None, "no frame is asked for");

    run.run_owner_turn_at(before);
    assert_eq!(
        run.turn_deadline(),
        Some(release),
        "a turn before the release leaves it owed"
    );

    release_raster_idle_now();
    assert_eq!(
        run.turn_deadline(),
        None,
        "a release taken asks for no turn"
    );
    run.join().expect("the run ends");
}
