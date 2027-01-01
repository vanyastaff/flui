//! The path a run states for the time its next frame is late (ADR-0639), and where the screen shows
//! the content on it.

use std::time::Duration;

use flui_animation::AnimationController;
use flui_layer::{PathTrack, TrackSample, TrackTime};
use flui_rendering::view::ScrollPosition;

/// How far apart the samples of a path are.
const STEP: Duration = Duration::from_millis(16);

/// How many samples a path has: 320 ms of a run, which is [`SPARE`], a refresh and a tenth of a second in which the
/// application makes no frame.
const SAMPLES: usize = 21;

/// How long the window goes on by itself from any moment on, where the rows are there: an application
/// that is busy for as long, as it is from time to time, does not stop its lists. What the path leads
/// farther is time without a frame (ADR-0641).
const SPARE: Duration = Duration::from_millis(200);

/// Where the run of `controller` goes from its value now, from the time of this frame on. `None`
/// where nobody can tell, where it goes nowhere, and where the window shows no motion between frames.
/// `sleeps` where the application makes a frame of the run only when the window needs one (ADR-0641).
pub(super) fn path_of(controller: &AnimationController, sleeps: bool) -> Option<PathTrack> {
    let times = controller.screen_time()?;
    let start = TrackTime::since_epoch(times.frame()?);
    let samples = controller.samples_ahead::<SAMPLES>(STEP)?;
    let stands = samples[0].value;
    let gone = samples.map(|sample| TrackSample {
        value: sample.value - stands,
        velocity: sample.velocity,
    });
    let path = PathTrack::try_new(start, STEP, gone)
        .ok()?
        .with_frames_every(times.interval());
    let path = if sleeps {
        path.with_frames_on_demand(SPARE)
    } else {
        path
    };
    (path.settles_at() > start).then_some(path)
}

/// The offset the screen shows in its next refresh and the velocity there, once it has gone ahead of the
/// tree along the run of
/// `controller` that moves `position`.
pub(super) fn shown_late(
    position: &ScrollPosition,
    controller: &AnimationController,
) -> Option<(f64, f64)> {
    let track = position.track_shown()?;
    let times = controller.screen_time()?;
    let (shown, interval) = (TrackTime::since_epoch(times.shown()?), times.interval());
    track.is_ahead_at(shown).then(|| {
        let next = shown.saturating_add(interval);
        (track.offset_at(next), track.path().velocity_at(next))
    })
}

/// When the run that moves `position` wants its next frame, since the epoch of the presentation's
/// clock. `None` for each frame, and where the position stands on no path.
pub(super) fn next_frame_at(position: &ScrollPosition) -> Option<Duration> {
    let at = position.track()?.next_frame_at()?;
    Some(Duration::from_nanos(at.as_nanos()))
}
