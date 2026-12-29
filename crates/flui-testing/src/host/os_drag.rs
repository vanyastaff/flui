//! The operating system's drag sessions as a headless window plays them.

#[cfg(doc)]
use super::HeadlessWindow;

use std::cell::{Cell, RefCell};

use flui_foundation::geometry::Rect;
use flui_platform::transfer::data::{RepresentationDescriptor, TransferActions};
use flui_platform::transfer::drag::{
    DragError, OsDragBeginHook, OsDragEnd, OsDragEndHook, OsDragParts, OsDragRequest, OsDragStart,
    PlatformDragSource,
};
use flui_platform::{Unsupported, UnsupportedReason};

/// The operating system's drag sessions as a [`HeadlessWindow`] plays them: a
/// modal session that ends inside its start, as Win32's `DoDragDrop` does,
/// the way a test chose with [`end_with`](Self::end_with). Until a test
/// chooses, the OS refuses every session and the drag stays in its window.
/// [`start_with_the_drag`](Self::start_with_the_drag) plays the web kind instead.
pub struct HeadlessOsDrags {
    end: Cell<Option<OsDragEnd>>,
    started: RefCell<Vec<StartedOsDrag>>,
    timing: Cell<OsDragStart>,
    running: RefCell<Vec<OsDragEndHook>>,
    lifted: RefCell<Vec<OsDragBeginHook>>,
}

impl Default for HeadlessOsDrags {
    fn default() -> Self {
        Self {
            end: Cell::default(),
            started: RefCell::default(),
            timing: Cell::new(OsDragStart::OnLeavingWindow),
            running: RefCell::default(),
            lifted: RefCell::default(),
        }
    }
}

impl std::fmt::Debug for HeadlessOsDrags {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeadlessOsDrags")
            .field("end", &self.end)
            .field("timing", &self.timing.get())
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
    /// Where the item was in its window, when its source said.
    pub bounds: Option<Rect>,
}

impl HeadlessOsDrags {
    /// End every later session with `end`, as a user dropping it on another
    /// application (or cancelling) would.
    pub fn end_with(&self, end: OsDragEnd) {
        self.end.set(Some(end));
    }

    /// Take over every later drag as it starts, as a browser does, and keep it running until
    /// [`finish`](Self::finish).
    pub fn start_with_the_drag(&self) {
        self.end.set(None);
        self.timing.set(OsDragStart::AtStart);
    }

    /// Recognise the drag gesture itself, as UIKit does: a session starts as a test
    /// [lifts](super::HeadlessHost::lift_press) its press and at no other time, and runs until
    /// [`finish`](Self::finish).
    pub fn start_at_the_lift(&self) {
        self.end.set(None);
        self.timing.set(OsDragStart::AtLift);
    }

    /// Carry every lifted item away from its place, as a finger that moves does.
    pub fn carry_lifted(&self) {
        for on_begin in self.lifted.take() {
            on_begin();
        }
    }

    /// Take the drag of a lifted press.
    pub(super) fn lift(&self, request: OsDragRequest) {
        let mut parts = request.into_parts();
        self.lifted.borrow_mut().extend(parts.on_begin.take());
        self.run(parts);
    }

    fn run(&self, parts: OsDragParts) {
        let OsDragParts {
            terms,
            on_end,
            bounds,
            ..
        } = parts;
        let allowed = terms.allowed();
        self.started.borrow_mut().push(StartedOsDrag {
            representations: terms.into_representations(),
            allowed,
            bounds,
        });
        match self.end.get() {
            Some(end) => on_end(end),
            None => self.running.borrow_mut().push(on_end),
        }
    }

    /// End every running session with `end`.
    pub fn finish(&self, end: OsDragEnd) {
        drop(self.lifted.take());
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
        self.timing.get()
    }

    fn start(&self, request: OsDragRequest) -> Result<(), DragError> {
        let refuses = match self.timing.get() {
            OsDragStart::OnLeavingWindow => self.end.get().is_none(),
            OsDragStart::AtLift => true,
            OsDragStart::AtStart => false,
        };
        if refuses {
            return Err(DragError::Unsupported(Unsupported::new(
                UnsupportedReason::NotRegistered,
            )));
        }
        self.run(request.into_parts());
        Ok(())
    }
}
