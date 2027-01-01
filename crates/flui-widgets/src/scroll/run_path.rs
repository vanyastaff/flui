//! The path a run states for the time its next frame is late (ADR-0637), and where the screen shows
//! the content on it.

use std::time::Duration;

use flui_animation::AnimationController;
use flui_layer::{PathTrack, TrackSample, TrackTime};
use flui_rendering::view::ScrollPosition;

/// How far apart the samples of a path are.
const STEP: Duration = Duration::from_millis(16);

/// How many samples a path has: 240 ms of a run.
const SAMPLES: usize = 16;

/// How many frames a run is behind the screen before the screen's place is taken for its own.
const LATE_BY: u32 = 2;

/// Where the run of `controller` goes from its value now, from the time of this frame on. `None`
/// where nobody can tell, where it goes nowhere, and where the window shows no motion between frames.
pub(super) fn path_of(controller: &AnimationController) -> Option<PathTrack> {
    let start = TrackTime::since_epoch(controller.screen_time()?.frame()?);
    let samples = controller.samples_ahead::<SAMPLES>(STEP)?;
    let stands = samples[0].value;
    let gone = samples.map(|sample| TrackSample {
        value: sample.value - stands,
        velocity: sample.velocity,
    });
    PathTrack::try_new(start, STEP, gone)
        .ok()
        .filter(|path| path.settles_at() > start)
}

/// The offset the screen shows in its next refresh and the velocity there, once the run of
/// `controller` that moves `position` is late for its frame.
pub(super) fn shown_late(
    position: &ScrollPosition,
    controller: &AnimationController,
) -> Option<(f64, f64)> {
    let track = position.track()?;
    let times = controller.screen_time()?;
    let (shown, interval) = (TrackTime::since_epoch(times.shown()?), times.interval());
    let late_from = track.path().start().saturating_add(interval * LATE_BY);
    (shown >= late_from).then(|| {
        let next = shown.saturating_add(interval);
        (track.offset_at(next), track.path().velocity_at(next))
    })
}
