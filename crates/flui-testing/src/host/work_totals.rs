//! What a host's window has done since it opened, as running totals: [`WorkTotals`], read on
//! both sides of a frame or a measured window, and the [`FrameReport`] their difference is.

use flui_rendering::pipeline::PipelineCounters;
use flui_rendering::testing::PipelineProbes;
use flui_runtime::testing::SceneTotals;
use flui_view::__runtime::BuildTotals;

use super::HeadlessHost;
use crate::{FrameReport, ProbeReport, SceneReport};

/// Every total a [`FrameReport`] is the difference of, read from one host between frames: the
/// build owner's [`BuildTotals`], the pipeline's counters and its test-only probes, the text
/// context's shapings and the retained scene's totals.
///
/// Two readings bracket what ran between them, however many frames, build passes, deliveries of
/// input and hit tests that was, which is why a frame and a measured window are reported the same
/// way ([`report_since_into`](Self::report_since_into)).
#[derive(Debug, Clone)]
pub(crate) struct WorkTotals {
    build: BuildTotals,
    pipeline: PipelineCounters,
    probes: PipelineProbes,
    paragraphs_shaped: u64,
    scene: SceneTotals,
}

impl WorkTotals {
    /// Write the work done between `before` and these totals over `report`, without asking
    /// anything of the heap when `report` was made by [`FrameReport::reserved`].
    ///
    /// The scene's damage is the damage of the last patch applied between the two readings, as a
    /// frame's is: a window of several frames reports its last frame's damage, not the sum.
    pub(crate) fn report_since_into(&self, before: &Self, report: &mut FrameReport) {
        self.build
            .report_since_into(&before.build, &mut report.build);
        report.pipeline = self.pipeline.since(before.pipeline);
        let probes = self.probes.since(before.probes);
        report.probes = ProbeReport {
            render_objects_created: probes.render_objects_created,
            hit_test_nodes_visited: probes.hit_test_nodes_visited,
            paragraphs_shaped: self
                .paragraphs_shaped
                .saturating_sub(before.paragraphs_shaped),
            leaders_read: probes.leaders_read,
            followers_read: probes.followers_read,
        };
        report.scene = SceneReport::between(&before.scene, &self.scene);
    }
}

impl HeadlessHost {
    /// The totals of the host's window, while it has one and no frame holds its scene.
    pub(crate) fn work_totals(&self) -> Option<WorkTotals> {
        let runtime = self.try_ui_runtime()?;
        let scene = runtime.presentation_scene_totals_for_test(runtime.presentation_id())?;
        let widgets = runtime.widgets();
        let (pipeline, probes) = widgets
            .pipeline_owner()
            .expect("BUG: a ui_runtime's presentation installs its pipeline")
            .with(|owner| (owner.counters(), owner.probes()));
        let paragraphs_shaped = runtime
            .text_context_for_test()
            .with(|text| flui_painting::testing::text_context_shapings(text));
        Some(WorkTotals {
            build: widgets.with_build_owner(flui_view::__runtime::BuildOwner::build_totals),
            pipeline,
            probes,
            paragraphs_shaped,
            scene,
        })
    }
}
