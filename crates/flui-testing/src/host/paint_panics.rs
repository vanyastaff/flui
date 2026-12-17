//! The paint panics a host's UI runtime reported, kept until a test takes them or the host
//! raises the first (ADR-0478 §5): a paint panic presents its frame, so without this a test
//! would pass over a render object that drew nothing but its error fill.

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::RenderId;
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
pub(crate) struct KeptPaintPanics(Rc<RefCell<Vec<PaintPanicSeen>>>);

impl KeptPaintPanics {
    /// Keeps `report` when it is a paint panic.
    pub(crate) fn keep(&self, report: &FrameFailureReport) {
        if let FrameFailureKind::PaintPanic {
            render_object,
            render_id,
            site,
            message,
            ..
        } = &report.kind
        {
            self.0.borrow_mut().push(PaintPanicSeen {
                render_object,
                render_id: *render_id,
                site: *site,
                message: message.to_string(),
            });
        }
    }

    /// Every report kept, oldest first; none is kept after.
    pub(crate) fn take(&self) -> Vec<PaintPanicSeen> {
        std::mem::take(&mut *self.0.borrow_mut())
    }

    /// Panics with the first report kept, forgetting every one, when any is kept.
    #[track_caller]
    pub(crate) fn raise_first(&self) {
        let first = self.0.borrow_mut().drain(..).next();
        if let Some(first) = first {
            panic!(
                "{first}; a test that expects it takes it with `take_paint_panics` before the \
                 next pump"
            );
        }
    }
}
