//! The panics of removed views' and render objects' destructors, kept until a test takes them or
//! the host raises the first (ADR-0541 §4): they run once the frame is out and fail none, so
//! without this a test would pass over them.

use std::cell::RefCell;
use std::rc::Rc;

use flui_runtime::frame_failure::{FrameFailureKind, FrameFailureReport};

/// The most reports kept between two takes.
const KEPT: usize = 16;

/// The destructor of a removed view or render object that panicked, as a test takes it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DestructorPanicSeen {
    /// The type of the view, or `Inspect::kind` of the render object.
    pub destroyed: &'static str,
    /// The panic's text; the host keeps it verbatim, and a payload that is not a string reads as
    /// [`flui_foundation::diagnostics::REDACTED_VALUE`].
    pub message: String,
}

impl std::fmt::Display for DestructorPanicSeen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the destructor of a removed {} panicked: {}",
            self.destroyed, self.message
        )
    }
}

/// The reports not yet taken, oldest first, shared with the host's frame-failure handler.
#[derive(Debug, Clone, Default)]
pub(crate) struct KeptDestructorPanics(Rc<RefCell<Vec<DestructorPanicSeen>>>);

impl KeptDestructorPanics {
    /// Keeps `report` when it is a destructor's panic and fewer than [`KEPT`] wait.
    pub(crate) fn keep(&self, report: &FrameFailureReport) {
        if let FrameFailureKind::DestructorPanic {
            destroyed, message, ..
        } = &report.kind
        {
            let mut kept = self.0.borrow_mut();
            if kept.len() < KEPT {
                kept.push(DestructorPanicSeen {
                    destroyed,
                    message: message.to_string(),
                });
            }
        }
    }

    pub(crate) fn take(&self) -> Vec<DestructorPanicSeen> {
        self.0.take()
    }

    /// Panics with the first report kept, forgetting every one, when any is kept.
    #[track_caller]
    pub(crate) fn raise_first(&self) {
        if let Some(first) = self.take().into_iter().next() {
            panic!(
                "{first}; a test that expects it takes it with `take_destructor_panics` before \
                 the next pump"
            );
        }
    }
}
