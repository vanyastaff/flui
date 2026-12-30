//! What one frame did, phase by phase, as a perf scenario counts it: [`FrameReport`], its
//! sections and the baseline key of each of their counters.

/// What one frame did, phase by phase: what [`Frame::report`](crate::frame::Frame::report)
/// reads for a scenario tester's frames of the UI runtime.
///
/// The `build`, `pipeline`, `probes` and `scene` sections are counts, each a
/// deterministic function of the tree and the change applied, and so are the work
/// counts of `raster`, which is present only for a frame a raster backend settled:
/// they are what [`counters`](Self::counters) lists and a perf scenario holds to a
/// checked-in baseline, exactly, or as a ceiling for a count of bytes. The rest of
/// `raster` (its timings, the levels of the engine's memory and atlases, the content
/// refused or drawn by a fallback) and `gpu_time` are in no baseline, and `counters`
/// lists none of them. The derived `PartialEq` compares every
/// field, timings included, so two reports of a GPU run are compared through
/// `counters` or a section, not as wholes.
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
    /// The report as a stable `(name, value)` list, in a fixed order: the work of the UI
    /// thread, then, where a renderer drew the window ([`raster`](Self::raster) is present), what
    /// it did. The names are the perf baseline's keys, so renaming one is a baseline
    /// change, and a window with no renderer lists no raster key.
    #[must_use]
    pub fn counters(&self) -> Vec<(&'static str, u64)> {
        let raster = self.raster.iter().flat_map(raster_counters);
        COUNTERS
            .iter()
            .map(|counter| (counter.key, (counter.read)(self)))
            .chain(raster)
            .collect()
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
            .or_else(|| {
                RASTER_COUNTERS
                    .iter()
                    .any(|candidate| candidate.key == counter)
                    .then_some(ReportSection::Raster)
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
    /// What the renderer did for the frame (`RasterCounters`).
    Raster,
}

impl ReportSection {
    /// The section's name and the type that declares its counters.
    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Build => "build (FrameBuildReport)",
            Self::Pipeline => "pipeline (PipelineCounters)",
            Self::Probes => "probes (ProbeReport)",
            Self::Scene => "scene (SceneReport)",
            Self::Raster => "raster (RasterCounters)",
        }
    }
}

/// The `PipelineCounters` fields [`FrameReport::counters`] leaves out, by the
/// baseline names `flui-rendering`'s perf scenarios hold them under
/// (`crates/flui-rendering/tests/perf.rs`, `work`), so a moved one is listed
/// under the pipeline too.
const PIPELINE_ONLY: [&str; 3] = ["layout_mark_steps", "nodes_acquired", "canvases_measured"];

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
const COUNTERS: [Counter; 21] = {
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
        Counter::new("nodes_measured", Pipeline, |r| r.pipeline.nodes_measured),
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

/// One raster counter a baseline holds: its key and how it is read.
#[derive(Clone, Copy)]
struct RasterCounter {
    key: &'static str,
    read: fn(&flui_foundation::RasterCounters) -> u64,
}

impl RasterCounter {
    const fn new(key: &'static str, read: fn(&flui_foundation::RasterCounters) -> u64) -> Self {
        Self { key, read }
    }
}

/// The raster counters a baseline holds: what the walk read, what was recorded and what was
/// kept, then what the frame asked of the GPU.
///
/// Every one counts work, so a sum of frames is the work of them all. Left out are the
/// timings, the levels (memory, atlas occupancy), which a sum keeps and does not add, and the
/// counters of content refused or drawn by a fallback (`chunks_left_out`, `color_glyphs_unplaced`,
/// `dashed_strokes_drawn_solid` and the like), which say what a scene holds that the engine
/// cannot draw as asked, and not what a frame cost.
const RASTER_COUNTERS: [RasterCounter; 21] = [
    RasterCounter::new("nodes_entered", |r| r.nodes_entered),
    RasterCounter::new("cull_tests", |r| r.cull_tests),
    RasterCounter::new("chunks_recorded", |r| r.chunks_recorded),
    RasterCounter::new("region_passes", |r| r.region_passes),
    RasterCounter::new("recording_cache_hits", |r| r.recording_cache_hits),
    RasterCounter::new("recording_cache_evictions", |r| r.recording_cache_evictions),
    RasterCounter::new("pipeline_builds", |r| u64::from(r.pipeline_builds)),
    RasterCounter::new("ktx2_levels_decoded", |r| r.ktx2_levels_decoded),
    RasterCounter::new("render_passes", |r| r.gpu.render_passes),
    RasterCounter::new("pipeline_binds", |r| r.gpu.pipeline_binds),
    RasterCounter::new("bind_group_binds", |r| r.gpu.bind_group_binds),
    RasterCounter::new("draws", |r| r.gpu.draws),
    RasterCounter::new("texture_copies", |r| r.gpu.texture_copies),
    RasterCounter::new("clip_masks", |r| r.gpu.clip_masks),
    RasterCounter::new("multisample_passes", |r| r.gpu.multisample_passes),
    RasterCounter::new("sample_downgrades", |r| r.gpu.sample_downgrades),
    RasterCounter::new("texture_creations", |r| r.gpu.texture_creations),
    RasterCounter::new("bind_group_creations", |r| r.gpu.bind_group_creations),
    RasterCounter::new("uploaded_bytes", |r| r.gpu.uploaded_bytes),
    RasterCounter::new("copied_bytes", |r| r.gpu.copied_bytes),
    RasterCounter::new("resolved_bytes", |r| r.gpu.resolved_bytes),
];

/// The work counts of one frame's raster side as a stable `(name, value)` list, in a fixed
/// order: the raster keys of [`FrameReport::counters`], for a scenario that draws a scene with
/// no window over it.
#[must_use]
pub fn raster_counters(raster: &flui_foundation::RasterCounters) -> [(&'static str, u64); 21] {
    RASTER_COUNTERS.map(|counter| (counter.key, (counter.read)(raster)))
}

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
    /// Readings of a watched leader in an applied scene, one a
    /// [`LeaderWatch`](flui_rendering::pipeline::LeaderWatch). No baseline
    /// key: [`FrameReport::counters`] leaves it out, and a scenario of
    /// watches asserts it.
    pub leaders_read: u64,
    /// Followers whose place the pipeline read off an applied scene, to test hits where they are
    /// drawn: those the scene moved or a boundary painted again, and every one where the pipeline did
    /// not read the scene before.
    /// No baseline key either.
    pub followers_read: u64,
}

impl std::ops::AddAssign for ProbeReport {
    fn add_assign(&mut self, rhs: Self) {
        self.render_objects_created += rhs.render_objects_created;
        self.hit_test_nodes_visited += rhs.hit_test_nodes_visited;
        self.paragraphs_shaped += rhs.paragraphs_shaped;
        self.leaders_read += rhs.leaders_read;
        self.followers_read += rhs.followers_read;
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
        first.probes.leaders_read = 3;
        first.probes.followers_read = 5;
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
        second.probes.leaders_read = 4;
        second.probes.followers_read = 6;
        second.scene = scene(2);
        first += &second;
        assert_eq!(first.build.elements_built, 9);
        assert_eq!(first.build.builds_run, 3);
        assert_eq!(first.build.elements_mounted, 4);
        assert_eq!(first.build.elements_unmounted, 6);
        assert_eq!(first.probes.hit_test_nodes_visited, 3);
        assert_eq!(first.probes.leaders_read, 7);
        assert_eq!(first.probes.followers_read, 11);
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
        p.nodes_measured = 21;
        p.layers_produced = 9;
        p.layers_reused = 10;
        p.semantics_nodes_updated = 11;
        p.frames_produced = 12;
        p.scene_ops = 13;
        report.probes = ProbeReport {
            render_objects_created: 14,
            hit_test_nodes_visited: 15,
            paragraphs_shaped: 16,
            leaders_read: 0,
            followers_read: 0,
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
                ("nodes_measured", 21),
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

    /// Each raster key reads its own field, and is filed under the raster section; a report no
    /// renderer drew lists none, so a file blessed without one keeps its keys.
    ///
    /// Fails if a raster key is misspelled, reads another field than the one it names or is one
    /// of another section's, or if a report with no raster section lists it.
    #[test]
    fn each_raster_key_reads_the_field_it_names() {
        use flui_foundation::{GpuWork, RasterCounters};

        let mut raster = RasterCounters::default();
        raster.nodes_entered = 1;
        raster.cull_tests = 2;
        raster.chunks_recorded = 3;
        raster.region_passes = 4;
        raster.recording_cache_hits = 5;
        raster.recording_cache_evictions = 6;
        raster.pipeline_builds = 7;
        raster.gpu = GpuWork::default()
            .render_passes(8)
            .pipeline_binds(9)
            .bind_group_binds(10)
            .draws(11)
            .texture_copies(12)
            .clip_masks(13)
            .multisample_passes(14)
            .sample_downgrades(15)
            .texture_creations(16)
            .bind_group_creations(17)
            .uploaded_bytes(18)
            .copied_bytes(19)
            .resolved_bytes(20);
        raster.ktx2_levels_decoded = 21;
        let keys = [
            ("nodes_entered", 1),
            ("cull_tests", 2),
            ("chunks_recorded", 3),
            ("region_passes", 4),
            ("recording_cache_hits", 5),
            ("recording_cache_evictions", 6),
            ("pipeline_builds", 7),
            ("ktx2_levels_decoded", 21),
            ("render_passes", 8),
            ("pipeline_binds", 9),
            ("bind_group_binds", 10),
            ("draws", 11),
            ("texture_copies", 12),
            ("clip_masks", 13),
            ("multisample_passes", 14),
            ("sample_downgrades", 15),
            ("texture_creations", 16),
            ("bind_group_creations", 17),
            ("uploaded_bytes", 18),
            ("copied_bytes", 19),
            ("resolved_bytes", 20),
        ];
        assert_eq!(super::raster_counters(&raster), keys);
        for (key, _) in keys {
            assert_eq!(
                FrameReport::section_of(key),
                Some(ReportSection::Raster),
                "{key}"
            );
        }

        let undrawn = FrameReport::default().counters();
        let drawn = FrameReport {
            raster: Some(raster),
            ..FrameReport::default()
        };
        assert_eq!(undrawn.len(), COUNTERS.len());
        assert_eq!(drawn.counters(), [undrawn, keys.to_vec()].concat());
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
                leaders_read: 0,
                followers_read: 0,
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
            &mut p.nodes_measured,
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
        for key in ["layout_mark_steps", "nodes_acquired", "canvases_measured"] {
            assert_eq!(
                FrameReport::section_of(key),
                Some(ReportSection::Pipeline),
                "{key}"
            );
        }
        assert_eq!(FrameReport::section_of("allocations"), None);
    }

    /// A frame's phase times are timings: two reports that differ only in
    /// them list the same baseline counters, so a perf scenario's baseline
    /// never holds one (ADR-0459 §2).
    ///
    /// Red-check: add `raster.phases.total_micros()` into one of the counters
    /// and the two lists differ.
    /// ```diff
    /// src/frame_report.rs
    /// -        Counter::new("damage_full", Scene, |r| r.scene.damage_full),
    /// +        Counter::new("damage_full", Scene, |r| r.scene.damage_full + r.raster.as_ref().map_or(0, |raster| raster.phases.total_micros())),
    /// ```
    #[test]
    fn perf_baselines_ignore_phase_times() {
        use flui_foundation::{PhaseTime, RasterCounters};

        let report = |micros: u64| {
            let mut raster = RasterCounters::default();
            raster.nodes_entered = 3;
            raster.phases.record = PhaseTime::Micros(micros);
            raster.phases.submit = PhaseTime::Micros(micros + 1);
            FrameReport {
                raster: Some(raster),
                ..FrameReport::default()
            }
        };
        let (fast, slow) = (report(10), report(9_000));
        assert_ne!(fast, slow, "the reports differ in their phase times");
        assert_eq!(fast.counters(), slow.counters());
    }

    #[test]
    fn sum_and_clear_preserve_raster_counters_and_gpu_time_semantics() {
        use std::time::Duration;

        use flui_foundation::{GpuWork, RasterCounters};

        // Every field non-zero and distinct, so a sum that drops or swaps one
        // shows in it.
        let raster = |base: u64| {
            let mut counters = RasterCounters::default();
            counters.nodes_entered = base + 1;
            counters.cull_tests = base + 2;
            counters.chunks_recorded = base + 3;
            counters.region_passes = base + 4;
            counters.recording_cache_hits = base + 5;
            counters.recording_cache_evictions = base + 6;
            counters.memory.cache = base + 7;
            counters.pipeline_builds = u32::try_from(base + 8).expect("a small test count");
            counters.glyph_atlas_occupancy_permille =
                u16::try_from(base + 9).expect("a small test count");
            counters.texture_atlas_occupancy_permille =
                u16::try_from(base + 10).expect("a small test count");
            counters.inbox_wait_us = base + 11;
            counters.raster_cpu_us = base + 12;
            counters.gpu = GpuWork::default()
                .render_passes(base + 13)
                .pipeline_binds(base + 14)
                .bind_group_binds(base + 15)
                .draws(base + 16)
                .texture_copies(base + 17)
                .clip_masks(base + 18)
                .multisample_passes(base + 19)
                .sample_downgrades(base + 20)
                .texture_creations(base + 21)
                .bind_group_creations(base + 25)
                .uploaded_bytes(base + 26)
                .copied_bytes(base + 27)
                .resolved_bytes(base + 28);
            counters.ktx2_levels_decoded = base + 19;
            counters.ktx2_images_refused = base + 20;
            counters.color_glyphs_unplaced = base + 21;
            counters.scene3d_viewports_clamped = base + 22;
            counters.svg_glyphs_drawn_as_fallback = base + 23;
            counters.dashed_strokes_drawn_solid = base + 24;
            counters.shader_images_missing = base + 25;
            counters
        };

        // A report with no raster section takes the first one summed in.
        let mut first = FrameReport::reserved();
        let with_raster = FrameReport {
            raster: Some(raster(100)),
            gpu_time: Some(Duration::from_micros(250)),
            ..FrameReport::default()
        };
        first += &with_raster;
        assert_eq!(first.raster, Some(raster(100)));
        assert_eq!(first.gpu_time, Some(Duration::from_micros(250)));

        // One without leaves the sum as it is.
        first += &FrameReport::default();
        assert_eq!(first.raster, Some(raster(100)));
        assert_eq!(first.gpu_time, Some(Duration::from_micros(250)));

        let second = FrameReport {
            raster: Some(raster(0)),
            gpu_time: Some(Duration::from_micros(175)),
            ..FrameReport::default()
        };
        first += &second;
        let mut expected = RasterCounters::default();
        expected.nodes_entered = 101 + 1;
        expected.cull_tests = 102 + 2;
        expected.chunks_recorded = 103 + 3;
        expected.region_passes = 104 + 4;
        expected.recording_cache_hits = 105 + 5;
        expected.recording_cache_evictions = 106 + 6;
        // A memory snapshot: the later report's, not the sum.
        expected.memory.cache = 7;
        expected.pipeline_builds = 108 + 8;
        expected.glyph_atlas_occupancy_permille = 109;
        expected.texture_atlas_occupancy_permille = 110;
        expected.inbox_wait_us = 111 + 11;
        expected.raster_cpu_us = 112 + 12;
        expected.gpu = GpuWork::default()
            .render_passes(113 + 13)
            .pipeline_binds(114 + 14)
            .bind_group_binds(115 + 15)
            .draws(116 + 16)
            .texture_copies(117 + 17)
            .clip_masks(118 + 18)
            .multisample_passes(119 + 19)
            .sample_downgrades(120 + 20)
            .texture_creations(121 + 21)
            .bind_group_creations(125 + 25)
            .uploaded_bytes(126 + 26)
            .copied_bytes(127 + 27)
            .resolved_bytes(128 + 28);
        expected.ktx2_levels_decoded = 119 + 19;
        expected.ktx2_images_refused = 120 + 20;
        expected.color_glyphs_unplaced = 121 + 21;
        expected.scene3d_viewports_clamped = 122 + 22;
        expected.svg_glyphs_drawn_as_fallback = 123 + 23;
        expected.dashed_strokes_drawn_solid = 124 + 24;
        expected.shader_images_missing = 125 + 25;
        assert_eq!(first.raster, Some(expected));
        assert_eq!(first.gpu_time, Some(Duration::from_micros(425)));

        let cap = first.build.by_reason.capacity();
        first.clear();
        assert_eq!(first.raster, None);
        assert_eq!(first.gpu_time, None);
        assert_eq!(first.build.by_reason.capacity(), cap);
    }
}
