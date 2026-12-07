//! What one frame did, phase by phase, as a perf scenario counts it: [`FrameReport`], its
//! sections and the baseline key of each of their counters.

/// What one frame did, phase by phase: what [`Frame::report`](crate::frame::Frame::report)
/// reads for a scenario tester's frames of the UI runtime.
///
/// Counts, not timings: every figure is a deterministic function of the tree
/// and the change applied, which is what lets a perf scenario compare them
/// exactly against a checked-in baseline.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct FrameReport {
    /// What the build owner built and its tree mounted and unmounted, differenced
    /// across the frame from its running totals (elements built in each pass,
    /// builds run, per-reason split).
    pub build: flui_view::__runtime::FrameBuildReport,
    /// The pipeline's work, differenced across the frame.
    pub pipeline: flui_rendering::pipeline::PipelineCounters,
    /// What the test-only probes of the pipeline and the text context counted.
    pub probes: ProbeReport,
    /// The retained scene's work: what the frame's patch changed and what
    /// applying it cost (ADR-0304 §4, §8).
    pub scene: SceneReport,
    /// Raster counters and queue timings settled with the frame, when a GPU
    /// raster backend ran it.
    pub raster: Option<flui_foundation::RasterCounters>,
    /// How long the frame ran on the GPU, once read back (ADR-0388).
    pub gpu_time: Option<std::time::Duration>,
}

impl FrameReport {
    /// The report as a stable `(name, value)` list, in a fixed order. The
    /// names are the perf baseline's keys, so renaming one is a baseline
    /// change.
    #[must_use]
    pub fn counters(&self) -> [(&'static str, u64); 20] {
        COUNTERS.map(|counter| (counter.key, (counter.read)(self)))
    }

    /// The section of the report whose type declares the baseline key
    /// `counter`: the phase whose work it counts. `None` for a key none of
    /// those types declares, a scenario's own count or a cost of its window.
    pub(crate) fn section_of(counter: &str) -> Option<ReportSection> {
        COUNTERS
            .iter()
            .find(|candidate| candidate.key == counter)
            .map(|candidate| candidate.section)
            .or_else(|| {
                PIPELINE_ONLY
                    .contains(&counter)
                    .then_some(ReportSection::Pipeline)
            })
    }

    /// An empty report with room for every [`RebuildReason`](flui_view::RebuildReason) in its
    /// per-reason split: writing a frame over it or summing frames into it asks nothing of the
    /// heap, which a measured window's own bookkeeping must not (ADR-0396 §1).
    pub(crate) fn reserved() -> Self {
        let mut report = Self::default();
        report
            .build
            .by_reason
            .reserve_exact(flui_view::RebuildReason::COUNT);
        report
    }

    /// Empty the report in place, keeping the storage of its per-reason split.
    pub(crate) fn clear(&mut self) {
        let mut by_reason = std::mem::take(&mut self.build.by_reason);
        by_reason.clear();
        *self = Self::default();
        self.build.by_reason = by_reason;
    }

    /// Copies the raster counters and GPU duration from `snapshot` onto this
    /// report without allocating.
    pub fn record_snapshot(&mut self, snapshot: &flui_scheduler::FrameSnapshot) {
        self.raster = snapshot.raster;
        self.gpu_time = snapshot.gpu_time;
    }
}

/// The section of a [`FrameReport`] a baseline key belongs to: the type that
/// declares its counter, which is the phase whose work it counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ReportSection {
    /// The build owner's report (`FrameBuildReport`).
    Build,
    /// The pipeline's counters (`PipelineCounters`).
    Pipeline,
    /// The test-only probes (`ProbeReport`).
    Probes,
    /// The retained scene's work (`SceneReport`).
    Scene,
}

impl ReportSection {
    /// The section's name and the type that declares its counters.
    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Build => "build (FrameBuildReport)",
            Self::Pipeline => "pipeline (PipelineCounters)",
            Self::Probes => "probes (ProbeReport)",
            Self::Scene => "scene (SceneReport)",
        }
    }
}

/// The `PipelineCounters` fields [`FrameReport::counters`] leaves out, by the
/// baseline names `flui-rendering`'s perf scenarios hold them under
/// (`crates/flui-rendering/tests/perf.rs`, `work`), so a moved one is listed
/// under the pipeline too.
const PIPELINE_ONLY: [&str; 2] = ["layout_mark_steps", "nodes_acquired"];

/// One counter of a [`FrameReport`]: its baseline key, the section that
/// declares it and how it is read.
#[derive(Clone, Copy)]
struct Counter {
    key: &'static str,
    section: ReportSection,
    read: fn(&FrameReport) -> u64,
}

impl Counter {
    const fn new(key: &'static str, section: ReportSection, read: fn(&FrameReport) -> u64) -> Self {
        Self { key, section, read }
    }
}

/// Each counter of a [`FrameReport`]: its baseline key, its section and how
/// it is read, in the order [`FrameReport::counters`] lists them.
const COUNTERS: [Counter; 20] = {
    use ReportSection::{Build, Pipeline, Probes, Scene};
    [
        Counter::new("elements_rebuilt", Build, |r| r.build.elements_built as u64),
        Counter::new("builds_run", Build, |r| r.build.builds_run as u64),
        Counter::new("elements_mounted", Build, |r| {
            r.build.elements_mounted as u64
        }),
        Counter::new("elements_unmounted", Build, |r| {
            r.build.elements_unmounted as u64
        }),
        Counter::new("layout_passes", Pipeline, |r| r.pipeline.layout_passes),
        Counter::new("layout_roots", Pipeline, |r| r.pipeline.layout_roots),
        Counter::new("nodes_laid_out", Pipeline, |r| r.pipeline.nodes_laid_out),
        Counter::new("nodes_painted", Pipeline, |r| r.pipeline.nodes_painted),
        Counter::new("layers_produced", Pipeline, |r| r.pipeline.layers_produced),
        Counter::new("layers_reused", Pipeline, |r| r.pipeline.layers_reused),
        Counter::new("semantics_nodes_updated", Pipeline, |r| {
            r.pipeline.semantics_nodes_updated
        }),
        Counter::new("frames_produced", Pipeline, |r| r.pipeline.frames_produced),
        Counter::new("scene_ops", Pipeline, |r| r.pipeline.scene_ops),
        Counter::new("render_objects_created", Probes, |r| {
            r.probes.render_objects_created
        }),
        Counter::new("hit_test_nodes_visited", Probes, |r| {
            r.probes.hit_test_nodes_visited
        }),
        Counter::new("paragraphs_shaped", Probes, |r| r.probes.paragraphs_shaped),
        Counter::new("damage_rects", Scene, |r| r.scene.damage_rects),
        Counter::new("damage_full", Scene, |r| r.scene.damage_full),
        Counter::new("scene_nodes_visited", Scene, |r| {
            r.scene.scene_nodes_visited
        }),
        Counter::new("scene_depth_updates", Scene, |r| {
            r.scene.scene_depth_updates
        }),
    ]
};

impl std::ops::AddAssign<&FrameReport> for FrameReport {
    /// Sums two frames: every counter adds, and the per-reason split merges
    /// by reason. `elements_rebuilt` of a sum is the sum of the per-frame
    /// distinct counts, not a distinct count across frames.
    fn add_assign(&mut self, rhs: &FrameReport) {
        self.build.elements_built += rhs.build.elements_built;
        self.build.builds_run += rhs.build.builds_run;
        self.build.elements_mounted += rhs.build.elements_mounted;
        self.build.elements_unmounted += rhs.build.elements_unmounted;
        for &(reason, count) in &rhs.build.by_reason {
            match self
                .build
                .by_reason
                .iter_mut()
                .find(|(existing, _)| *existing == reason)
            {
                Some((_, total)) => *total += count,
                None => self.build.by_reason.push((reason, count)),
            }
        }
        self.pipeline += rhs.pipeline;
        self.probes += rhs.probes;
        self.scene += rhs.scene;
        if let Some(raster) = rhs.raster {
            *self.raster.get_or_insert_with(Default::default) += raster;
        }
        if let Some(gpu_time) = rhs.gpu_time {
            let total = self.gpu_time.get_or_insert(std::time::Duration::ZERO);
            *total = total.saturating_add(gpu_time);
        }
    }
}

/// What the test-only probes counted over a frame or a window: work the
/// pipeline and the text context count only in a build with their `testing`
/// feature, which a perf scenario's build has.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProbeReport {
    /// Render objects inserted into the pipeline's tree.
    pub render_objects_created: u64,
    /// Render nodes the hit tests entered: an input's delivery, and the hover
    /// check of a resting pointer after a frame.
    pub hit_test_nodes_visited: u64,
    /// Paragraphs the text context shaped, a layout its cache held not counted.
    pub paragraphs_shaped: u64,
}

impl std::ops::AddAssign for ProbeReport {
    fn add_assign(&mut self, rhs: Self) {
        self.render_objects_created += rhs.render_objects_created;
        self.hit_test_nodes_visited += rhs.hit_test_nodes_visited;
        self.paragraphs_shaped += rhs.paragraphs_shaped;
    }
}

/// What one frame's scene patch did, as the perf baseline counts it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct SceneReport {
    /// Rectangles of the patch's damage; `0` for a frame that applied none
    /// or damaged nothing.
    pub damage_rects: u64,
    /// Patches whose damage was the whole surface.
    pub damage_full: u64,
    /// Scene nodes the apply copied or created.
    pub scene_nodes_visited: u64,
    /// Node depths the apply recomputed.
    pub scene_depth_updates: u64,
}

impl SceneReport {
    /// The work a frame did between two readings of a runtime window's
    /// scene: the damage its new scene version carries (a patch's, or a
    /// renewal's full damage, since a renewed scene is presented whole), and
    /// the nodes and depths the frame touched.
    pub(crate) fn between(
        before: &flui_runtime::testing::SceneTotals,
        after: &flui_runtime::testing::SceneTotals,
    ) -> Self {
        let (damage_rects, damage_full) = if after.version == before.version {
            (0, 0)
        } else {
            match &after.patch_damage {
                flui_layer::DamageRegion::Unchanged => (0, 0),
                flui_layer::DamageRegion::Region(region) => (region.rects().len() as u64, 0),
                flui_layer::DamageRegion::Full(_) => (0, 1),
            }
        };
        Self {
            damage_rects,
            damage_full,
            scene_nodes_visited: after.nodes_visited - before.nodes_visited,
            scene_depth_updates: after.depth_updates - before.depth_updates,
        }
    }
}

impl std::ops::AddAssign for SceneReport {
    fn add_assign(&mut self, rhs: Self) {
        self.damage_rects += rhs.damage_rects;
        self.damage_full += rhs.damage_full;
        self.scene_nodes_visited += rhs.scene_nodes_visited;
        self.scene_depth_updates += rhs.scene_depth_updates;
    }
}

#[cfg(test)]
mod tests {
    use flui_view::RebuildReason;

    use super::{COUNTERS, FrameReport, ProbeReport, ReportSection, SceneReport};

    /// A scene report whose every counter is `value`.
    fn scene(value: u64) -> SceneReport {
        SceneReport {
            damage_rects: value,
            damage_full: value,
            scene_nodes_visited: value,
            scene_depth_updates: value,
        }
    }

    /// A sum of two frames adds every counter and merges the per-reason split by reason, a
    /// reason only one frame has kept with its count.
    ///
    /// Fails if a counter of either frame is dropped or not added, or if a reason both frames
    /// share is listed twice or keeps one frame's count.
    #[test]
    fn a_sum_adds_every_counter_and_merges_the_reasons() {
        let mut first = FrameReport::default();
        first.build.elements_built = 4;
        first.build.builds_run = 1;
        first.build.by_reason = vec![(RebuildReason::StateChange, 2)];
        first.build.elements_mounted = 1;
        first.build.elements_unmounted = 2;
        first.pipeline.nodes_laid_out = 1;
        first.probes.hit_test_nodes_visited = 1;
        first.scene = scene(1);
        let mut second = FrameReport::default();
        second.build.elements_built = 5;
        second.build.builds_run = 2;
        second.build.by_reason = vec![
            (RebuildReason::StateChange, 3),
            (RebuildReason::ParentUpdate, 1),
        ];
        second.build.elements_mounted = 3;
        second.build.elements_unmounted = 4;
        second.pipeline.nodes_laid_out = 2;
        second.probes.hit_test_nodes_visited = 2;
        second.scene = scene(2);
        first += &second;
        assert_eq!(first.build.elements_built, 9);
        assert_eq!(first.build.builds_run, 3);
        assert_eq!(first.build.elements_mounted, 4);
        assert_eq!(first.build.elements_unmounted, 6);
        assert_eq!(first.probes.hit_test_nodes_visited, 3);
        assert_eq!(
            first.build.by_reason,
            [
                (RebuildReason::StateChange, 5),
                (RebuildReason::ParentUpdate, 1)
            ]
        );
        assert_eq!(first.pipeline.nodes_laid_out, 3);
        assert_eq!(first.scene, scene(3));
    }

    /// A cleared report is the empty report, its per-reason split empty too, and keeps that
    /// split's storage.
    ///
    /// Fails if a reason of the frame before survives the clear, or if the clear gives up the
    /// storage a steady frame would allocate again.
    #[test]
    fn a_cleared_report_is_empty_and_keeps_its_storage() {
        let mut report = FrameReport::reserved();
        report.build.by_reason.push((RebuildReason::StateChange, 1));
        report.scene = scene(1);
        let capacity = report.build.by_reason.capacity();
        report.clear();
        assert_eq!(report, FrameReport::default());
        assert_eq!(report.build.by_reason.capacity(), capacity);
    }

    /// Each baseline key reads its own field: a report whose every field holds a different
    /// value lists each key with the value of the field it names.
    ///
    /// Fails if a key is misspelled, or reads another field than the one it names.
    #[test]
    fn each_key_reads_the_field_it_names() {
        let mut report = FrameReport::default();
        report.build.elements_built = 1;
        report.build.builds_run = 2;
        report.build.elements_mounted = 3;
        report.build.elements_unmounted = 4;
        let p = &mut report.pipeline;
        p.layout_passes = 5;
        p.layout_roots = 6;
        p.nodes_laid_out = 7;
        p.nodes_painted = 8;
        p.layers_produced = 9;
        p.layers_reused = 10;
        p.semantics_nodes_updated = 11;
        p.frames_produced = 12;
        p.scene_ops = 13;
        report.probes = ProbeReport {
            render_objects_created: 14,
            hit_test_nodes_visited: 15,
            paragraphs_shaped: 16,
        };
        report.scene = SceneReport {
            damage_rects: 17,
            damage_full: 18,
            scene_nodes_visited: 19,
            scene_depth_updates: 20,
        };
        assert_eq!(
            report.counters(),
            [
                ("elements_rebuilt", 1),
                ("builds_run", 2),
                ("elements_mounted", 3),
                ("elements_unmounted", 4),
                ("layout_passes", 5),
                ("layout_roots", 6),
                ("nodes_laid_out", 7),
                ("nodes_painted", 8),
                ("layers_produced", 9),
                ("layers_reused", 10),
                ("semantics_nodes_updated", 11),
                ("frames_produced", 12),
                ("scene_ops", 13),
                ("render_objects_created", 14),
                ("hit_test_nodes_visited", 15),
                ("paragraphs_shaped", 16),
                ("damage_rects", 17),
                ("damage_full", 18),
                ("scene_nodes_visited", 19),
                ("scene_depth_updates", 20),
            ]
        );
    }

    /// Each counter is filed under the section whose field it reads: a report with work in one
    /// section alone has nonzero values only for that section's keys, and every key of the
    /// section reads one of them.
    ///
    /// Fails if a key is filed under another section than the type that declares its field, so
    /// a failed hold would list it under the wrong phase.
    #[test]
    fn each_counter_is_filed_under_the_section_it_reads() {
        let mut build = FrameReport::default();
        build.build.elements_built = 1;
        build.build.builds_run = 1;
        build.build.elements_mounted = 1;
        build.build.elements_unmounted = 1;
        let probes = FrameReport {
            probes: ProbeReport {
                render_objects_created: 1,
                hit_test_nodes_visited: 1,
                paragraphs_shaped: 1,
            },
            ..FrameReport::default()
        };
        let mut pipeline = FrameReport::default();
        let p = &mut pipeline.pipeline;
        for field in [
            &mut p.layout_passes,
            &mut p.layout_roots,
            &mut p.nodes_laid_out,
            &mut p.nodes_painted,
            &mut p.layers_produced,
            &mut p.layers_reused,
            &mut p.semantics_nodes_updated,
            &mut p.frames_produced,
            &mut p.scene_ops,
        ] {
            *field = 1;
        }
        let mut scene = FrameReport::default();
        scene.scene.damage_rects = 1;
        scene.scene.damage_full = 1;
        scene.scene.scene_nodes_visited = 1;
        scene.scene.scene_depth_updates = 1;
        for (section, report) in [
            (ReportSection::Build, build),
            (ReportSection::Pipeline, pipeline),
            (ReportSection::Probes, probes),
            (ReportSection::Scene, scene),
        ] {
            for counter in COUNTERS {
                assert_eq!(
                    (counter.read)(&report) != 0,
                    counter.section == section,
                    "{} under {:?}, read from the {section:?} report",
                    counter.key,
                    counter.section
                );
            }
        }
        for key in ["layout_mark_steps", "nodes_acquired"] {
            assert_eq!(
                FrameReport::section_of(key),
                Some(ReportSection::Pipeline),
                "{key}"
            );
        }
        assert_eq!(FrameReport::section_of("allocations"), None);
    }

    #[test]
    fn sum_and_clear_preserve_raster_counters_and_gpu_time_semantics() {
        use std::time::Duration;

        use flui_foundation::{GpuWork, RasterCounters};

        let mut first = FrameReport::reserved();
        let mut r1 = RasterCounters::new();
        r1.nodes_entered = 4;
        r1.chunks_recorded = 2;
        r1.recording_cache_bytes = 2048;
        r1.pipeline_builds = 1;
        r1.glyph_atlas_occupancy_permille = 120;
        r1.texture_atlas_occupancy_permille = 50;
        r1.inbox_wait_us = 15;
        r1.raster_cpu_us = 90;
        r1.gpu = GpuWork::new().render_passes(1).pipeline_binds(2).draws(3);
        first.raster = Some(r1);
        first.gpu_time = Some(Duration::from_micros(250));

        let mut second = FrameReport::default();
        let mut r2 = RasterCounters::new();
        r2.nodes_entered = 6;
        r2.recording_cache_hits = 2;
        r2.recording_cache_bytes = 1024;
        r2.glyph_atlas_occupancy_permille = 180;
        r2.texture_atlas_occupancy_permille = 40;
        r2.inbox_wait_us = 10;
        r2.raster_cpu_us = 70;
        r2.gpu = GpuWork::new().render_passes(1).pipeline_binds(1).draws(2);
        second.raster = Some(r2);
        second.gpu_time = Some(Duration::from_micros(175));

        first += &second;
        let summed = first.raster.expect("summed raster counters");
        assert_eq!(summed.nodes_entered, 10);
        assert_eq!(summed.chunks_recorded, 2);
        assert_eq!(summed.recording_cache_hits, 2);
        assert_eq!(summed.recording_cache_bytes, 2048);
        assert_eq!(summed.pipeline_builds, 1);
        assert_eq!(summed.glyph_atlas_occupancy_permille, 180);
        assert_eq!(summed.texture_atlas_occupancy_permille, 50);
        assert_eq!(summed.inbox_wait_us, 25);
        assert_eq!(summed.raster_cpu_us, 160);
        assert_eq!(
            summed.gpu,
            GpuWork::new().render_passes(2).pipeline_binds(3).draws(5)
        );
        assert_eq!(first.gpu_time, Some(Duration::from_micros(425)));

        let cap = first.build.by_reason.capacity();
        first.clear();
        assert_eq!(first.raster, None);
        assert_eq!(first.gpu_time, None);
        assert_eq!(first.build.by_reason.capacity(), cap);
    }
}
