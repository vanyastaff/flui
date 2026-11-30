//! A frame and what it did: [`HeadlessHost::pump_reported`], the one count of a frame's work that
//! a perf scenario's baseline holds, whichever harness ran the frame.

use std::time::Duration;

use flui_rendering::pipeline::PipelineOwner;

use super::HeadlessHost;
use crate::{FrameReport, SceneReport};

impl HeadlessHost {
    /// Run one frame `dt` after the last, as [`pump`](Self::pump) does, and report what it did:
    /// the build owner's report of the frame, the pipeline's counters across it and what its
    /// scene patch cost. Counts, not timings, so a perf scenario compares them exactly against a
    /// checked-in baseline.
    ///
    /// A frame in which the last window closes presents nothing, and a host whose last window
    /// closed runs no frame: each reports none.
    ///
    /// # Panics
    ///
    /// As [`pump`](Self::pump) does.
    pub(crate) fn pump_reported(&mut self, dt: Duration) -> FrameReport {
        let mut report = FrameReport::default();
        self.pump_reported_into(dt, &mut report);
        report
    }

    /// [`pump_reported`](Self::pump_reported), written over `report`: a `report` made by
    /// [`FrameReport::reserved`] is written without asking anything of the heap, so a caller
    /// that reads every frame of a measured window adds nothing to what it counts.
    ///
    /// # Panics
    ///
    /// As [`pump`](Self::pump) does.
    pub(crate) fn pump_reported_into(&mut self, dt: Duration, report: &mut FrameReport) {
        report.clear();
        let Some(runtime) = self.try_ui_runtime() else {
            let _outcome = self.pump(dt);
            return;
        };
        let widgets = runtime.widgets();
        let pipeline = widgets
            .pipeline_owner()
            .expect("BUG: a ui_runtime's presentation installs its pipeline");
        let pipeline_before = pipeline.with(PipelineOwner::counters);
        let scene_before = self.scene_totals();
        // Cleared before the frame, the build owner's report holds nothing an earlier frame
        // built: empty when no build pass ran. When a focus move rebuilds within the frame, a
        // second pass that builds replaces the first pass's report
        // (`WidgetsBinding::rebuild_within_frame`).
        widgets.with_build_owner_mut(
            flui_view::__runtime::BuildOwner::clear_frame_build_report_for_test,
        );
        let _outcome = self.pump(dt);
        let (Some(runtime), Some(scene_before)) = (self.try_ui_runtime(), scene_before) else {
            return;
        };
        report.pipeline = pipeline
            .with(PipelineOwner::counters)
            .since(pipeline_before);
        runtime
            .widgets()
            .with_build_owner_mut(|owner| owner.last_frame_build_report_into(&mut report.build));
        report.scene = self
            .scene_totals()
            .map_or_default(|after| SceneReport::between(&scene_before, &after));
    }

    /// The window's retained-scene totals between frames, while the host has a window.
    fn scene_totals(&self) -> Option<flui_runtime::testing::SceneTotals> {
        let runtime = self.try_ui_runtime()?;
        runtime.presentation_scene_totals_for_test(runtime.presentation_id())
    }
}
