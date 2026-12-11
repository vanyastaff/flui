//! The cadence a presentation states with each frame it submits, and the time a pointer event's
//! hit test reads tracks at (ADR-0439 §3, §4).
//!
//! The presentation is the one owner of the cadence: it states it on the publication its frame
//! submits, from which the host builds the raster side's snapshot, and it keeps it, so every hit
//! test maps an event's time through the cadence the frame on screen was sampled on. A
//! presentation that has submitted no frame states none, and its hit tests read every track at
//! rest, as a frame without a cadence is drawn.

use std::time::Duration;

use flui_interaction::events::PointerKind;
use flui_layer::{ScenePublication, TrackCadence, TrackTime};
use flui_rendering::pipeline::HitQuery;

use super::PresentationState;

impl PresentationState {
    /// State on `publication` the cadence its tracks are sampled on: the frame's time
    /// `frame_time`, then every `interval` of the display (ADR-0439 §3). The presentation keeps
    /// it for the hit tests of the events that follow. An interval of no time states none.
    pub(crate) fn state_track_cadence(
        &self,
        publication: &mut ScenePublication,
        frame_time: TrackTime,
        interval: Duration,
    ) {
        let cadence = TrackCadence::try_new(frame_time, interval);
        publication.cadence = cadence;
        self.track_cadence.set(cadence);
    }

    /// The hit query of a pointer of `kind` whose event happened at `event_time`, or now when
    /// the event carries no time: the tick of the stated cadence at or before that time, the
    /// one the raster side drew for it (ADR-0439 §4). With no cadence stated, every track is
    /// read at rest.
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
        let Some(cadence) = self.track_cadence.get() else {
            return TrackTime::REST;
        };
        let at = event_time.map_or_else(
            || TrackTime::now(self.clock().source()),
            |time| TrackTime::from_nanos(time.as_nanos()),
        );
        cadence.tick_at_or_before(at)
    }
}
