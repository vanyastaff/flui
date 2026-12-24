//! A presentation's motion tracks between the frame and the raster side: the cadence each frame
//! states (ADR-0439 §3), and the report that a scene came to rest, handed to the render objects
//! whose tracks it settled (ADR-0439 §6).

use flui_foundation::{MonotonicClock, PresentationAddress};
use flui_layer::{SceneVersion, TrackCadence, TrackTime};

use super::{UiRuntime, display::track_interval_of};
use crate::presentation::PresentationState;
use crate::sink::{FrameSink, Settled, TracksDrawn, TracksRedraw};

impl UiRuntime {
    /// State the cadence of the tracks of `scene`, `presentation`'s frame at `frame_time`
    /// ([`PresentationState::state_track_cadence`]).
    pub(super) fn state_track_cadence(
        &self,
        presentation: &PresentationState,
        scene: &SceneVersion,
        frame_time: web_time::Instant,
    ) -> Option<TrackCadence> {
        presentation.state_track_cadence(
            scene,
            self.track_time(frame_time),
            track_interval_of(presentation),
        )
    }

    /// `frame_time` as tracks read it.
    fn track_time(&self, frame_time: web_time::Instant) -> TrackTime {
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
                presentation.tracks_stand_at(at, redraw != TracksRedraw::NotDrawn);
                (redraw == TracksRedraw::Presented, moving)
            }
        }
    }

    /// The raster side drew presentation `address`'s scene with every track settled at `at`
    /// (the `at` of the engine's `TrackSettled` report, or the tick a headless sink reached):
    /// each render object whose layer carries a track settled by then is told, drops what it
    /// kept for the motion and marks what that changes, so the next frame draws its layer at
    /// rest (`PipelineOwner::settle_tracks`). A report for another runtime or a presentation
    /// that is gone is [`Settled::Stale`].
    ///
    /// The host calls it on the owner thread, as it calls `settle_frame`, with no borrow of its
    /// own held: a render object's hook is code the runtime does not own. Its first panic
    /// resumes after every node was told.
    pub fn settle_tracks(&mut self, address: PresentationAddress, at: TrackTime) -> Settled {
        self.enter(|ui_runtime| {
            if address.ui_runtime_id != ui_runtime.id {
                return Settled::Stale;
            }
            let Some(presentation) = ui_runtime.presentations.get(address.presentation_id) else {
                return Settled::Stale;
            };
            let told = presentation
                .renderer()
                .root_pipeline_owner()
                .with_mut(|owner| owner.settle_tracks(at));
            tracing::trace!(target: "flui.frame", told, "tracks settled");
            Settled::Applied
        })
    }
}
