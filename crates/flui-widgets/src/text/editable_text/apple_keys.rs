//! The Control chords of the Cocoa text system, which every text field of
//! macOS and iOS answers. [`DefaultFocusTraversal`] binds them on those
//! platforms, so a [`Shortcuts`] nearer the field keeps a chord it binds.
//!
//! [`DefaultFocusTraversal`]: crate::DefaultFocusTraversal
//! [`Shortcuts`]: crate::Shortcuts

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_interaction::focus::{FocusNode, KeyEventResult};
use flui_painting::text_boundaries::{next_grapheme_boundary, previous_grapheme_boundary};
use flui_painting::typography::TextPosition;
use flui_platform::input::keyboard::Modifiers;
use flui_view::EventContext;

use super::edit_observer::EditObserver;
use super::key_handler::KeyRules;
use super::line_keys::{admitted, paragraph_end};
use crate::interaction::actions::{Action, ActionOutcome, AppleTextKey, AppleTextKeyIntent};
use crate::text::controller::TextEditingController;

/// What a field does on the chords.
pub(super) struct AppleTextKeys {
    pub(super) controller: Rc<RefCell<TextEditingController>>,
    pub(super) focus_node: Rc<RefCell<Rc<FocusNode>>>,
    pub(super) obscure: Rc<Cell<bool>>,
    pub(super) rules: Rc<KeyRules>,
    pub(super) edits: EditObserver,
    pub(super) killed_text: Rc<RefCell<KilledText>>,
}

/// What Ctrl+K took out last, for Ctrl+Y to put back.
#[derive(Default)]
pub(super) struct KilledText {
    text: String,
    /// The controller's revision once the last Ctrl+K is done: one more with
    /// nothing in between adds to what was taken.
    pub(super) revision: Option<u64>,
}

impl Action<AppleTextKeyIntent> for AppleTextKeys {
    fn is_enabled(&self, _intent: &AppleTextKeyIntent) -> bool {
        self.focus_node.borrow().can_request_focus() && !self.controller.borrow().is_composing()
    }

    fn invoke(&self, _ctx: &mut EventContext<'_>, intent: &AppleTextKeyIntent) -> ActionOutcome {
        // Cloned out: a listener of the edit may rebuild the field onto
        // another controller.
        let controller = self.controller.borrow().clone();
        self.edits.around(|| self.perform(&controller, *intent))
    }
}

impl AppleTextKeys {
    fn perform(
        &self,
        controller: &TextEditingController,
        AppleTextKeyIntent { key, extend }: AppleTextKeyIntent,
    ) -> ActionOutcome {
        let edits = matches!(
            key,
            AppleTextKey::Kill
                | AppleTextKey::Yank
                | AppleTextKey::Transpose
                | AppleTextKey::OpenLine
        );
        if edits && self.rules.read_only.get() {
            return ActionOutcome::NotPerformed;
        }
        match key {
            AppleTextKey::Named(key) => {
                let modifiers = if extend {
                    Modifiers::SHIFT
                } else {
                    Modifiers::NONE
                };
                if self.rules.answer(controller, key, modifiers) == KeyEventResult::Ignored {
                    return ActionOutcome::NotPerformed;
                }
            }
            AppleTextKey::Step { forward } => match (forward, extend) {
                (true, true) => controller.extend_selection_right(),
                (true, false) => controller.move_caret_right(),
                (false, true) => controller.extend_selection_left(),
                (false, false) => controller.move_caret_left(),
            },
            AppleTextKey::ParagraphEnd { forward } => {
                let caret = controller.caret_byte_offset();
                let to = paragraph_end(controller.value().as_str(), caret, forward);
                controller.move_caret_to(TextPosition::downstream(to), extend);
            }
            AppleTextKey::Kill => self.kill(controller),
            AppleTextKey::Yank => {
                let killed = self.killed_text.borrow().text.clone();
                let text = admitted(&killed, self.rules.line_keys.lines.get());
                if !text.is_empty() {
                    controller.insert_str(&text);
                }
            }
            AppleTextKey::Transpose => transpose(controller),
            AppleTextKey::OpenLine => {
                if self.rules.line_keys.lines.get().is_one() {
                    return ActionOutcome::NotPerformed;
                }
                controller.open_line();
            }
        }
        ActionOutcome::Performed
    }

    /// Takes out what is selected, or the rest of the paragraph, or the break
    /// at its end when the caret stands there. A protected field's text is
    /// not kept.
    fn kill(&self, controller: &TextEditingController) {
        let text = controller.value();
        let selection = controller.selection();
        let taken = if selection.is_empty() {
            let caret = selection.start;
            let end = paragraph_end(text.as_str(), caret, true);
            caret..if end == caret {
                next_grapheme_boundary(text.as_str(), caret)
            } else {
                end
            }
        } else {
            selection
        };
        if taken.is_empty() {
            return;
        }
        {
            // Before the edit, whose listeners are other code: they may fail, or
            // edit in reply, and an edit in between ends the run.
            let revision = controller.revision();
            let mut killed_text = self.killed_text.borrow_mut();
            if self.obscure.get() || killed_text.revision != Some(revision) {
                killed_text.text.clear();
            }
            if !self.obscure.get() {
                let kept = text
                    .text_without_placeholders(taken.clone())
                    .expect("BUG: what a kill takes out is on characters of the text");
                killed_text.text.push_str(&kept);
            }
            killed_text.revision = Some(revision.wrapping_add(1));
        }
        controller.replace(taken, "");
    }
}

/// Swaps the characters on both sides of the caret and steps past them; at
/// the end of a line, the two before the caret. A placeholder is one of these characters and keeps
/// its id beside another character; two that read the same leave the text as it is, so of two
/// placeholders neither moves.
fn transpose(controller: &TextEditingController) {
    if controller.has_selection() {
        return;
    }
    let text = controller.value();
    let caret = controller.caret_byte_offset();
    let at_end = paragraph_end(text.as_str(), caret, true) == caret;
    let middle = if at_end {
        previous_grapheme_boundary(text.as_str(), caret)
    } else {
        caret
    };
    let start = previous_grapheme_boundary(text.as_str(), middle);
    let end = next_grapheme_boundary(text.as_str(), middle);
    if middle == 0 {
        return;
    }
    let (before, after) = (&text.as_str()[start..middle], &text.as_str()[middle..end]);
    if before == after
        && text
            .placeholder_at(start)
            .or(text.placeholder_at(middle))
            .is_some()
    {
        return;
    }
    controller.replace(start..end, &[after, before].concat());
}
