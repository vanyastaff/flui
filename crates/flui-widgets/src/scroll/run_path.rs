//! The path a run states for the time its next frame is late (ADR-0639), and where the screen shows
//! the content on it.

use std::time::Duration;

use flui_animation::AnimationController;
use flui_layer::{PathTrack, TrackSample, TrackTime};
use flui_rendering::view::ScrollPosition;

/// How far apart the samples of a path are.
const STEP: Duration = Duration::from_millis(16);

/// How many samples a path has: 304 ms of a run, which is [`SPARE`] and a tenth of a second in which the
/// application makes no frame.
const SAMPLES: usize = 20;

/// How long the window goes on by itself from any moment on, where the rows are there: an application
/// that is busy for as long, as it is from time to time, does not stop its lists. What the path leads
/// farther is time without a frame (ADR-0640).
const SPARE: Duration = Duration::from_millis(200);

/// Where the run of `controller` goes from its value now, from the time of this frame on. `None`
/// where nobody can tell, where it goes nowhere, and where the window shows no motion between frames.
pub(super) fn path_of(controller: &AnimationController) -> Option<PathTrack> {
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
    (path.settles_at() > start).then_some(path)
}

/// The offset the screen shows in its next refresh and the velocity there, once the run of
/// `controller` that moves `position` is late for its frame.
pub(super) fn shown_late(
    position: &ScrollPosition,
    controller: &AnimationController,
) -> Option<(f64, f64)> {
    let track = position.track_shown()?;
    let times = controller.screen_time()?;
    let (shown, interval) = (TrackTime::since_epoch(times.shown()?), times.interval());
    track.path().is_late(shown).then(|| {
        let next = shown.saturating_add(interval);
        (track.offset_at(next), track.path().velocity_at(next))
    })
}

/// Until when the window shows `position` along the path of its run by itself, with [`SPARE`] left at
/// that time, since the epoch of the presentation's clock. `None` where it stands on no path.
pub(super) fn goes_alone_until(position: &ScrollPosition) -> Option<Duration> {
    let until = position.track()?.goes_alone_until(SPARE);
    Some(Duration::from_nanos(until.as_nanos()))
}
