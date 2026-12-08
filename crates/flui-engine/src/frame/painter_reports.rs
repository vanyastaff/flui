//! What a committed frame reports of the painter's context-wide work: the
//! pipelines compiled on the frame path and the recordings the cache evicted.
//!
//! That work belongs to the painter every slot of a context shares, not to the
//! frame that happened to run when it was done, so one record per context
//! keeps it: totals that only grow, and the totals the previous report
//! counted. A report is made only for a committed frame whose counters the
//! executor delivers (`PresentOutcome::delivers_counters`), so the baseline
//! moves only when a report reaches its owner; a frame that fails or
//! unwinds, one whose re-present was not shown and a scene lent outside the
//! frames report nothing, and their work is in the next report.

use flui_foundation::RasterCounters;

use crate::painter::FramePainter;

/// Counts of a painter's context-wide work.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct PainterCounts {
    pipeline_builds: u64,
    recording_cache_evictions: u64,
}

impl PainterCounts {
    /// The work counted here and not in `earlier`.
    fn since(self, earlier: Self) -> Self {
        Self {
            pipeline_builds: self.pipeline_builds.saturating_sub(earlier.pipeline_builds),
            recording_cache_evictions: self
                .recording_cache_evictions
                .saturating_sub(earlier.recording_cache_evictions),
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
    /// totals, and answers the bytes its recording cache holds now. Called
    /// before a report and before a painter whose frame unwound is dropped,
    /// whose recording cache goes with it.
    pub(crate) fn gather(&mut self, painter: &mut FramePainter) -> u64 {
        let pipeline_builds = painter.take_pipeline_builds();
        let (evictions, bytes) = painter.take_recording_cache_counts();
        self.totals.pipeline_builds = self
            .totals
            .pipeline_builds
            .saturating_add(u64::from(pipeline_builds));
        self.totals.recording_cache_evictions = self
            .totals
            .recording_cache_evictions
            .saturating_add(evictions);
        bytes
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
        let bytes = self.gather(painter);
        let since = self.totals.since(self.reported);
        recorded.pipeline_builds = u32::try_from(since.pipeline_builds).unwrap_or(u32::MAX);
        recorded.recording_cache_evictions = since.recording_cache_evictions;
        recorded.recording_cache_bytes = bytes;
        let (glyph, texture) = painter.atlas_occupancies_permille();
        recorded.glyph_atlas_occupancy_permille = glyph;
        recorded.texture_atlas_occupancy_permille = texture;
        tracing::trace!(
            pipeline_builds = recorded.pipeline_builds,
            recording_cache_evictions = recorded.recording_cache_evictions,
            recording_cache_bytes = recorded.recording_cache_bytes,
            glyph_atlas_permille = glyph,
            texture_atlas_permille = texture,
            "frame reported"
        );
        // Moved last: a subscriber that panics above leaves the work to the
        // next report.
        self.reported = self.totals;
        recorded
    }
}
