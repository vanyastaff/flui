//! A controller on the window's registry: a run asks for the frames it needs, and a second run is
//! ticked from its own start, not from the first one's.

use std::time::Duration;

use flui_animation::{Animation, AnimationController, AnimationStatus};
use flui_testing::scenario::{TestWindow, Tester};
use flui_widgets::SizedBox;

/// A run of six frames and a little.
const RUN: Duration = Duration::from_millis(100);

/// A run started while the window is idle asks for its first frame, and for each one after it until
/// it ends.
///
/// Fails when an accepted run does not wake the window: it settles at once, with the run not begun.
#[test]
fn a_run_started_in_an_idle_window_asks_for_its_own_frames() {
    let mut t = Tester::mount_unobserved(SizedBox::shrink(), TestWindow::default());
    let owner =
        AnimationController::builder(RUN).build_on(Some(&t.platform().animation_registry()));
    let controller = owner.controller();
    t.settle();
    assert_eq!(controller.value(), 0.0, "a controller at rest runs nothing");

    controller.forward().expect("a fresh controller forwards");
    t.settle();
    assert_eq!(controller.status(), AnimationStatus::ForwardSettled);
    assert_eq!(controller.value(), 1.0);
    t.finish();
}

/// The second run of a controller holds its start for its first frame, as the first run did, and
/// then moves on its own time.
///
/// Fails when a run is ticked from where the controller was registered: the first frame of the
/// reverse run is then past its end, and the value snaps to 0.
#[test]
fn a_second_run_is_ticked_from_its_own_start() {
    let mut t = Tester::mount_unobserved(SizedBox::shrink(), TestWindow::default());
    let owner =
        AnimationController::builder(RUN).build_on(Some(&t.platform().animation_registry()));
    let controller = owner.controller();
    controller.forward().expect("a fresh controller forwards");
    t.settle();
    assert_eq!(controller.status(), AnimationStatus::ForwardSettled);

    controller.reverse().expect("a settled controller reverses");
    let mut values = Vec::new();
    for _ in 0..8 {
        t.pump();
        values.push(controller.value());
    }
    assert_eq!(
        values.first(),
        Some(&1.0),
        "the first frame holds the start"
    );
    assert!(
        values[1] > 0.5 && values.is_sorted_by(|earlier, later| earlier >= later),
        "the run descends a frame at a time: {values:?}"
    );
    assert_eq!(values.last(), Some(&0.0));
    assert_eq!(controller.status(), AnimationStatus::ReverseSettled);
    t.finish();
}
