//! The fonts of an application run on the headless platform.

use crate::app::Application;
use crate::app::runtime::take_parked_host_feeds;
use crate::testing::HeadlessRun;

/// A headless run launches no host font feed. The feed raises the collection's
/// generation from another thread; landing while a frame that presents nothing
/// runs, it leaves that frame with work and arms a wake deadline the test did
/// not ask for.
///
/// Fails if `start_loop` leaves the feed to the runtime's launcher, which in
/// this crate's unit tests parks it.
#[test]
fn a_headless_run_launches_no_host_font_feed() {
    let _ = take_parked_host_feeds();
    let run = HeadlessRun::start(Application::new(), flui_widgets::SizedBox::shrink());
    assert_eq!(
        run.open_windows().len(),
        1,
        "the window opened, over the application's font collection"
    );
    assert_eq!(
        take_parked_host_feeds().len(),
        0,
        "no feed was launched for the collection"
    );
    run.join().expect("the run ends");
}
