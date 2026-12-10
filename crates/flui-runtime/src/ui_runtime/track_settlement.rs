//! The raster side's report that a presentation's scene came to rest, handed to the render
//! objects whose tracks it settled (ADR-0439 §6).

use flui_foundation::PresentationAddress;
use flui_layer::TrackTime;

use super::UiRuntime;
use crate::sink::Settled;

impl UiRuntime {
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
