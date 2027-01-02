//! What a test reads of a UI runtime, and does to it, that no host does.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::PresentationId;
use flui_interaction::binding::GestureBinding;
use flui_view::__runtime::WidgetsBinding;

use super::UiRuntime;
use crate::frame_failure::SegmentPhase;
use crate::owner::SystemPreferencesSnapshot;
use crate::sink::FrameSink;
use crate::testing::SceneTotals;

/// A test's look into one [`UiRuntime`], from [`UiRuntime::probe`]: reads of state no host has a
/// use for, and the faults a test plants.
///
/// A test takes the public path where there is one. What is here has none, and it lives apart from
/// the runtime so that the runtime's own surface is what a host calls.
///
/// A read of a presentation the runtime does not host is `None`.
#[derive(Clone, Copy)]
pub struct RuntimeProbe<'a> {
    runtime: &'a UiRuntime,
}

impl std::fmt::Debug for RuntimeProbe<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RuntimeProbe")
            .field("runtime", &self.runtime.id())
            .finish()
    }
}

impl UiRuntime {
    /// A test's look into this runtime.
    #[must_use]
    pub fn probe(&self) -> RuntimeProbe<'_> {
        RuntimeProbe { runtime: self }
    }
}

impl<'a> RuntimeProbe<'a> {
    /// The `WidgetsBinding` of presentation `id`, for a test that registers a `GlobalKey` in a
    /// presentation it has not entered.
    ///
    /// # Panics
    ///
    /// If the runtime does not host `id`.
    #[must_use]
    pub fn widgets(self, id: PresentationId) -> &'a WidgetsBinding {
        self.presentation(id)
            .expect("the runtime hosts it")
            .widgets()
    }

    /// The `GestureBinding` of presentation `id`, where [`UiRuntime::gestures`] is the primary's.
    ///
    /// # Panics
    ///
    /// If the runtime does not host `id`.
    #[must_use]
    pub fn gestures(self, id: PresentationId) -> &'a GestureBinding {
        self.presentation(id)
            .expect("the runtime hosts it")
            .gestures()
    }

    /// The text context the runtime lends its pipelines.
    #[must_use]
    pub fn text_context(self) -> &'a flui_rendering::TextContextHandle {
        &self.runtime.text
    }

    /// Whether the [`FrameClock`](flui_scheduler::FrameClock) of `id` is marked hidden.
    #[must_use]
    pub fn is_hidden(self, id: PresentationId) -> Option<bool> {
        Some(self.presentation(id)?.clock().is_hidden())
    }

    /// Whether `id` has begun closing: a close was carried out, now or when the last hold on it
    /// was released, or the runtime is stopping. It is the close a platform would see.
    #[must_use]
    pub fn is_closing(self, id: PresentationId) -> Option<bool> {
        Some(self.presentation(id)?.closing_requested.get())
    }

    /// Whether the pipeline of `id` holds a semantics tree: something (assistive technology, or
    /// an agent) asked for one and a frame has run since.
    #[must_use]
    pub fn collects_semantics(self, id: PresentationId) -> Option<bool> {
        let pipeline = self.presentation(id)?.pipeline();
        Some(pipeline.with(|pipeline| pipeline.semantics_owner().is_some()))
    }

    /// The device pixel ratio the render pipeline of `id` paints and publishes semantics bounds
    /// at.
    #[must_use]
    pub fn device_pixel_ratio(self, id: PresentationId) -> Option<f64> {
        let pipeline = self.presentation(id)?.renderer().root_pipeline_owner();
        Some(pipeline.device_pixel_ratio().get())
    }

    /// The running totals of the scene `id` retains, for a test kit that reports what a frame's
    /// patch cost. `None` too while a frame holds the scene.
    #[must_use]
    pub fn scene_totals(self, id: PresentationId) -> Option<SceneTotals> {
        self.presentation(id)?.scene.totals().ok()
    }

    /// Hands `request` to the door of presentation `id`,
    /// `PresentationState::dispatch_semantics_action`, and answers what the door answers: the
    /// route a host and the development agent pass, its closing checks and the tap regions'
    /// activation included (ADR-0424 §7).
    ///
    /// # Errors
    ///
    /// [`SemanticsActionError::PresentationClosed`](flui_semantics::SemanticsActionError::PresentationClosed)
    /// when `id` is not resident or is closing; the error of the request's resolution
    /// otherwise.
    pub fn dispatch_semantics_action(
        self,
        id: PresentationId,
        request: flui_semantics::SemanticsActionRequest,
    ) -> Result<flui_semantics::ActionOutcome, flui_semantics::SemanticsActionError> {
        self.presentation(id)
            .ok_or(flui_semantics::SemanticsActionError::PresentationClosed)?
            .dispatch_semantics_action(request)
    }

    /// The draw step of a frame alone, for a test that runs the frame's other steps itself on a
    /// runtime it shares, which [`UiRuntime::pump`] cannot borrow. Whether the frame was
    /// presented.
    pub fn render_frame<S: FrameSink + ?Sized>(self, sink: &mut S) -> bool {
        self.runtime.render_frame(sink)
    }

    /// Applies `values` as the runtime's next revision of the system preferences, as a host's
    /// preference source delivers one, for a headless host with no source of its own.
    pub fn apply_system_preferences(self, values: flui_platform::SystemPreferences) {
        let snapshot = {
            let current = self.runtime.preferences.borrow();
            SystemPreferencesSnapshot {
                origin: current
                    .as_ref()
                    .map_or_else(|| Rc::new(()), |current| Rc::clone(&current.origin)),
                // A saturated revision would equal the current one and be
                // dropped as stale; running out is a broken test, not a value.
                revision: current.as_ref().map_or(1, |current| {
                    current
                        .revision
                        .checked_add(1)
                        .expect("BUG: test preference revisions exhausted")
                }),
                values: Arc::new(values),
            }
        };
        self.runtime.apply_preferences(snapshot);
    }

    /// Fails every frame of `id` in its Scene segment while `fails` is set, as a panic there
    /// does: the frame is dropped, the runtime marks the presentation for a full repaint and arms
    /// its retry, so each attempt drops again without a new mark until `fails` clears. The driver
    /// of a test of the dropped frame's retry and backoff (ADR-0258 §6), since a render object's
    /// paint panic drops no frame (ADR-0478). An unknown presentation is left alone.
    pub fn fail_scene(self, id: PresentationId, fails: Rc<Cell<bool>>) {
        if let Some(presentation) = self.presentation(id) {
            presentation.set_segment_probe(
                SegmentPhase::Scene,
                Some(Box::new(move |_| {
                    assert!(
                        !fails.get(),
                        "the test fails this frame in its Scene segment"
                    );
                })),
            );
        }
    }

    /// Has the next patch of the scene of `id` lose what it publishes over nodes the scene holds:
    /// the window then shows stale nodes under a tree that is not
    /// (`SceneOwner::plant_stale_nodes`), which a comparison with the scene painted whole must
    /// name (ADR-0406 §3). An unknown presentation is left alone.
    pub fn plant_stale_scene(self, id: PresentationId) {
        if let Some(presentation) = self.presentation(id) {
            presentation.scene.plant_stale_scene();
        }
    }

    fn presentation(
        self,
        id: PresentationId,
    ) -> Option<&'a crate::presentation::PresentationState> {
        self.runtime.presentations.get(id)
    }
}

/// What only this crate's own tests reach.
#[cfg(test)]
impl RuntimeProbe<'_> {
    /// The `PipelineCell` the primary presentation's `renderer` and `widgets` share.
    pub(crate) fn pipeline(self) -> flui_rendering::pipeline::PipelineCell {
        self.runtime.presentations.primary().pipeline().clone()
    }

    /// Brings every presentation's dropped-frame retry deadline to now, as a host woken at that
    /// deadline finds it, for tests on a platform clock that cannot be advanced. Whether any
    /// presentation was waiting.
    pub(crate) fn wait_out_failure_retry(self) -> bool {
        let mut waited = false;
        for presentation in self.runtime.presentations.iter() {
            if presentation.failure_retry_at().is_some() {
                presentation.arm_failure_retry(presentation.clock().now());
                waited = true;
            }
        }
        waited
    }

    /// Reads and clears the redraw bit of `id`, for tests of addressed redraw routing.
    pub(crate) fn take_redraw_pending(self, id: PresentationId) -> Option<bool> {
        Some(self.presentation(id)?.take_redraw_pending())
    }
}
