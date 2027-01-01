//! Copy, cut and paste for one mounted field, and the primary selection it
//! claims and a middle press pastes.

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

use flui_interaction::focus::{FocusAttachment, FocusNode};
use flui_interaction::text_input::ClipboardHandle;
use flui_objects::FieldLines;
use flui_platform::capability::AbandonedReason;
use flui_platform::text::store::OwnerCalls;
use flui_platform::{ClipboardError, ClipboardRead, ClipboardWritten};
use flui_view::EventContext;

use super::line_keys::admitted;
use super::{CompositionCommit, EditObserver};
use crate::interaction::actions::{
    Action, ActionOutcome, CopySelectionTextIntent, CutInFieldIntent, PasteTextIntent,
};
use crate::text::controller::TextEditingController;
use crate::text::primary_selection::PrimarySelectionOwner;

/// Copy, cut and paste for one mounted field — see [`EditableText`](super::EditableText)'s
/// `# Clipboard` section for when each is enabled.
///
/// Reads the controller, node and obscuring flag through the state's shared
/// cells at key time, so a swapped controller or node is the one acted on.
#[derive(Clone)]
pub(super) struct ClipboardTextAction {
    pub(super) attachment: Rc<RefCell<Option<Rc<FocusAttachment>>>>,
    pub(super) enabled: Rc<Cell<bool>>,
    pub(super) controller: Rc<RefCell<TextEditingController>>,
    /// The field's current node; its `can_request_focus` tracks `enabled`.
    pub(super) focus_node: Rc<RefCell<Rc<FocusNode>>>,
    pub(super) obscure: Rc<Cell<bool>>,
    /// Whether the field takes no edit: it copies, and cuts and pastes nothing.
    pub(super) read_only: Rc<Cell<bool>>,
    /// The lines the field shows as of a paste, whose breaks a field of one
    /// drops.
    pub(super) lines: Rc<Cell<FieldLines>>,
    pub(super) clipboard: Option<ClipboardHandle>,
    /// What a middle press pastes.
    pub(super) primary: Rc<PrimarySelectionOwner>,
    /// Cut and paste are user edits.
    pub(super) edits: EditObserver,
    /// A paste commits the composition first.
    pub(super) commit: CompositionCommit,
}

impl Action<CutInFieldIntent> for ClipboardTextAction {
    fn is_enabled(&self, _intent: &CutInFieldIntent) -> bool {
        self.admits_edit()
    }

    fn invoke(&self, _ctx: &mut EventContext<'_>, _intent: &CutInFieldIntent) -> ActionOutcome {
        self.copy(CopySelectionTextIntent::Cut);
        ActionOutcome::Performed
    }
}

impl ClipboardTextAction {
    /// Whether the field takes an edit from the clipboard now: it is enabled,
    /// mounted (its focus attachment is attached) and holds the primary
    /// focus. Every path to a field's cut and paste gives it the focus first
    /// (the chord reaches the focused node; the selection menu, assistive
    /// technology's included, focuses the field it opens on), so an edit
    /// that arrives at a field without it is refused, at its start and at
    /// its answer alike.
    pub(super) fn admits_edit(&self) -> bool {
        let attachment = self.attachment.borrow().clone();
        let node = self.focus_node.borrow().clone();
        self.enabled.get()
            && !self.read_only.get()
            && attachment.is_some_and(|a| a.is_attached())
            && node.has_primary_focus()
            && node.can_request_focus()
    }

    /// Whether an answer that arrives after its request still applies: the
    /// field admits an edit and drives `controller`, the controller it drove
    /// when the request began. Paste and cut answer under this one rule.
    fn still_edits(&self, controller: &TextEditingController) -> bool {
        self.admits_edit() && self.controller().is_same_controller(controller)
    }

    /// The controller, cloned out of its cell so no borrow is held while the
    /// clipboard or the controller's listeners run.
    fn controller(&self) -> TextEditingController {
        self.controller.borrow().clone()
    }
}

impl Action<CopySelectionTextIntent> for ClipboardTextAction {
    fn is_enabled(&self, intent: &CopySelectionTextIntent) -> bool {
        let controller = self.controller.borrow();
        self.admits_copy_or_cut(*intent)
            && match intent {
                CopySelectionTextIntent::Copy => controller.selects_text(),
                CopySelectionTextIntent::Cut => controller.has_selection(),
            }
    }

    fn invoke(
        &self,
        _ctx: &mut EventContext<'_>,
        intent: &CopySelectionTextIntent,
    ) -> ActionOutcome {
        self.copy(*intent)
    }
}

impl ClipboardTextAction {
    fn admits_copy_or_cut(&self, intent: CopySelectionTextIntent) -> bool {
        self.clipboard.is_some()
            && !self.obscure.get()
            && (intent == CopySelectionTextIntent::Copy || self.admits_edit())
    }

    /// Copy the selection, and for a cut delete what the clipboard took: what
    /// the copy and cut chords, the field's menu and the platform's edit menu
    /// do alike. The clipboard holds text, so placeholders are left out of
    /// what is written and are deleted by a cut; a selection of placeholders
    /// alone has nothing to write, so a copy of it is not performed and a cut
    /// deletes it at once.
    pub(super) fn copy(&self, intent: CopySelectionTextIntent) -> ActionOutcome {
        if !self.admits_copy_or_cut(intent) {
            return ActionOutcome::NotPerformed;
        }
        let Some(clipboard) = &self.clipboard else {
            return ActionOutcome::NotPerformed;
        };
        let controller = self.controller();
        let selected = controller.selected_text();
        if selected.is_empty() {
            if intent == CopySelectionTextIntent::Cut && controller.has_selection() {
                self.edits.around(|| controller.insert_str(""));
                return ActionOutcome::Performed;
            }
            return ActionOutcome::NotPerformed;
        }
        let written = clipboard.write_text(selected);
        match intent {
            // A copy has nothing to undo when the write fails.
            CopySelectionTextIntent::Copy => drop(written),
            // A cut deletes only what the clipboard took (ADR-0337).
            CopySelectionTextIntent::Cut => written.on_complete(self.cut_answer(controller)),
        }
        ActionOutcome::Performed
    }
}

impl ClipboardTextAction {
    /// What a cut does once the clipboard answers its write: deletes the
    /// selection it wrote, if the clipboard took it (or the application alone
    /// kept it, which a paste returns), the field still edits
    /// (mounted, focused, enabled, on the same controller) and its value and
    /// selection are the ones the cut wrote. A refused or abandoned write
    /// deletes nothing, so a cut the clipboard could not take loses no text.
    fn cut_answer(
        &self,
        controller: TextEditingController,
    ) -> impl FnMut(Result<ClipboardWritten, AbandonedReason>) + 'static {
        let authority = self.clone();
        let edits = self.edits.clone();
        let value = controller.value();
        let selection = controller.selection();
        move |written| {
            // Taken, or kept by the application alone: a paste in it returns
            // the text, so nothing is lost by deleting it.
            if !matches!(written, Ok(Ok(()) | Err(ClipboardError::ApplicationOnly))) {
                return;
            }
            let unchanged = authority.still_edits(&controller)
                && controller.selection() == selection
                && controller.value() == value;
            if unchanged {
                // Replacing the selection with nothing deletes it and leaves
                // the caret at its start.
                edits.around(|| controller.insert_str(""));
            }
        }
    }
}

impl Action<PasteTextIntent> for ClipboardTextAction {
    fn is_enabled(&self, _intent: &PasteTextIntent) -> bool {
        self.clipboard.is_some() && self.admits_edit()
    }

    fn invoke(&self, _ctx: &mut EventContext<'_>, _intent: &PasteTextIntent) -> ActionOutcome {
        self.paste()
    }
}

impl ClipboardTextAction {
    /// Paste the clipboard's text at the selection: what the paste chord, the
    /// field's menu and the platform's edit menu do alike.
    ///
    /// Commits an active composition first, keeping its text, so the paste
    /// lands after it (ADR-0142 item 4); the paste runs though the commit's
    /// owner code failed, and that failure is resumed after it.
    pub(super) fn paste(&self) -> ActionOutcome {
        let Some(clipboard) = &self.clipboard else {
            return ActionOutcome::NotPerformed;
        };
        let mut calls = OwnerCalls::new();
        self.commit.run(&mut calls);
        if !self.admits_edit() {
            calls.resume();
            return ActionOutcome::NotPerformed;
        }
        // Settles at a later owner turn, never inside `read_text`; the backend
        // the provider supplied is user code, so it runs under `calls`. The
        // answer takes the controller before the backend runs: a backend that
        // swaps the controller invalidates the paste rather than redirecting
        // it.
        let answer = self.paste_answer(None);
        calls.run(move || clipboard.read_text().on_complete(answer));
        calls.resume();
        ActionOutcome::Performed
    }
}

impl ClipboardTextAction {
    /// A middle press at source byte `at`: once the field has taken the
    /// focus the press asked for, the primary selection's text is pasted
    /// there, as a paste chord would paste the clipboard's at the caret.
    pub(super) fn paste_primary(&self, calls: &mut OwnerCalls, at: usize) {
        self.commit.run(calls);
        if !self.admits_edit() {
            return;
        }
        // The answer takes the controller before the backend runs, as the
        // paste chord's does.
        let answer = self.paste_answer(Some(at));
        calls.run(move || {
            if let Some(read) = self.primary.read_text() {
                read.on_complete(answer);
            }
        });
    }

    /// What a paste does once its text arrives: inserts it at source byte
    /// `at`, or at the caret, if the field still admits a paste and drives
    /// the controller it drove when the paste began.
    fn paste_answer(
        &self,
        at: Option<usize>,
    ) -> impl FnMut(Result<ClipboardRead, AbandonedReason>) + 'static {
        let authority = self.clone();
        let controller = self.controller();
        let edits = self.edits.clone();
        let lines = Rc::clone(&self.lines);
        move |text| {
            if !authority.still_edits(&controller) {
                return;
            }
            // No text, a failed read and an abandoned one paste nothing.
            let Ok(Ok(Some(text))) = text else {
                return;
            };
            let text = admitted(&text, lines.get());
            if text.is_empty() {
                return;
            }
            // The caret move and the insertion are one edit, so a listener
            // that panics at its notification cannot lose the paste.
            edits.around(|| match at {
                Some(at) => controller.insert_str_at(at, &text),
                None => controller.insert_str(&text),
            });
        }
    }
}

/// Claim the primary selection for the field's selection, or let it go
/// when the selection holds no text (a selection of placeholders alone has none
/// to claim it for) or the field is obscured. The claim reads the
/// selection when asked, so an obscured field answers nothing even for a
/// claim made before it was obscured.
pub(super) fn claim_primary(
    primary: &PrimarySelectionOwner,
    controller: &Weak<RefCell<TextEditingController>>,
    obscure: &Rc<Cell<bool>>,
) {
    let selected = !obscure.get()
        && controller
            .upgrade()
            .is_some_and(|controller| controller.borrow().selects_text());
    primary.selection_changed(selected, || {
        let controller = Weak::clone(controller);
        let obscure = Rc::clone(obscure);
        move || {
            if obscure.get() {
                return None;
            }
            let controller = controller.upgrade()?.borrow().clone();
            Some(controller.selected_text()).filter(|text| !text.is_empty())
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use flui_interaction::testing::ScriptedClipboard;
    use flui_platform::capability::{
        CapabilityProvider, CompletionSource, HostBridge, OwnerPoster, PendingCompletions,
        ProviderContext, RuntimeLocals,
    };

    #[test]
    fn direct_copy_on_obscured_field_refuses_to_write_clipboard() {
        let owner = OwnerPoster::new(|_| Ok(()));
        let pending = PendingCompletions::new();
        let completions = CompletionSource::new(owner.clone(), pending.clone());
        let locals = RuntimeLocals::default();
        let host = HostBridge::default();
        let provider_ctx = ProviderContext::new(&owner, &completions, &locals, &host, None);
        let test_clipboard = ScriptedClipboard::new();
        let clipboard = test_clipboard
            .provide(&provider_ctx)
            .expect("clipboard handle");

        let controller = TextEditingController::with_text("s3cr3t-password");
        controller.set_selection(0, 15);
        let focus_node = FocusNode::new();
        let build_owner = flui_view::__runtime::BuildOwner::new();
        let writer = build_owner.writer_source();
        let action = ClipboardTextAction {
            attachment: Rc::new(RefCell::new(None)),
            enabled: Rc::new(Cell::new(true)),
            controller: Rc::new(RefCell::new(controller.clone())),
            focus_node: Rc::new(RefCell::new(focus_node)),
            obscure: Rc::new(Cell::new(true)),
            read_only: Rc::new(Cell::new(false)),
            lines: Rc::new(Cell::new(FieldLines::ONE)),
            clipboard: Some(clipboard),
            primary: Rc::new(PrimarySelectionOwner::default()),
            edits: EditObserver {
                writer,
                controller: Rc::new(RefCell::new(controller)),
                on_changed: Rc::new(RefCell::new(None)),
                reports: Rc::new(Cell::new(true)),
            },
            commit: CompositionCommit {
                handle: None,
                token: Rc::new(RefCell::new(None)),
            },
        };

        assert_eq!(
            action.copy(CopySelectionTextIntent::Copy),
            ActionOutcome::NotPerformed,
            "ClipboardTextAction::copy must refuse copying from an obscured password field"
        );
        assert_eq!(test_clipboard.text(), None);
        let _ = pending.retire();
    }
}
