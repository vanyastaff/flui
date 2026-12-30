//! Keeps the caret of a focused field in view in what scrolls around the field: a form, a page, a
//! pager. The field scrolls its own text to the caret as it lays out.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::geometry::{Rect, Size};
use flui_interaction::focus::FocusNode;
use flui_objects::{FieldLines, SubtreeAnchor};
use flui_rendering::pipeline::PipelineCell;
use flui_scheduler::PostFrameHandle;

use super::SelectionDrag;
use super::cursor_area::project_caret_rect;
use crate::scroll::ScrollReveal;
use crate::text::text_store::with_editable_global;

/// How far from the edge of the page the caret comes to stand, as Flutter's
/// `EditableText.scrollPadding`: the line is not flush with the keyboard.
const CLEARANCE: f64 = 20.0;

/// The caret of one mounted field in the scopes around it.
pub(super) struct PageReveal {
    /// The scope the field is; the ones around it are above it.
    pub(super) field: Rc<ScrollReveal>,
    pub(super) node: Rc<RefCell<Rc<FocusNode>>>,
    pub(super) inner_anchor: SubtreeAnchor,
    /// The contact that is down in the field, if one is.
    pub(super) contact: Rc<Cell<Option<SelectionDrag>>>,
    /// The lines the field shows: one comes into view with the whole box of the field.
    pub(super) lines: Rc<Cell<FieldLines>>,
    pub(super) pipeline: RefCell<Option<PipelineCell>>,
    pub(super) post_frame: RefCell<Option<PostFrameHandle>>,
    /// Whether a cursor-area loop runs, which settles the page after every frame.
    pub(super) loop_alive: Rc<RefCell<Option<Rc<Cell<bool>>>>>,
    /// A frame that is to come brings the caret into view.
    pub(super) is_owed: Cell<bool>,
    /// What the scopes around the field had room for as of the last frame.
    pub(super) room: Cell<Size>,
}

impl PageReveal {
    /// The field took the focus, or its caret or its text changed: bring the caret into view once
    /// the next frame is laid out. Not under a finger, which would lose the text it is on.
    pub(super) fn caret_changed(self: &Rc<Self>) {
        let has_focus = self.node.borrow().has_primary_focus();
        if !has_focus || self.contact.get().is_some() || self.is_owed.replace(true) {
            return;
        }
        if (self.loop_alive.borrow().as_ref()).is_some_and(|alive| alive.get()) {
            return;
        }
        let post_frame = self.post_frame.borrow().clone();
        let page = Rc::downgrade(self);
        let after = move |_: &_| {
            if let Some(page) = page.upgrade() {
                page.settle();
            }
        };
        if let Some(Err(error)) = post_frame.map(|post_frame| post_frame.schedule(after)) {
            tracing::debug!(
                ?error,
                "a caret of a window that is closing stays where it is"
            );
        }
    }

    /// A frame is laid out: bring the caret into view where it is owed, or where the page lost
    /// room, as it does to the
    /// keyboard that comes up for the field. A contact in the field puts both off until it ends.
    pub(super) fn settle(&self) {
        let node = Rc::clone(&self.node.borrow());
        if self.contact.get().is_some() {
            return;
        }
        let room = self.field.room_around();
        let had = self.room.replace(room);
        let lost_room = room.width < had.width || room.height < had.height;
        let is_owed = self.is_owed.replace(false);
        if (is_owed || lost_room)
            && node.has_primary_focus()
            && let Some(line) = self.line_of_caret(&node)
        {
            self.field.reveal_around(line, self.inner_anchor.get());
        }
    }

    /// The line of the caret in the window, with room around it.
    fn line_of_caret(&self, node: &FocusNode) -> Option<Rect> {
        let owner = self.pipeline.borrow().clone()?;
        let caret = with_editable_global(&owner, &self.inner_anchor, |editable, to_root| {
            project_caret_rect(to_root, &editable.caret_local_rect())
        })?;
        let line = if self.lines.get().is_one() {
            let field = node.rect();
            Rect::from_ltrb(
                caret.left(),
                field.top().min(caret.top()),
                caret.right(),
                field.bottom().max(caret.bottom()),
            )
        } else {
            caret
        };
        Some(line.expand(CLEARANCE))
    }
}
