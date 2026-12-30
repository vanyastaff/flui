//! Keeps the caret of a focused field in view in what scrolls around the field: a form, a page, a
//! pager. The field scrolls its own text to the caret as it lays out.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::geometry::{Rect, Size};
use flui_interaction::focus::{FocusCause, FocusNode};
use flui_objects::{FieldLines, SubtreeAnchor};
use flui_rendering::pipeline::PipelineCell;
use flui_scheduler::PostFrameHandle;

use super::SelectionDrag;
use super::cursor_area::project_caret_rect;
use super::handles::FieldHandles;
use crate::scroll::ScrollReveal;
use crate::text::text_store::with_editable_global;

/// How far above and below the line of the caret the edges of the page come to stand, as in
/// Flutter's `EditableText.scrollPadding`: the line is not flush with the keyboard. To the sides
/// there is none, or a page of a pager would leave its place for a caret at its edge.
const CLEARANCE: f64 = 20.0;

/// How much room is lost only to rounding.
const ROUNDING: f64 = 1.0;

/// The caret of one mounted field in the scopes around it.
pub(super) struct PageReveal {
    /// The scope the field is; the ones around it are above it.
    pub(super) field: Rc<ScrollReveal>,
    pub(super) node: Rc<RefCell<Rc<FocusNode>>>,
    pub(super) inner_anchor: SubtreeAnchor,
    /// The contact that is down in the field, if one is, but for a long press.
    pub(super) contact: Rc<Cell<Option<SelectionDrag>>>,
    /// Know of a long press in the field and of a handle that is dragged.
    pub(super) handles: Rc<FieldHandles>,
    /// A press is answered that no contact is kept of, a secondary one.
    pub(super) answers_a_press: Cell<bool>,
    /// The lines the field shows: one comes into view with the whole box of the field.
    pub(super) lines: Rc<Cell<FieldLines>>,
    pub(super) pipeline: RefCell<Option<PipelineCell>>,
    pub(super) post_frame: RefCell<Option<PostFrameHandle>>,
    /// The next frame brings the caret into view: a callback after it is registered.
    pub(super) is_owed: Cell<bool>,
    /// What the scopes around the field had room for when the caret was last looked after.
    pub(super) room: Cell<Size>,
}

impl PageReveal {
    /// The field took the focus. The room it finds is what it may lose from now on. One that was
    /// pressed is in view where the pointer is.
    pub(super) fn took_the_focus(self: &Rc<Self>) {
        self.room.set(self.field.room_around());
        let cause = self.node.borrow().focus_cause();
        if cause != Some(FocusCause::Press) {
            self.caret_changed();
        }
    }

    /// Runs `answer` to a press in the field, whose caret goes to where the pointer is.
    pub(super) fn answer_a_press(&self, answer: impl FnOnce()) {
        struct Answering<'a>(&'a Cell<bool>);
        impl Drop for Answering<'_> {
            fn drop(&mut self) {
                self.0.set(false);
            }
        }
        self.answers_a_press.set(true);
        let _answering = Answering(&self.answers_a_press);
        answer();
    }

    /// The caret or the text changed: bring the caret into view once the next frame is laid out.
    /// Not under a contact in the field, which is on text that shows and would lose it.
    pub(super) fn caret_changed(self: &Rc<Self>) {
        let has_focus = self.node.borrow().has_primary_focus();
        if !has_focus || self.is_held() || self.is_owed.get() {
            return;
        }
        let Some(post_frame) = self.post_frame.borrow().clone() else {
            return;
        };
        self.is_owed.set(true);
        let page = Rc::downgrade(self);
        let scheduled = post_frame.schedule(move |_| {
            if let Some(page) = page.upgrade() {
                page.is_owed.set(false);
                page.show_caret();
            }
        });
        if let Err(error) = scheduled {
            self.is_owed.set(false);
            tracing::debug!(
                ?error,
                "a caret of a window that is closing stays where it is"
            );
        }
    }

    /// A frame is laid out: bring the caret into view where the page lost room, as it does to the
    /// keyboard that comes up for the field. A contact in the field puts it off until it ends.
    pub(super) fn follow_room(&self) {
        if self.is_held() {
            return;
        }
        let (had, room) = (self.room.get(), self.field.room_around());
        if had.width - room.width > ROUNDING || had.height - room.height > ROUNDING {
            self.room.set(room);
            self.show_caret();
        } else {
            // What a slow keyboard takes in each frame adds up.
            self.room.set(Size::new(
                had.width.max(room.width),
                had.height.max(room.height),
            ));
        }
    }

    /// Whether a contact is on the text of the field or on a handle of it.
    fn is_held(&self) -> bool {
        self.contact.get().is_some() || self.answers_a_press.get() || self.handles.are_held()
    }

    fn show_caret(&self) {
        let node = Rc::clone(&self.node.borrow());
        if !self.is_held()
            && node.has_primary_focus()
            && let Some(line) = self.line_of_caret(&node)
        {
            (self.field).reveal_around(line, CLEARANCE, self.inner_anchor.get());
        }
    }

    /// What the field shows of the line of the caret, in the window.
    fn line_of_caret(&self, node: &FocusNode) -> Option<Rect> {
        let owner = self.pipeline.borrow().clone()?;
        let caret = with_editable_global(&owner, &self.inner_anchor, |editable, to_root| {
            project_caret_rect(to_root, &editable.caret_local_rect())
        })?;
        let field = node.rect();
        let line = if self.lines.get().is_one() {
            Rect::from_ltrb(caret.left(), field.top(), caret.right(), field.bottom())
        } else {
            caret
        };
        if line.bottom() <= field.top() || line.top() >= field.bottom() {
            // The user scrolled the text of the field away from it.
            return None;
        }
        // The field shows none of what is past its sides: it would turn the page of a pager.
        let (left, right) = (
            line.left().max(field.left()),
            line.right().min(field.right()),
        );
        Some(Rect::from_ltrb(
            left.min(right),
            line.top(),
            right,
            line.bottom(),
        ))
    }
}
