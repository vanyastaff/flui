//! The operating system's drag sessions as a headless window plays them.

#[cfg(doc)]
use super::HeadlessWindow;

use std::cell::{Cell, RefCell};

use flui_platform::transfer::data::{RepresentationDescriptor, TransferActions};
use flui_platform::transfer::drag::{
    DragError, OsDragEnd, OsDragEndHook, OsDragParts, OsDragRequest, OsDragStart,
    PlatformDragSource,
};
use flui_platform::{Unsupported, UnsupportedReason};

/// The operating system's drag sessions as a [`HeadlessWindow`] plays them: a
/// modal session that ends inside its start, as Win32's `DoDragDrop` does,
/// the way a test chose with [`end_with`](Self::end_with). Until a test
/// chooses, the OS refuses every session and the drag stays in its window.
/// [`start_with_the_drag`](Self::start_with_the_drag) plays the iOS and web kind instead.
#[derive(Default)]
pub struct HeadlessOsDrags {
    end: Cell<Option<OsDragEnd>>,
    started: RefCell<Vec<StartedOsDrag>>,
    at_start: Cell<bool>,
    running: RefCell<Vec<OsDragEndHook>>,
}

impl std::fmt::Debug for HeadlessOsDrags {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeadlessOsDrags")
            .field("end", &self.end)
            .field("at_start", &self.at_start)
            .field("started", &self.started)
            .field("running", &self.running.borrow().len())
            .finish_non_exhaustive()
    }
}

/// What one escalated drag asked the OS for.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct StartedOsDrag {
    /// What the session offers, ending with its identity.
    pub representations: Vec<RepresentationDescriptor>,
    /// The actions it advertises.
    pub allowed: TransferActions,
}

impl HeadlessOsDrags {
    /// End every later session with `end`, as a user dropping it on another
    /// application (or cancelling) would.
    pub fn end_with(&self, end: OsDragEnd) {
        self.end.set(Some(end));
    }

    /// Take over every later drag as it starts, as iOS and a browser do, and keep it running until
    /// [`finish`](Self::finish).
    pub fn start_with_the_drag(&self) {
        self.end.set(None);
        self.at_start.set(true);
    }

    /// End every running session with `end`.
    pub fn finish(&self, end: OsDragEnd) {
        for on_end in self.running.take() {
            on_end(end);
        }
    }

    /// Every session started, in order.
    #[must_use]
    pub fn started(&self) -> Vec<StartedOsDrag> {
        self.started.borrow().clone()
    }
}

impl PlatformDragSource for HeadlessOsDrags {
    fn start_timing(&self) -> OsDragStart {
        if self.at_start.get() {
            OsDragStart::AtStart { eager_data: false }
        } else {
            OsDragStart::OnLeavingWindow
        }
    }

    fn start(&self, request: OsDragRequest) -> Result<(), DragError> {
        let end = self.end.get();
        if end.is_none() && !self.at_start.get() {
            return Err(DragError::Unsupported(Unsupported::new(
                UnsupportedReason::NotRegistered,
            )));
        }
        let OsDragParts { terms, on_end, .. } = request.into_parts();
        let allowed = terms.allowed();
        self.started.borrow_mut().push(StartedOsDrag {
            representations: terms.into_representations(),
            allowed,
        });
        match end {
            Some(end) => on_end(end),
            None => self.running.borrow_mut().push(on_end),
        }
        Ok(())
    }
}
