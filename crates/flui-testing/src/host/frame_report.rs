//! A frame and what it did: [`HeadlessHost::pump_reported`], the one count of a frame's work that
//! a perf scenario's baseline holds, whichever harness ran the frame.

use std::time::Duration;

use super::HeadlessHost;
use crate::FrameReport;

impl HeadlessHost {
    /// Run one frame `dt` after the last, as [`pump`](Self::pump) does, and report what it did:
    /// the difference of the window's [totals](super::work_totals::WorkTotals) across the pump,
    /// so every build pass of the frame, its pipeline phases, its probes and what its scene patch
    /// cost. Counts, not timings, so a perf scenario compares them exactly against a checked-in
    /// baseline.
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
        let Some(before) = self.work_totals() else {
            let _outcome = self.pump(dt);
            return;
        };
        let settled_before = self.latest_frame_id();
        let _outcome = self.pump(dt);
        if let Some(after) = self.work_totals() {
            after.report_since_into(&before, report);
        }
        self.report_settled_raster(settled_before, report);
    }

    /// The id of the last frame the window's runtime settled, `None` before its first.
    fn latest_frame_id(&self) -> Option<flui_scheduler::FrameId> {
        let runtime = self.try_ui_runtime()?;
        runtime
            .latest_frame_snapshot(runtime.presentation_id())
            .map(|snapshot| snapshot.frame_id)
    }

    /// Copy the raster counters and GPU time of the frame the pump settled onto `report`: none
    /// when no frame settled after `settled_before`, so a report never carries an earlier
    /// frame's raster work.
    fn report_settled_raster(
        &self,
        settled_before: Option<flui_scheduler::FrameId>,
        report: &mut FrameReport,
    ) {
        let Some(runtime) = self.try_ui_runtime() else {
            return;
        };
        if let Some(snapshot) = runtime.latest_frame_snapshot(runtime.presentation_id())
            && Some(snapshot.frame_id) != settled_before
        {
            report.record_snapshot(&snapshot);
        }
    }
}
