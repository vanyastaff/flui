//! A presentation's motion tracks between the frame and the raster side: the cadence each frame
//! states (ADR-0439 §3), and the report that tracks came to rest, handed to the render objects
//! whose tracks it settled (ADR-0439 §6).

use flui_foundation::{FrameEpoch, MonotonicClock, PresentationAddress};
use flui_layer::{SceneVersion, TrackCadence, TrackTime};

use super::{UiRuntime, display::track_interval_of};
use crate::presentation::PresentationState;
use crate::sink::{FrameSink, SettleOutcome, TracksDrawn, TracksRedraw};

impl UiRuntime {
    /// State the cadence of the tracks of `scene`, `presentation`'s frame at `frame_time`
    /// ([`PresentationState::state_track_cadence`]).
    pub(super) fn state_track_cadence(
        &self,
        presentation: &PresentationState,
        scene: &SceneVersion,
        frame_time: web_time::Instant,
        epoch: FrameEpoch,
    ) -> Option<TrackCadence> {
        presentation.state_track_cadence(
            scene,
            self.track_time(frame_time),
            track_interval_of(presentation),
            self.tracks_in_frames,
            epoch,
        )
    }

    /// `frame_time` as tracks read it.
    pub(super) fn track_time(&self, frame_time: web_time::Instant) -> TrackTime {
        let epoch = MonotonicClock::epoch(&self.clock);
        TrackTime::since_epoch(frame_time.saturating_duration_since(epoch))
    }

    /// Have `sink` move the tracks of the scene `presentation`'s window shows to the frame at
    /// `frame_time`, whose own scene was submitted before (ADR-0439 §3). Where the window's
    /// frames move them, hit tests read them where this one left them until the next (§4).
    /// Answers whether the sink presented the scene again, and whether a track is on its way there.
    pub(super) fn draw_tracks<S: FrameSink + ?Sized>(
        &self,
        presentation: &PresentationState,
        frame_time: web_time::Instant,
        sink: &mut S,
    ) -> (bool, bool) {
        let at = self.track_time(frame_time);
        match sink.draw_tracks(at) {
            TracksDrawn::OnCadence => (false, false),
            TracksDrawn::InFrame { redraw, moving } => {
                presentation.hold_tracks_at(at, redraw != TracksRedraw::NotDrawn);
                (redraw == TracksRedraw::Presented, moving)
            }
        }
    }

    /// A frame of `frame_time` was drawn: where frames alone move the tracks, those of
    /// `presentation` stand at that time from now on, and the render objects of those that rest there
    /// are told, as [`settle_tracks`](Self::settle_tracks) tells them for a raster side with a
    /// clock of its own.
    pub(super) fn tracks_drawn_with(
        &self,
        presentation: &PresentationState,
        frame_time: web_time::Instant,
    ) {
        let at = self.track_time(frame_time);
        if self.tracks_in_frames && presentation.tracks_drawn_at(at) {
            Self::tell_settled(presentation, at);
        }
    }

    /// Tells the render objects of `presentation` whose tracks rest at `at`.
    fn tell_settled(presentation: &PresentationState, at: TrackTime) {
        let told = presentation
            .renderer()
            .root_pipeline_owner()
            .with_mut(|owner| owner.settle_tracks(at));
        tracing::trace!(target: "flui.frame", told, "tracks settled");
    }

    /// The raster side drew presentation `address`'s scene at `at`, by when a track settled
    /// (the `at` of the engine's `TrackSettled` report, or the tick a headless sink reached):
    /// each render object whose layer carries a track settled by then is told, drops what it
    /// kept for the motion and marks what that changes, so the next frame draws its layer at
    /// rest (`PipelineOwner::settle_tracks`). A report for another runtime or a presentation
    /// that is gone is [`SettleOutcome::Stale`].
    ///
    /// The host calls it on the owner thread, as it calls `settle_frame`, with no borrow of its
    /// own held: a render object's hook is code the runtime does not own. Its first panic
    /// resumes after every node was told.
    pub fn settle_tracks(&mut self, address: PresentationAddress, at: TrackTime) -> SettleOutcome {
        self.enter(|ui_runtime| {
            if address.ui_runtime_id != ui_runtime.id {
                return SettleOutcome::Stale;
            }
            let Some(presentation) = ui_runtime.presentations.get(address.presentation_id) else {
                return SettleOutcome::Stale;
            };
            Self::tell_settled(presentation, at);
            SettleOutcome::Applied
        })
    }
}
