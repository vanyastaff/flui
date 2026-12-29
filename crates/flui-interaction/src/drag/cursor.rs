//! The cursor a drag shows while it runs in its window (ADR-0211 §2).
//!
//! An in-window drag owns the window's cursor: hover is frozen while a moving
//! member owns the contact (ADR-0208 rule 6), so no region under the pointer
//! could say what a drop would do. The session shows its own state instead,
//! through an override of the presentation's mouse tracker, and gives the
//! cursor back when it ends or the OS takes the drag, whose cursor is the OS's.

use std::cell::{Cell, RefCell};
use std::num::NonZeroU64;
use std::rc::Rc;

use flui_foundation::IdMint;
use flui_platform::CursorIcon;
use flui_platform::input::pointer::PointerSource;
use flui_platform::transfer::data::TransferActions;

use crate::events::PointerKind;
use crate::pointer::mouse_tracker::{CursorOverride, WeakMouseTracker};

/// What the window shows for a drag over nothing, over a receiver that
/// declines it, or over one that would take the drop with `accepted`.
///
/// A drop that would move shows the grabbing hand the drag lifted with, as a
/// drag over nothing does; one that would copy or link shows its badge; a
/// receiver that declines shows that the drop is refused there.
pub(crate) fn drag_cursor(over_receiver: bool, accepted: Option<TransferActions>) -> CursorIcon {
    match accepted {
        Some(action) if action.contains(TransferActions::COPY) => CursorIcon::Copy,
        Some(action) if action.contains(TransferActions::LINK) => CursorIcon::Alias,
        None if over_receiver => CursorIcon::NoDrop,
        Some(_) | None => CursorIcon::Grabbing,
    }
}

/// One session's hold on its presentation's cursor.
pub(crate) struct DragCursor {
    tracker: WeakMouseTracker,
    pointer: PointerSource,
    epochs: RefCell<IdMint<NonZeroU64>>,
    epoch: Cell<Option<NonZeroU64>>,
    shown: RefCell<Option<Rc<CursorOverride>>>,
}

impl DragCursor {
    /// A hold for a drag by `pointer`; `None` for a pointer that has no cursor
    /// (a finger, a keyboard transfer).
    pub(crate) fn for_pointer(tracker: WeakMouseTracker, pointer: PointerSource) -> Option<Self> {
        matches!(pointer.kind, PointerKind::Mouse | PointerKind::Pen { .. }).then(|| Self {
            tracker,
            pointer,
            epochs: RefCell::new(IdMint::new()),
            epoch: Cell::new(None),
            shown: RefCell::new(None),
        })
    }

    /// Show `cursor` on the window. Publishing runs the presentation's cursor
    /// callback, so no borrow is held across it and `self.shown` keeps its
    /// override across reentrant calls and panics.
    pub(crate) fn show(&self, cursor: CursorIcon) {
        let epoch = self
            .epochs
            .borrow_mut()
            .next()
            .expect("BUG: fewer than 2^64 - 1 drag cursor transitions");
        self.epoch.set(Some(epoch));
        let current = self.shown.borrow().clone();
        if let Some(shown) = current {
            if shown.set(cursor) || self.epoch.get() != Some(epoch) {
                return;
            }
            // Another drag superseded or cleared this token; drop the stale
            // handle and re-acquire an active override below.
            let stale = self
                .shown
                .borrow_mut()
                .take_if(|stored| Rc::ptr_eq(stored, &shown));
            drop(stale);
        }
        let Some(tracker) = self.tracker.upgrade() else {
            return;
        };
        let created = Rc::new(tracker.override_cursor(self.pointer, cursor));
        if self.epoch.get() == Some(epoch) && created.is_current() {
            let replaced = self.shown.borrow_mut().replace(created);
            drop(replaced);
        } else {
            // A reentrant show(), hide(), or sibling override ran while
            // publishing; release this stale override if its token is still active.
            created.release();
        }
    }

    /// Give the window back to the hovered regions.
    pub(crate) fn hide(&self) {
        let epoch = self
            .epochs
            .borrow_mut()
            .next()
            .expect("BUG: fewer than 2^64 - 1 drag cursor transitions");
        self.epoch.set(Some(epoch));
        let shown = self.shown.borrow_mut().take();
        if let Some(shown) = shown {
            shown.release();
        }
    }
}
