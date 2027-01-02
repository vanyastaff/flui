//! A frame and what it did: [`HeadlessHost::pump_reported`], the one count of a frame's work that
//! a perf scenario's baseline holds, whichever of the host and the tester ran the frame.

use std::time::Duration;

use super::HeadlessHost;
use crate::FrameReport;

impl HeadlessHost {
    /// Run one frame `dt` after the last, as [`pump`](Self::pump) does, and report what it did:
    /// the difference of the window's running totals across the pump,
    /// so every build pass of the frame, its pipeline phases, its probes and what its scene patch
    /// cost: counts, which a perf scenario compares exactly against a checked-in baseline. A frame
    /// the pump settled carries its raster counters and GPU time when its sink reported them
    /// ([`FrameReport::raster`], [`FrameReport::gpu_time`]); a pump that settled none carries
    /// neither.
    ///
    /// A frame in which the last window closes presents nothing, and a host whose last window
    /// closed runs no frame: each reports none.
    ///
    /// # Panics
    ///
    /// As [`pump`](Self::pump) does.
    #[must_use = "the report is what this pump adds to `pump`"]
    pub fn pump_reported(&mut self, dt: Duration) -> FrameReport {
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

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use flui_foundation::{GpuWork, RasterCounters};

    use super::super::{HeadlessHost, HeadlessWindow};

    /// A pump's report carries the raster counters of the frame that pump
    /// settled, and a pump that settled no frame carries none, not the
    /// previous frame's.
    ///
    /// Fails against a report that copies the latest snapshot whether or not
    /// the pump settled it: the idle pump reports the first frame's counters.
    #[test]
    fn a_report_carries_only_the_raster_counters_of_the_frame_its_pump_settled() {
        let mut host = HeadlessHost::new(HeadlessWindow::new(40, 24));
        host.attach(&flui_widgets::SizedBox::new(10.0, 10.0))
            .expect("root");
        let mut counters = RasterCounters::default();
        counters.nodes_entered = 3;
        counters.chunks_recorded = 2;
        counters.gpu = GpuWork::default().render_passes(1).draws(4);
        host.report_raster_counters(counters);

        let first = host.pump_reported(Duration::ZERO);
        assert_eq!(first.raster, Some(counters), "the settled frame's counters");

        let idle = host.pump_reported(Duration::ZERO);
        assert_eq!(idle.raster, None, "a pump that settled no frame");
    }
}
