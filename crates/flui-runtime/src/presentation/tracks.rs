//! The cadence a presentation states with each frame it submits, and the time a pointer event's
//! hit test reads tracks at (ADR-0439 §3, §4).
//!
//! The presentation is the one owner of the cadence: it states it on the publication its frame
//! submits, from which the host builds the raster side's snapshot, and keeps it, so a hit test
//! maps an event's time through the one the frame on screen was sampled on. Where the window's
//! frames move the tracks (`FrameSink::draw_tracks`) hit tests read them as the last frame drew
//! them, and where frames alone move them (`RuntimeHostServices::with_tracks_in_frames`) as the frame
//! settled as drawn last shows them. A presentation that has submitted no frame states none, and its
//! hit tests read every
//! track at rest, as a frame without a cadence is drawn.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use flui_animation::ScreenTime;
use flui_foundation::{FrameEpoch, MonotonicClock};
use flui_interaction::events::PointerKind;
use flui_interaction::pointer::HitRevision;
use flui_layer::{SceneVersion, TrackCadence, TrackTime};
use flui_rendering::pipeline::HitQuery;
use flui_scheduler::ClockSource;
use web_time::Instant;

use super::PresentationState;
use super::window_pace::WindowPace;
use crate::ui_runtime::DEFAULT_REFRESH_PERIOD;

/// Where the raster side shows the tracks of a presentation's scene.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum TracksShown {
    /// At rest: no frame stated a cadence.
    #[default]
    AtRest,
    /// At the tick drawn last, which it goes on to by itself.
    On(TrackCadence),
    /// At this time, until the next frame moves them: one of the window's that the host draws them in,
    /// or, where frames alone move them, one that was drawn.
    At(TrackTime),
}

/// The times of a presentation's frames and tracks, which its registry of animations reads
/// (ADR-0638 §1, §6).
pub(super) struct TrackTimes {
    clock: ClockSource,
    pace: Rc<WindowPace>,
    /// The time of the frame that samples the animations, or sampled them last.
    frame: Cell<Option<TrackTime>>,
    /// Where the raster side shows the tracks of the presentation's scene, which a pointer event's
    /// time is mapped through (ADR-0439 §4).
    shown: Cell<TracksShown>,
}

impl TrackTimes {
    pub(super) fn new(clock: ClockSource, pace: Rc<WindowPace>) -> Rc<Self> {
        Rc::new(Self {
            clock,
            pace,
            frame: Cell::default(),
            shown: Cell::default(),
        })
    }
}

impl ScreenTime for TrackTimes {
    fn frame(&self) -> Option<Duration> {
        if let TracksShown::At(_) = self.shown.get() {
            return None;
        }
        (self.frame.get()).map(|at| Duration::from_nanos(at.as_nanos()))
    }

    fn interval(&self) -> Duration {
        (self.pace.track_interval()).unwrap_or(DEFAULT_REFRESH_PERIOD)
    }

    fn shown(&self) -> Option<Duration> {
        let TracksShown::On(cadence) = self.shown.get() else {
            return None;
        };
        let at = cadence.tick_drawn_at(TrackTime::now(&self.clock));
        Some(Duration::from_nanos(at.as_nanos()))
    }
}

/// When the tracks on their way in a presentation's window come to rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TracksRest {
    /// The first tick that shows the last of them at rest is due then.
    At(Instant),
    /// One of them repeats without end.
    Never,
}

/// What the scene a presentation submitted last tells the raster side of its tracks.
#[derive(Debug, Clone, Copy)]
pub(super) struct TracksStated {
    /// The ticks it is drawn on, from the time of the frame that submitted it.
    cadence: TrackCadence,
    /// When its last track settles.
    settles: TrackTime,
    /// The frame that submitted it, which a refusal names.
    epoch: FrameEpoch,
    /// Whether frames alone move them (`RuntimeHostServices::with_tracks_in_frames`).
    in_frames: bool,
}

impl PresentationState {
    /// The frame at `at` samples this presentation's animations.
    pub(crate) fn samples_at(&self, at: TrackTime) {
        self.track_times.frame.set(Some(at));
    }

    /// The cadence the raster side samples `scene`'s tracks on from this frame on: its time
    /// `frame_time`, then every `interval`, with when the frame is seen where the host names it
    /// (ADR-0439 §3). An interval of no time states none.
    pub(crate) fn state_track_cadence(
        &self,
        scene: &SceneVersion,
        frame_time: TrackTime,
        interval: Duration,
        in_frames: bool,
        epoch: FrameEpoch,
    ) -> Option<TrackCadence> {
        let cadence = TrackCadence::try_new(frame_time, interval).map(|cadence| {
            let seen = self.frame_seen_at.get();
            seen.map_or(cadence, |at| {
                cadence.seen_at(TrackTime::from_nanos(at.as_nanos()))
            })
        });
        // Where frames move them they stand where the last one drawn left them until this one is
        // (`tracks_drawn_at`).
        if !in_frames {
            self.track_times
                .shown
                .set(cadence.map_or(TracksShown::AtRest, TracksShown::On));
        }
        let stated = cadence.zip(scene.tracks_settle_at());
        self.tracks_stated
            .set(stated.map(|(cadence, settles)| TracksStated {
                cadence,
                settles,
                epoch,
                in_frames,
            }));
        cadence
    }

    /// The scene submitted last, while the raster side alone moves its tracks and does not yet
    /// show them all at rest, with the time from which it does: the first tick at or after the
    /// last one settles, not that time itself.
    fn tracks_on_their_way(&self) -> Option<(TracksStated, TrackTime)> {
        let stated = (self.tracks_stated.get()).filter(|stated| !stated.in_frames)?;
        let rest = stated.cadence.shows_rest_from(stated.settles);
        (TrackTime::now(self.clock().source()) < rest).then_some((stated, rest))
    }

    /// The interval the scene submitted last stated for its tracks, while one of them is still
    /// on its way there by itself.
    pub(crate) fn tracks_move_each(&self) -> Option<Duration> {
        let (stated, _) = self.tracks_on_their_way()?;
        Some(stated.cadence.interval())
    }

    /// When the first tick that shows every track of the scene submitted last at rest is due, while
    /// one is still on its way: until then what the window shows moves, though the tree asks for no
    /// frame.
    pub(crate) fn tracks_rest(&self) -> Option<TracksRest> {
        let (stated, rest) = self.tracks_on_their_way()?;
        if stated.settles == TrackTime::REST {
            return Some(TracksRest::Never);
        }
        let rest = Duration::from_nanos(rest.as_nanos());
        (self.clock().source().epoch())
            .checked_add(rest)
            .map(TracksRest::At)
    }

    /// Whether frames alone move the tracks and the one submitted last left some on their way, so
    /// the next publishes the scene again. The one that shows them all at rest is the last: if it
    /// is not drawn, its verdict owes it (ADR-0554 §4).
    pub(crate) fn owes_tracks(&self) -> bool {
        self.tracks_stated
            .get()
            .is_some_and(|stated| stated.in_frames && stated.cadence.anchor() < stated.settles)
    }

    /// Whether a frame of `at` shows those tracks elsewhere than the frame submitted last did. While the
    /// host's time stands still it does not, and there is nothing to publish.
    pub(crate) fn tracks_moved(&self, at: TrackTime) -> bool {
        self.owes_tracks()
            && self
                .tracks_stated
                .get()
                .is_some_and(|stated| stated.cadence.anchor() < at)
    }

    /// The window refused the frame `epoch`. When it is the one submitted last, its scene is not published
    /// again until something else changes it, so tracks that only frames move wait for that.
    pub(crate) fn tracks_refused(&self, epoch: FrameEpoch) {
        if self
            .tracks_stated
            .get()
            .is_some_and(|stated| stated.in_frames && stated.epoch == epoch)
        {
            self.tracks_stated.set(None);
        }
    }

    /// A frame of `at` was drawn, on a host whose frames alone move the tracks: they stand there
    /// until the next one is. Answers whether the scene submitted last has a track, which may rest
    /// there.
    pub(crate) fn tracks_drawn_at(&self, at: TrackTime) -> bool {
        self.track_times.shown.set(TracksShown::At(at));
        self.tracks_stated
            .get()
            .is_some_and(|stated| stated.in_frames)
    }

    /// The window's frame at `at` ran, on a host whose frames move the tracks: they stand there
    /// until the next one if the frame submitted a scene or the one before was `redrawn`, and
    /// where they stood otherwise.
    pub(crate) fn tracks_stand_at(&self, at: TrackTime, redrawn: bool) {
        if redrawn || matches!(self.track_times.shown.get(), TracksShown::On(_)) {
            self.track_times.shown.set(TracksShown::At(at));
        }
    }

    /// The hit query of a pointer of `kind` whose event happened at `event_time`, or now when
    /// the event carries no time, which reads each track where the raster side shows it then
    /// (ADR-0439 §4).
    pub(crate) fn pointer_hit_query(
        &self,
        kind: PointerKind,
        event_time: Option<flui_platform::EventTime>,
    ) -> HitQuery {
        HitQuery::at(kind, self.hit_time(event_time))
    }

    /// The time a hit test of an event that happened at `event_time`, or now, reads tracks
    /// at: the time of [`Self::pointer_hit_query`].
    pub(crate) fn hit_time(&self, event_time: Option<flui_platform::EventTime>) -> TrackTime {
        match self.track_times.shown.get() {
            TracksShown::AtRest => TrackTime::REST,
            TracksShown::On(cadence) => cadence.tick_drawn_at(event_time.map_or_else(
                || TrackTime::now(self.clock().source()),
                |time| TrackTime::from_nanos(time.as_nanos()),
            )),
            TracksShown::At(at) => at,
        }
    }

    /// The [`HitRevision`] of what [`Self::hit_test_surface`] reads for a query about the time
    /// `at`, on every surface: the tree's
    /// ([`PipelineOwner::hit_revision`](flui_rendering::pipeline::PipelineOwner::hit_revision)).
    /// `None` when the tree cannot be read now, as its hit tests would find it, or while a
    /// track moves at `at`.
    ///
    /// A surface's binding is not counted: rebinding or releasing a surface ends the hover of
    /// its devices ([`Self::end_surface_input`]), and only their next motion probes again.
    pub(crate) fn hit_revision(&self, at: TrackTime) -> Option<HitRevision> {
        self.renderer()
            .root_pipeline_owner()
            .try_with_layout(|owner| owner.hit_revision(at))?
    }
}
