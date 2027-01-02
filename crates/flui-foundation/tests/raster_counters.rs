//! A summed `RasterCounters` adds every count, keeps the higher of each level
//! (atlas occupancy), keeps the later memory snapshot and saturates instead of
//! wrapping.

use flui_foundation::geometry::{Point, Rect};
use flui_foundation::{
    EngineMemory, GpuWork, LayerFault, LeftOut, MemoryHolderKind, PhaseTime, RasterCounters,
    RasterPhases,
};

/// A snapshot whose every field and holder differs from `base`'s neighbours.
fn memory(base: u64) -> EngineMemory {
    let mut memory = EngineMemory::default();
    memory.pinned = base + 20;
    memory.cache = base + 21;
    memory.transient = base + 22;
    memory.retained = base + 23;
    memory.budget = base + 24;
    MemoryHolderKind::ALL
        .into_iter()
        .zip(30..)
        .fold(memory, |memory, (kind, bytes)| {
            memory.with_holder(kind, base + bytes)
        })
}

/// Every field non-zero and distinct from every other, so a sum that drops,
/// swaps or takes the maximum of a count shows in the field it moved.
fn counters(base: u64) -> RasterCounters {
    let mut counters = RasterCounters::default();
    counters.nodes_entered = base + 1;
    counters.cull_tests = base + 2;
    counters.chunks_recorded = base + 3;
    counters.region_passes = base + 4;
    counters.recording_cache_hits = base + 5;
    counters.recording_cache_evictions = base + 6;
    counters.memory = memory(base);
    counters.pipeline_builds = u32::try_from(base + 8).expect("a small test count");
    counters.glyph_atlas_occupancy_permille = u16::try_from(base + 9).expect("a small test count");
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
        .bind_group_creations(base + 26)
        .uploaded_bytes(base + 27)
        .copied_bytes(base + 28)
        .resolved_bytes(base + 29);
    counters.ktx2_levels_decoded = base + 19;
    counters.ktx2_images_refused = base + 20;
    counters.chunks_left_out = base + 21;
    counters.first_left_out = Some(left_out(base));
    counters.color_glyphs_unplaced = base + 22;
    counters.scene3d_viewports_clamped = base + 23;
    counters.svg_glyphs_drawn_as_fallback = base + 24;
    counters.dashed_strokes_drawn_solid = base + 25;
    counters.shader_images_missing = base + 26;
    counters.phases = phases(base);
    counters
}

/// Every step timed and distinct from every other.
fn phases(base: u64) -> RasterPhases {
    let mut phases = RasterPhases::default();
    phases.plan = PhaseTime::Micros(base + 30);
    phases.record = PhaseTime::Micros(base + 31);
    phases.lower = PhaseTime::Micros(base + 32);
    phases.replay = PhaseTime::Micros(base + 33);
    phases.blit = PhaseTime::Micros(base + 34);
    phases.overlay = PhaseTime::Micros(base + 35);
    phases.submit = PhaseTime::Micros(base + 36);
    phases.present = PhaseTime::Micros(base + 37);
    phases
}

/// A left-out region told apart by `base`.
fn left_out(base: u64) -> LeftOut {
    let at = i32::try_from(base).expect("a small test count");
    LeftOut::new(
        LayerFault::Geometry,
        Rect::from_min_max(Point::new(at, at), Point::new(at + 1, at + 1)),
    )
}

#[test]
fn a_sum_adds_each_count_and_keeps_the_higher_level() {
    let mut sum = counters(100);
    sum += counters(0);

    let mut expected = RasterCounters::default();
    expected.nodes_entered = 101 + 1;
    expected.cull_tests = 102 + 2;
    expected.chunks_recorded = 103 + 3;
    expected.region_passes = 104 + 4;
    expected.recording_cache_hits = 105 + 5;
    expected.recording_cache_evictions = 106 + 6;
    // A snapshot: the later of the two, not their sum.
    expected.memory = memory(0);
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
        .bind_group_creations(126 + 26)
        .uploaded_bytes(127 + 27)
        .copied_bytes(128 + 28)
        .resolved_bytes(129 + 29);
    expected.ktx2_levels_decoded = 119 + 19;
    expected.ktx2_images_refused = 120 + 20;
    expected.chunks_left_out = 121 + 21;
    // The first region left out: the earlier side's, not the later one's.
    expected.first_left_out = Some(left_out(100));
    expected.color_glyphs_unplaced = 122 + 22;
    expected.scene3d_viewports_clamped = 123 + 23;
    expected.svg_glyphs_drawn_as_fallback = 124 + 24;
    expected.dashed_strokes_drawn_solid = 125 + 25;
    expected.shader_images_missing = 126 + 26;
    let mut expected_phases = RasterPhases::default();
    expected_phases.plan = PhaseTime::Micros(130 + 30);
    expected_phases.record = PhaseTime::Micros(131 + 31);
    expected_phases.lower = PhaseTime::Micros(132 + 32);
    expected_phases.replay = PhaseTime::Micros(133 + 33);
    expected_phases.blit = PhaseTime::Micros(134 + 34);
    expected_phases.overlay = PhaseTime::Micros(135 + 35);
    expected_phases.submit = PhaseTime::Micros(136 + 36);
    expected_phases.present = PhaseTime::Micros(137 + 37);
    expected.phases = expected_phases;
    assert_eq!(sum, expected);

    // A side with none takes the other's first.
    let mut none_first = RasterCounters::default();
    none_first += counters(7);
    assert_eq!(none_first.first_left_out, Some(left_out(7)));

    // The level is the higher of the two whichever side holds it.
    let mut lower_first = counters(0);
    lower_first += counters(100);
    assert_eq!(lower_first.memory, memory(100));
    assert_eq!(
        lower_first.memory.holder(MemoryHolderKind::SceneMeshes),
        100 + 30 + 10
    );
    assert_eq!(lower_first.glyph_atlas_occupancy_permille, 109);
    assert_eq!(lower_first.texture_atlas_occupancy_permille, 110);

    // A later report that took no snapshot leaves the earlier one: a fold
    // never publishes zeros for memory the ledger holds.
    let mut unmeasured_later = counters(100);
    unmeasured_later += RasterCounters::default();
    assert_eq!(unmeasured_later.memory, memory(100));
}

#[test]
fn a_sum_saturates_every_count() {
    let mut full = RasterCounters::default();
    full.nodes_entered = u64::MAX;
    full.cull_tests = u64::MAX;
    full.chunks_recorded = u64::MAX;
    full.region_passes = u64::MAX;
    full.recording_cache_hits = u64::MAX;
    full.recording_cache_evictions = u64::MAX;
    full.pipeline_builds = u32::MAX;
    full.ktx2_levels_decoded = u64::MAX;
    full.ktx2_images_refused = u64::MAX;
    full.color_glyphs_unplaced = u64::MAX;
    full.svg_glyphs_drawn_as_fallback = u64::MAX;
    full.dashed_strokes_drawn_solid = u64::MAX;
    full.inbox_wait_us = u64::MAX;
    full.raster_cpu_us = u64::MAX;
    full.chunks_left_out = u64::MAX;
    full.gpu = GpuWork::default()
        .render_passes(u64::MAX)
        .pipeline_binds(u64::MAX)
        .bind_group_binds(u64::MAX)
        .draws(u64::MAX)
        .texture_copies(u64::MAX)
        .clip_masks(u64::MAX)
        .multisample_passes(u64::MAX)
        .sample_downgrades(u64::MAX)
        .texture_creations(u64::MAX)
        .bind_group_creations(u64::MAX)
        .uploaded_bytes(u64::MAX)
        .copied_bytes(u64::MAX)
        .resolved_bytes(u64::MAX);
    let mut sum = full;
    sum += counters(0);
    assert_eq!(sum.nodes_entered, u64::MAX);
    assert_eq!(sum.cull_tests, u64::MAX);
    assert_eq!(sum.chunks_recorded, u64::MAX);
    assert_eq!(sum.region_passes, u64::MAX);
    assert_eq!(sum.recording_cache_hits, u64::MAX);
    assert_eq!(sum.recording_cache_evictions, u64::MAX);
    assert_eq!(sum.pipeline_builds, u32::MAX);
    assert_eq!(sum.ktx2_levels_decoded, u64::MAX);
    assert_eq!(sum.ktx2_images_refused, u64::MAX);
    assert_eq!(sum.color_glyphs_unplaced, u64::MAX);
    assert_eq!(sum.svg_glyphs_drawn_as_fallback, u64::MAX);
    assert_eq!(sum.dashed_strokes_drawn_solid, u64::MAX);
    assert_eq!(sum.inbox_wait_us, u64::MAX);
    assert_eq!(sum.raster_cpu_us, u64::MAX);
    assert_eq!(sum.chunks_left_out, u64::MAX);
    assert_eq!(sum.gpu, full.gpu);

    let mut full_phase = PhaseTime::Micros(u64::MAX);
    full_phase += PhaseTime::Micros(1);
    assert_eq!(full_phase, PhaseTime::Micros(u64::MAX));
}

/// A step neither side ran stays not run in the sum: two passes of a frame
/// that both skipped the blit report no blit, not a blit of zero
/// microseconds. A step one side ran keeps that side's time, and a step of
/// zero microseconds is a time, kept apart from one not run.
#[test]
fn raster_phases_add_keeps_not_run_distinct_from_zero() {
    let cases = [
        (PhaseTime::NotRun, PhaseTime::NotRun, PhaseTime::NotRun),
        (
            PhaseTime::NotRun,
            PhaseTime::Micros(7),
            PhaseTime::Micros(7),
        ),
        (
            PhaseTime::Micros(7),
            PhaseTime::NotRun,
            PhaseTime::Micros(7),
        ),
        (
            PhaseTime::Micros(0),
            PhaseTime::NotRun,
            PhaseTime::Micros(0),
        ),
        (
            PhaseTime::Micros(3),
            PhaseTime::Micros(4),
            PhaseTime::Micros(7),
        ),
    ];
    for (left, right, sum) in cases {
        let mut summed = left;
        summed += right;
        assert_eq!(summed, sum, "{left:?} + {right:?}");
    }
    assert_ne!(PhaseTime::Micros(0), PhaseTime::NotRun);
    assert_eq!(PhaseTime::NotRun.micros(), None);
    assert_eq!(PhaseTime::Micros(0).micros(), Some(0));

    // An offscreen frame's record, summed with another's.
    let mut offscreen = RasterPhases::default();
    offscreen.record = PhaseTime::Micros(5);
    let mut sum = offscreen;
    sum += offscreen;
    assert_eq!(sum.record, PhaseTime::Micros(10));
    assert_eq!(sum.plan, PhaseTime::NotRun);
    assert_eq!(sum.present, PhaseTime::NotRun);
    assert_eq!(sum.total_micros(), 10);
}

#[test]
fn raster_phases_work_micros_excludes_present_and_preserves_none() {
    let empty = RasterPhases::default();
    assert_eq!(empty.work_micros(), None);

    let mut present_only = RasterPhases::default();
    present_only.present = PhaseTime::Micros(16_000);
    assert_eq!(present_only.work_micros(), None);

    let mut zero_work = RasterPhases::default();
    zero_work.record = PhaseTime::Micros(0);
    assert_eq!(zero_work.work_micros(), Some(0));

    let mut full = RasterPhases::default();
    full.plan = PhaseTime::Micros(100);
    full.record = PhaseTime::Micros(200);
    full.submit = PhaseTime::Micros(50);
    full.present = PhaseTime::Micros(14_000);
    assert_eq!(full.work_micros(), Some(350));

    let mut saturated = RasterPhases::default();
    saturated.plan = PhaseTime::Micros(u64::MAX);
    saturated.record = PhaseTime::Micros(1);
    assert_eq!(saturated.work_micros(), Some(u64::MAX));
}
