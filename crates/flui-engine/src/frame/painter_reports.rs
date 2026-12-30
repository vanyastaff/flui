//! What a committed frame reports of the painter's context-wide work: the
//! pipelines compiled on the frame path, the recordings the cache evicted,
//! the `KTX2` levels the texture cache decoded and the images it refused,
//! the colour glyphs at rest drawn from their field image because the
//! glyph atlas could not place their device-size image, and the `SVG `
//! glyphs drawn as their outline.
//!
//! That work belongs to the painter every slot of a context shares, not to the
//! frame that happened to run when it was done, so one record per context
//! keeps it: totals that only grow, and the totals the previous report
//! counted. A report is made only for a committed frame whose counters the
//! executor delivers on the frame's settlement
//! (`PresentOutcome::delivers_counters`), and making it moves the baseline: a
//! frame that fails or unwinds, one whose re-present was not shown, a skipped
//! frame and a scene lent outside the frames report none of the work, which
//! is in the next report. A settlement its window never drains (the window
//! closed first) loses the work of the report it carried.
//!
//! [`SlotReport::of`] decides what a slot's frame reports, for every frame
//! `GpuContext::draw_slot` runs and for the crate's retained capture.

use flui_foundation::RasterCounters;

use super::outcome::PresentOutcome;
use crate::painter::FramePainter;

/// What drew a slot's frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SlotFrame {
    /// One of the slot's frames or ticks, which the executor settles, or a
    /// headless capture.
    Managed,
    /// A scene lent to a window outside its frames, which no settlement
    /// carries.
    Lent,
}

/// What a slot's frame that returned hands the executor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::large_enum_variant,
    reason = "one report lives on the stack per frame; boxing the counters would allocate on every frame (ADR-0328)"
)]
pub(crate) enum SlotReport {
    /// No report: a lent scene, or a frame whose counters the executor does
    /// not deliver. The painter's work waits for the next report.
    Withheld,
    /// A delivered frame that committed no pass (a skipped frame): it reports
    /// that it drew nothing, and the painter's work waits.
    Empty,
    /// A delivered frame of which a pass committed: what its passes did, to
    /// which the report adds the painter's work since the previous report.
    Committed(RasterCounters),
}

impl SlotReport {
    /// The report of a slot's frame of `frame` that ended in `outcome`, its
    /// committed passes having done `recorded` (`None` when none committed).
    pub(crate) fn of(
        frame: SlotFrame,
        outcome: PresentOutcome,
        recorded: Option<&RasterCounters>,
    ) -> Self {
        match frame {
            SlotFrame::Lent => Self::Withheld,
            SlotFrame::Managed if !outcome.delivers_counters() => Self::Withheld,
            SlotFrame::Managed => {
                recorded.map_or(Self::Empty, |recorded| Self::Committed(*recorded))
            }
        }
    }
}

/// Counts of a painter's context-wide work.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct PainterCounts {
    pipeline_builds: u64,
    recording_cache_evictions: u64,
    ktx2_levels_decoded: u64,
    ktx2_images_refused: u64,
    color_glyphs_unplaced: u64,
    svg_glyphs_drawn_as_fallback: u64,
    dashed_strokes_drawn_solid: u64,
    scene3d_viewports_clamped: u64,
    shader_images_missing: u64,
}

impl PainterCounts {
    /// The work counted here and not in `earlier`.
    fn since(self, earlier: Self) -> Self {
        Self {
            pipeline_builds: self.pipeline_builds.saturating_sub(earlier.pipeline_builds),
            recording_cache_evictions: self
                .recording_cache_evictions
                .saturating_sub(earlier.recording_cache_evictions),
            ktx2_levels_decoded: self
                .ktx2_levels_decoded
                .saturating_sub(earlier.ktx2_levels_decoded),
            ktx2_images_refused: self
                .ktx2_images_refused
                .saturating_sub(earlier.ktx2_images_refused),
            color_glyphs_unplaced: self
                .color_glyphs_unplaced
                .saturating_sub(earlier.color_glyphs_unplaced),
            svg_glyphs_drawn_as_fallback: self
                .svg_glyphs_drawn_as_fallback
                .saturating_sub(earlier.svg_glyphs_drawn_as_fallback),
            dashed_strokes_drawn_solid: self
                .dashed_strokes_drawn_solid
                .saturating_sub(earlier.dashed_strokes_drawn_solid),
            scene3d_viewports_clamped: self
                .scene3d_viewports_clamped
                .saturating_sub(earlier.scene3d_viewports_clamped),
            shader_images_missing: self
                .shader_images_missing
                .saturating_sub(earlier.shader_images_missing),
        }
    }
}

/// One GPU context's record of its painter's work and of what its reports
/// counted of it.
///
/// The painter counts its work until [`Self::gather`] takes it into
/// `totals`, which only grow; nothing else takes the painter's counts. A
/// device rebuild drops the record with the painter, so the new device's
/// first report counts none of the lost device's work.
#[derive(Debug, Default)]
pub(crate) struct PainterReports {
    /// Every piece of work gathered from the context's painters.
    totals: PainterCounts,
    /// `totals` when the previous committed report was made.
    reported: PainterCounts,
}

impl PainterReports {
    /// Takes what `painter` counted since it was last gathered into the
    /// totals. Called before a report and before a painter whose frame
    /// unwound is dropped, whose recording cache goes with it.
    pub(crate) fn gather(&mut self, painter: &mut FramePainter) {
        let pipeline_builds = painter.take_pipeline_builds();
        let evictions = painter.take_recording_cache_evictions();
        let ktx2 = painter.take_ktx2_work();
        self.totals.pipeline_builds = self
            .totals
            .pipeline_builds
            .saturating_add(u64::from(pipeline_builds));
        self.totals.recording_cache_evictions = self
            .totals
            .recording_cache_evictions
            .saturating_add(evictions);
        self.totals.ktx2_levels_decoded = self
            .totals
            .ktx2_levels_decoded
            .saturating_add(ktx2.levels_decoded);
        self.totals.ktx2_images_refused = self
            .totals
            .ktx2_images_refused
            .saturating_add(ktx2.images_refused);
        self.totals.color_glyphs_unplaced = self
            .totals
            .color_glyphs_unplaced
            .saturating_add(painter.take_color_glyphs_unplaced());
        self.totals.svg_glyphs_drawn_as_fallback = self
            .totals
            .svg_glyphs_drawn_as_fallback
            .saturating_add(painter.take_svg_glyphs_drawn_as_fallback());
        self.totals.dashed_strokes_drawn_solid = self
            .totals
            .dashed_strokes_drawn_solid
            .saturating_add(painter.take_dashed_strokes_drawn_solid());
        self.totals.scene3d_viewports_clamped = self
            .totals
            .scene3d_viewports_clamped
            .saturating_add(painter.take_scene3d_viewports_clamped());
        self.totals.shader_images_missing = self
            .totals
            .shader_images_missing
            .saturating_add(painter.take_shader_images_missing());
    }

    /// Adds `builds` pipelines a frame built outside the painter (the
    /// presentation blit's) to the totals the next report counts.
    pub(crate) fn count_pipeline_builds(&mut self, builds: u32) {
        self.totals.pipeline_builds = self
            .totals
            .pipeline_builds
            .saturating_add(u64::from(builds));
    }

    /// The report of a frame that committed: `recorded` (what its walk,
    /// recording and encoding did) with the painter's work since the
    /// previous committed report on this context, from any slot, and the
    /// levels the painter holds now (the cache's bytes, the atlases'
    /// occupancy).
    pub(crate) fn report(
        &mut self,
        painter: &mut FramePainter,
        mut recorded: RasterCounters,
    ) -> RasterCounters {
        self.gather(painter);
        let since = self.totals.since(self.reported);
        recorded.pipeline_builds = u32::try_from(since.pipeline_builds).unwrap_or(u32::MAX);
        recorded.recording_cache_evictions = since.recording_cache_evictions;
        recorded.ktx2_levels_decoded = since.ktx2_levels_decoded;
        recorded.ktx2_images_refused = since.ktx2_images_refused;
        recorded.color_glyphs_unplaced = since.color_glyphs_unplaced;
        recorded.svg_glyphs_drawn_as_fallback = since.svg_glyphs_drawn_as_fallback;
        recorded.dashed_strokes_drawn_solid = since.dashed_strokes_drawn_solid;
        recorded.scene3d_viewports_clamped = since.scene3d_viewports_clamped;
        recorded.shader_images_missing = since.shader_images_missing;
        recorded.memory = painter.memory_snapshot();
        let (glyph, texture) = painter.atlas_occupancies_permille();
        recorded.glyph_atlas_occupancy_permille = glyph;
        recorded.texture_atlas_occupancy_permille = texture;
        tracing::trace!(
            pipeline_builds = recorded.pipeline_builds,
            recording_cache_evictions = recorded.recording_cache_evictions,
            memory_cache_bytes = recorded.memory.cache,
            memory_transient_bytes = recorded.memory.transient,
            glyph_atlas_permille = glyph,
            texture_atlas_permille = texture,
            "frame reported"
        );
        // Moved last: a subscriber that panics above leaves the work to the
        // next report.
        self.reported = self.totals;
        recorded
    }

    /// The counters a slot's frame hands the executor, as `decided`: none
    /// for a withheld report, no work for an empty one (the baseline stays)
    /// with the memory the engine holds now, a level and not work, and for
    /// a committed frame its report, which moves the baseline.
    pub(crate) fn deliver(
        &mut self,
        painter: &mut FramePainter,
        decided: &SlotReport,
    ) -> Option<RasterCounters> {
        match decided {
            SlotReport::Withheld => None,
            SlotReport::Empty => {
                let mut empty = RasterCounters::default();
                empty.memory = painter.memory_snapshot();
                Some(empty)
            }
            SlotReport::Committed(recorded) => Some(self.report(painter, *recorded)),
        }
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::RasterCounters;

    use super::{SlotFrame, SlotReport};
    use crate::frame::PresentOutcome;

    /// Every frame kind, outcome and committed-or-not pass: only a delivered
    /// frame of the slot reports, a committed one with what it did and a
    /// skipped one empty; a lent scene and an undelivered frame withhold.
    ///
    /// Red-check: drop the `delivers_counters` arm and the `NotShown` rows report.
    /// ```diff
    /// src/frame/painter_reports.rs
    /// -            SlotFrame::Managed if !outcome.delivers_counters() => Self::Withheld,
    /// ```
    /// Report a lent scene and its rows do.
    /// ```diff
    /// src/frame/painter_reports.rs
    /// -            SlotFrame::Lent => Self::Withheld,
    /// +            SlotFrame::Lent => recorded.map_or(Self::Empty, |recorded| Self::Committed(*recorded)),
    /// ```
    /// Map a frame with no committed pass to `Committed` and the skipped rows move the baseline.
    /// ```diff
    /// src/frame/painter_reports.rs
    /// -                recorded.map_or(Self::Empty, |recorded| Self::Committed(*recorded))
    /// +                Self::Committed(recorded.copied().unwrap_or_default())
    /// ```
    #[test]
    fn a_window_frame_reports_only_when_its_counters_are_delivered() {
        let mut recorded = RasterCounters::default();
        recorded.nodes_entered = 3;
        let committed = SlotReport::Committed(recorded);
        let rows = [
            (
                SlotFrame::Managed,
                PresentOutcome::Presented,
                Some(recorded),
                committed,
            ),
            (
                SlotFrame::Managed,
                PresentOutcome::Presented,
                None,
                SlotReport::Empty,
            ),
            (
                SlotFrame::Managed,
                PresentOutcome::NoDamage,
                Some(recorded),
                committed,
            ),
            (
                SlotFrame::Managed,
                PresentOutcome::NoDamage,
                None,
                SlotReport::Empty,
            ),
            (
                SlotFrame::Managed,
                PresentOutcome::NotShown,
                Some(recorded),
                SlotReport::Withheld,
            ),
            (
                SlotFrame::Managed,
                PresentOutcome::NotShown,
                None,
                SlotReport::Withheld,
            ),
            (
                SlotFrame::Lent,
                PresentOutcome::Presented,
                Some(recorded),
                SlotReport::Withheld,
            ),
            (
                SlotFrame::Lent,
                PresentOutcome::Presented,
                None,
                SlotReport::Withheld,
            ),
            (
                SlotFrame::Lent,
                PresentOutcome::NoDamage,
                Some(recorded),
                SlotReport::Withheld,
            ),
            (
                SlotFrame::Lent,
                PresentOutcome::NoDamage,
                None,
                SlotReport::Withheld,
            ),
            (
                SlotFrame::Lent,
                PresentOutcome::NotShown,
                Some(recorded),
                SlotReport::Withheld,
            ),
            (
                SlotFrame::Lent,
                PresentOutcome::NotShown,
                None,
                SlotReport::Withheld,
            ),
        ];
        for (frame, outcome, passes, expected) in rows {
            assert_eq!(
                SlotReport::of(frame, outcome, passes.as_ref()),
                expected,
                "{frame:?} {outcome:?} {passes:?}"
            );
        }
    }
}
