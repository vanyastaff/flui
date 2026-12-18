//! What a committed frame reports of the painter's context-wide work: the
//! pipelines compiled on the frame path, the recordings the cache evicted,
//! the `KTX2` levels the texture cache decoded and the images it refused,
//! and the colour glyphs at rest drawn from their field image because the
//! glyph atlas could not place their device-size image.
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
//! [`WindowReport::of`] decides what a window frame reports, for
//! `GpuContext::draw_window` and the headless capture alike.

use flui_foundation::RasterCounters;

use crate::executor::PresentOutcome;
use crate::painter::FramePainter;

/// What drew a window frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowFrame {
    /// One of the window's frames, which the executor settles.
    Managed,
    /// A scene lent outside the window's frames, which no settlement carries.
    Lent,
}

/// What a window frame that returned hands the executor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::large_enum_variant,
    reason = "one report lives on the stack per frame; boxing the counters would allocate on every frame (ADR-0328)"
)]
pub(crate) enum WindowReport {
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

impl WindowReport {
    /// The report of a window frame of `frame` that ended in `outcome`, its
    /// committed passes having done `recorded` (`None` when none committed).
    pub(crate) fn of(
        frame: WindowFrame,
        outcome: PresentOutcome,
        recorded: Option<&RasterCounters>,
    ) -> Self {
        match frame {
            WindowFrame::Lent => Self::Withheld,
            WindowFrame::Managed if !outcome.delivers_counters() => Self::Withheld,
            WindowFrame::Managed => {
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

    /// The counters a window frame hands the executor, as `decided`: none
    /// for a withheld report, no work for an empty one (the baseline stays)
    /// with the memory the engine holds now, a level and not work, and for
    /// a committed frame its report, which moves the baseline.
    pub(crate) fn deliver(
        &mut self,
        painter: &mut FramePainter,
        decided: &WindowReport,
    ) -> Option<RasterCounters> {
        match decided {
            WindowReport::Withheld => None,
            WindowReport::Empty => {
                let mut empty = RasterCounters::default();
                empty.memory = painter.memory_snapshot();
                Some(empty)
            }
            WindowReport::Committed(recorded) => Some(self.report(painter, *recorded)),
        }
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::RasterCounters;

    use super::{WindowFrame, WindowReport};
    use crate::executor::PresentOutcome;

    /// Every frame kind, outcome and committed-or-not pass: only a delivered
    /// frame of the window reports, a committed one with what it did and a
    /// skipped one empty; a lent scene and an undelivered frame withhold.
    ///
    /// Red-check: drop the `delivers_counters` arm and the `NotShown` rows
    /// report; report a lent scene and its rows do; map a frame with no
    /// committed pass to `Committed` and the skipped rows move the baseline.
    #[test]
    fn a_window_frame_reports_only_when_its_counters_are_delivered() {
        let mut recorded = RasterCounters::default();
        recorded.nodes_entered = 3;
        let committed = WindowReport::Committed(recorded);
        let rows = [
            (
                WindowFrame::Managed,
                PresentOutcome::Presented,
                Some(recorded),
                committed,
            ),
            (
                WindowFrame::Managed,
                PresentOutcome::Presented,
                None,
                WindowReport::Empty,
            ),
            (
                WindowFrame::Managed,
                PresentOutcome::NoDamage,
                Some(recorded),
                committed,
            ),
            (
                WindowFrame::Managed,
                PresentOutcome::NoDamage,
                None,
                WindowReport::Empty,
            ),
            (
                WindowFrame::Managed,
                PresentOutcome::NotShown,
                Some(recorded),
                WindowReport::Withheld,
            ),
            (
                WindowFrame::Managed,
                PresentOutcome::NotShown,
                None,
                WindowReport::Withheld,
            ),
            (
                WindowFrame::Lent,
                PresentOutcome::Presented,
                Some(recorded),
                WindowReport::Withheld,
            ),
            (
                WindowFrame::Lent,
                PresentOutcome::Presented,
                None,
                WindowReport::Withheld,
            ),
            (
                WindowFrame::Lent,
                PresentOutcome::NoDamage,
                Some(recorded),
                WindowReport::Withheld,
            ),
            (
                WindowFrame::Lent,
                PresentOutcome::NoDamage,
                None,
                WindowReport::Withheld,
            ),
            (
                WindowFrame::Lent,
                PresentOutcome::NotShown,
                Some(recorded),
                WindowReport::Withheld,
            ),
            (
                WindowFrame::Lent,
                PresentOutcome::NotShown,
                None,
                WindowReport::Withheld,
            ),
        ];
        for (frame, outcome, passes, expected) in rows {
            assert_eq!(
                WindowReport::of(frame, outcome, passes.as_ref()),
                expected,
                "{frame:?} {outcome:?} {passes:?}"
            );
        }
    }
}
