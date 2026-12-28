//! The semantics of a field: the properties its node publishes and the actions
//! assistive technology edits it through.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use flui_interaction::focus::{FocusAttachment, FocusNode};
use flui_objects::FieldLines;
use flui_platform::text::store::OwnerCalls;
use flui_semantics::{ActionOutcome, TextSelection};
use flui_view::prelude::*;

use super::CompositionCommit;
use super::edit_observer::EditObserver;
use super::line_keys::admitted;
use super::obscuring::source_offset_for_masked_offset;
use crate::interaction::focus_as_asked;
use crate::text::controller::TextEditingController;
use crate::text::text_store::EditableTextStore;

/// The field's name, placeholder, validity and whether it is required, as its semantics node
/// publishes them. A decorated field fills these from its visible label, hint
/// and error, which then publish no nodes of their own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::text) struct FieldSemantics {
    pub(super) label: Option<String>,
    pub(super) hint: Option<String>,
    pub(super) placeholder: Option<String>,
    pub(super) invalid: bool,
    pub(super) required: bool,
    pub(super) identifier: Option<std::sync::Arc<str>>,
}

/// Accessibility edits use the same current document and notification path as
/// keyboard input. The semantics wrapper's owner-local ticket fences delivery;
/// this check also refuses a field whose attachment has detached or been
/// superseded, even when its external node remains in the live focus tree.
#[derive(Clone)]
pub(super) struct FieldSemanticsActions {
    pub(super) focus_node: Rc<RefCell<Rc<FocusNode>>>,
    pub(super) attachment: Rc<RefCell<Option<Rc<FocusAttachment>>>>,
    pub(super) enabled: Rc<Cell<bool>>,
    /// Whether the field takes no edit: its text is not set or replaced,
    /// though its selection still is.
    pub(super) read_only: Rc<Cell<bool>>,
    /// The lines the field shows, whose breaks a field of one drops from
    /// what it is given.
    pub(super) lines: Rc<Cell<FieldLines>>,
    pub(super) edits: EditObserver,
    pub(super) store: Option<Rc<EditableTextStore>>,
    /// An edit or a selection from assistive technology commits the
    /// composition first.
    pub(super) commit: CompositionCommit,
}

/// What a semantics action changes in the field.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Edit {
    /// The whole text, replaced with no composition to commit first.
    Text,
    /// The selection alone, after any composition is committed.
    Selection,
    /// The selected text, after any composition is committed.
    SelectedText,
}

impl FieldSemanticsActions {
    pub(super) fn live_node(&self) -> Option<Rc<FocusNode>> {
        let attachment = self.attachment.borrow().clone()?;
        let node = Rc::clone(&self.focus_node.borrow());
        (self.enabled.get() && attachment.is_attached()).then_some(node)
    }

    pub(super) fn focus(&self, ctx: &EventContext<'_>) -> ActionOutcome {
        if self.edits.writer.check_context(ctx).is_err() {
            return ActionOutcome::NotPerformed;
        }
        // Assistive focus is shown, as `Focus` shows it on any control.
        self.live_node()
            .filter(|node| node.can_request_focus())
            .map_or(ActionOutcome::NotPerformed, |node| focus_as_asked(&node))
    }

    /// Makes the whole text `text`, as the user would by typing it: one step of the history, which
    /// takes out only the placeholders whose characters `text` leaves out. A text the field holds
    /// already changes nothing.
    pub(super) fn set_text(&self, ctx: &EventContext<'_>, text: &str) -> ActionOutcome {
        let text = admitted(text, self.lines.get());
        self.edit(ctx, Edit::Text, |controller| controller.rewrite(&text))
    }

    /// The selection a platform set, in bytes of the published value: the
    /// mask's on an obscured field, mapped back to the source here. The
    /// controller snaps both ends to its grapheme boundaries.
    pub(super) fn set_selection(
        &self,
        ctx: &EventContext<'_>,
        selection: TextSelection,
        obscuring: Option<char>,
    ) -> ActionOutcome {
        self.edit(ctx, Edit::Selection, |controller| {
            let source = |offset: usize| match obscuring {
                Some(mask) => {
                    source_offset_for_masked_offset(controller.value().as_str(), offset, mask)
                }
                None => offset,
            };
            controller.set_selection(source(selection.anchor), source(selection.focus));
        })
    }

    /// Replaces the selection with `text`, as a paste does: its line breaks
    /// dropped in a field of one line, the caret after the inserted text.
    pub(super) fn replace_selected_text(
        &self,
        ctx: &EventContext<'_>,
        text: &str,
    ) -> ActionOutcome {
        let text = admitted(text, self.lines.get());
        self.edit(ctx, Edit::SelectedText, |controller| {
            controller.insert_str(&text);
        })
    }

    /// Runs `f` on the current controller through the keyboard's edit
    /// path, unless the field is read-only and `edit` changes its text: the
    /// composition committed first unless `edit` replaces the whole text,
    /// accepted platform grants before the edit, `on_changed` around it and
    /// the text store told after it. Each step runs though an earlier one
    /// failed: the platform hears of the edit before the first failure is
    /// resumed. Answers whether `f` ran: a composition committed for one that
    /// did not is no part of what was asked.
    pub(super) fn edit(
        &self,
        ctx: &EventContext<'_>,
        edit: Edit,
        f: impl FnOnce(&TextEditingController),
    ) -> ActionOutcome {
        // Checked as the action arrives and again once the deferred work
        // before it has run, which may have made the field read-only.
        let allowed = || edit == Edit::Selection || !self.read_only.get();
        if self.edits.writer.check_context(ctx).is_err() || self.live_node().is_none() || !allowed()
        {
            return ActionOutcome::NotPerformed;
        }
        let mut did = ActionOutcome::NotPerformed;
        let mut calls = OwnerCalls::new();
        // The composition keeps its text and ends before the selection moves
        // from under it, as on a pointer-down or a paste (ADR-0142 item 4).
        if edit != Edit::Text {
            self.commit.run(&mut calls);
        }
        // Accepted platform grants precede app edits, just as they precede a
        // key edit. A grant can re-enter and replace or detach the field.
        if let Some(store) = &self.store {
            calls.run(|| store.run_deferred_before_app_edit());
        }
        if self.edits.writer.check_context(ctx).is_ok() && self.live_node().is_some() && allowed() {
            let controller = self.edits.controller.borrow().clone();
            did = ActionOutcome::Performed;
            calls.run(|| self.edits.around(|| f(&controller)));
            if let Some(store) = &self.store {
                calls.run(|| store.controller_changed());
            }
        }
        calls.resume();
        did
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flui_interaction::focus::FocusManager;

    /// Actions over `controller` for a field of one line, and the writer that delivers them.
    fn actions_over(
        controller: &TextEditingController,
        read_only: bool,
    ) -> (
        FieldSemanticsActions,
        flui_view::__runtime::BuildOwner,
        Rc<FocusManager>,
    ) {
        let manager = FocusManager::new();
        let node = FocusNode::new();
        let attachment = manager
            .root_scope()
            .adopt_node(&node)
            .expect("attach focus node");
        let build_owner = flui_view::__runtime::BuildOwner::new();
        let writer = build_owner.writer_source();
        let actions = FieldSemanticsActions {
            focus_node: Rc::new(RefCell::new(node)),
            attachment: Rc::new(RefCell::new(Some(Rc::new(attachment)))),
            enabled: Rc::new(Cell::new(true)),
            read_only: Rc::new(Cell::new(read_only)),
            lines: Rc::new(Cell::new(FieldLines::ONE)),
            edits: EditObserver {
                controller: Rc::new(RefCell::new(controller.clone())),
                on_changed: Rc::new(RefCell::new(None)),
                reports: Rc::new(Cell::new(true)),
                writer,
            },
            store: None,
            commit: CompositionCommit {
                handle: None,
                token: Rc::new(RefCell::new(None)),
            },
        };
        (actions, build_owner, manager)
    }

    /// A read-only field's text is neither set nor replaced by assistive technology, even
    /// by an action that was offered before the field turned read-only; its selection still
    /// moves.
    #[test]
    fn a_read_only_field_takes_no_text_from_assistive_technology() {
        let controller = TextEditingController::with_text("abc");
        let (actions, build_owner, _manager) = actions_over(&controller, true);
        let writer = build_owner.writer_source();
        let set = writer.write(|ctx| actions.set_text(ctx, "set"));
        let replaced = writer.write(|ctx| actions.replace_selected_text(ctx, "x"));
        assert_eq!(set, ActionOutcome::NotPerformed);
        assert_eq!(replaced, ActionOutcome::NotPerformed);
        assert_eq!(controller.text(), "abc");
        let selected = writer.write(|ctx| {
            actions.set_selection(
                ctx,
                TextSelection {
                    anchor: 0,
                    focus: 2,
                },
                None,
            )
        });
        assert_eq!(selected, ActionOutcome::Performed);
        assert_eq!(controller.selected_text(), "ab");
    }

    #[test]
    fn semantics_set_text_strips_cr_and_lf_for_single_line_field() {
        let manager = FocusManager::new();
        let node = FocusNode::new();
        let attachment = manager
            .root_scope()
            .adopt_node(&node)
            .expect("attach focus node");
        let build_owner = flui_view::__runtime::BuildOwner::new();
        let writer = build_owner.writer_source();
        let controller = TextEditingController::new();
        let actions = FieldSemanticsActions {
            focus_node: Rc::new(RefCell::new(node)),
            attachment: Rc::new(RefCell::new(Some(Rc::new(attachment)))),
            enabled: Rc::new(Cell::new(true)),
            read_only: Rc::new(Cell::new(false)),
            lines: Rc::new(Cell::new(FieldLines::ONE)),
            edits: EditObserver {
                controller: Rc::new(RefCell::new(controller.clone())),
                on_changed: Rc::new(RefCell::new(None)),
                reports: Rc::new(Cell::new(true)),
                writer: writer.clone(),
            },
            store: None,
            commit: CompositionCommit {
                handle: None,
                token: Rc::new(RefCell::new(None)),
            },
        };

        writer.write(|ctx| actions.set_text(ctx, "first\r\nsecond\nthird"));
        assert_eq!(
            controller.text(),
            "firstsecondthird",
            "single-line EditableText semantics SetValue must strip CR and LF like paste and replace_selected_text"
        );
    }
}
