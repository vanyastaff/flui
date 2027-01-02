//! The paint panics a host's UI runtime reported, kept until a test takes them or the host
//! raises the first (ADR-0478 §5): a paint panic presents its frame, so without this a test
//! would pass over a render object that drew nothing but its error fill.

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::RenderId;
use flui_rendering::pipeline::PAINT_PANIC_REPORT_BOUND;
use flui_runtime::frame_failure::{FrameFailureKind, FrameFailureReport, PaintPanicSite};

/// A render object's paint that panicked in a frame of the host, as a test takes it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PaintPanicSeen {
    /// `Inspect::kind` of the render object.
    pub render_object: &'static str,
    /// The render object, as its pipeline names it.
    pub render_id: RenderId,
    /// Where in the paint pass it panicked.
    pub site: PaintPanicSite,
    /// The panic's text; the host keeps it verbatim, and a payload that is not a string reads as
    /// [`flui_foundation::diagnostics::REDACTED_VALUE`].
    pub message: String,
}

impl std::fmt::Display for PaintPanicSeen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "render object {} ({:?}) panicked in {}: {}",
            self.render_object, self.render_id, self.site, self.message
        )
    }
}

/// The reports not yet taken, shared with the host's frame-failure handler.
#[derive(Debug, Clone, Default)]
pub(crate) struct KeptPaintPanics(Rc<RefCell<PaintPanicReports>>);

/// At most [`PAINT_PANIC_REPORT_BOUND`] reports, and a count of those past it.
#[derive(Debug, Default)]
struct PaintPanicReports {
    reports: Vec<PaintPanicSeen>,
    /// The reports past the bound, those the pipeline counted past its own bound included.
    unreported: u64,
}

impl KeptPaintPanics {
    /// Keeps `report` when it is a paint panic, or counts it past the bound: the frames of one
    /// verb keep sixteen texts however many render objects fail in them.
    pub(crate) fn keep(&self, report: &FrameFailureReport) {
        if let FrameFailureKind::PaintPanic {
            render_object,
            render_id,
            site,
            message,
            unreported,
            ..
        } = &report.kind
        {
            let mut paint_panic_reports = self.0.borrow_mut();
            paint_panic_reports.unreported = paint_panic_reports
                .unreported
                .saturating_add(u64::from(*unreported));
            if paint_panic_reports.reports.len() < PAINT_PANIC_REPORT_BOUND {
                paint_panic_reports.reports.push(PaintPanicSeen {
                    render_object,
                    render_id: *render_id,
                    site: *site,
                    message: message.to_string(),
                });
            } else {
                paint_panic_reports.unreported = paint_panic_reports.unreported.saturating_add(1);
            }
        }
    }

    /// Every report kept, oldest first; none is kept after, and the count past the bound
    /// starts again.
    pub(crate) fn take(&self) -> Vec<PaintPanicSeen> {
        let mut paint_panic_reports = self.0.borrow_mut();
        paint_panic_reports.unreported = 0;
        std::mem::take(&mut paint_panic_reports.reports)
    }

    /// Panics with the first report kept, and the count of the others, forgetting every one,
    /// when any is kept.
    #[track_caller]
    pub(crate) fn raise_first(&self) {
        let (first, others) = {
            let mut paint_panic_reports = self.0.borrow_mut();
            let mut reports = std::mem::take(&mut paint_panic_reports.reports).into_iter();
            let first = reports.next();
            let others = (reports.len() as u64)
                .saturating_add(std::mem::take(&mut paint_panic_reports.unreported));
            (first, others)
        };
        if let Some(first) = first {
            panic!(
                "{first} (and {others} more render objects whose paint panicked); a test that \
                 expects it takes it with `take_paint_panics` before the next pump"
            );
        }
    }
}
