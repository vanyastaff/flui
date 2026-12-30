//! What a field's undo and redo put back.
//!
//! The history follows the committed value. The controller tells it of a write at the two places a
//! write is stored, with how much was put in place of how much, which every write of the text records
//! in `ControllerInner::since`: a key, a paste, an input method and assistive technology are undone
//! alike. While an input method composes, nothing is told: what the composition leaves when it ends is
//! one step.
//!
//! A step holds the placeholders of the text it took out and put in, with their ids and their
//! contents, so an undo brings back the placeholder that was removed and not one like it.

use std::collections::VecDeque;

use flui_painting::text_boundaries::next_grapheme_boundary;

use super::controller::Selection;
use super::editing_text::{EditingSnapshot, EditingText, Orphans};

/// How many steps are kept; the oldest go first.
const MOST_STEPS: usize = 1000;

/// How many bytes the values of the steps keep ([`EditingText::bytes`]), the newest step aside: a
/// step that took out a long text can still be undone.
const MOST_BYTES: usize = 1 << 20;

/// How long a stretch the writes of an edit put in place of how long a stretch, in bytes. Most of
/// the two may be alike: a keyboard that corrects "cal" writes "call" over all of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Replacement {
    pub(super) removed: usize,
    pub(super) inserted: usize,
}

/// One change of the value: `inserted` stands where `removed` stood.
struct Step {
    at: usize,
    removed: EditingText,
    inserted: EditingText,
    before: Selection,
    after: Selection,
    /// Whether a further edit may still join this step.
    grows: bool,
}

/// The steps a field can undo and redo.
pub(super) struct EditHistory {
    /// The committed value the newest step left.
    text: EditingSnapshot,
    /// What is selected in `text`, or was when a composition began.
    selection: Selection,
    undo: VecDeque<Step>,
    redo: Vec<Step>,
    /// The bytes `undo` keeps.
    bytes: usize,
}

impl EditHistory {
    /// A history that begins with `text`, `selection` selected.
    pub(super) fn of(text: EditingSnapshot, selection: Selection) -> Self {
        Self {
            text,
            selection,
            undo: VecDeque::new(),
            redo: Vec::new(),
            bytes: 0,
        }
    }

    /// The committed value as the history knows it.
    pub(super) fn text(&self) -> EditingSnapshot {
        self.text.clone()
    }

    pub(super) fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub(super) fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// `selection` is selected in the text the history knows: told before every write.
    pub(super) fn selected(&mut self, selection: Selection) {
        self.selection = selection;
    }

    /// The committed value is `text` now, with `after` selected. `replacement` is what the writes
    /// between the value the history knows and this one put in place of what, all together.
    pub(super) fn committed(
        &mut self,
        text: &EditingSnapshot,
        after: Selection,
        replacement: Replacement,
        orphans: &mut Orphans,
    ) {
        let before = std::mem::replace(&mut self.selection, after);
        if self.text == *text {
            return;
        }
        let step = Step::between(&self.text, text, before, after, replacement);
        orphans.let_go(std::mem::replace(&mut self.text, text.clone()));
        for step in self.redo.drain(..) {
            step.let_go(orphans);
        }
        self.bytes += step.bytes();
        if self
            .undo
            .back_mut()
            .and_then(|last| last.join(&step))
            .is_none()
        {
            self.undo.push_back(step);
        }
        while self.undo.len() > MOST_STEPS || (self.bytes > MOST_BYTES && self.undo.len() > 1) {
            let Some(oldest) = self.undo.pop_front() else {
                break;
            };
            self.bytes -= oldest.bytes();
            oldest.let_go(orphans);
        }
    }

    /// Takes the newest step back; what is selected then, or `None` with nothing to undo.
    pub(super) fn undo(&mut self, orphans: &mut Orphans) -> Option<Selection> {
        let step = self.undo.pop_back()?;
        self.bytes -= step.bytes();
        let written = step.at..step.at + step.inserted.as_str().len();
        self.text.put_back(written, &step.removed, orphans);
        self.selection = step.before;
        self.redo.push(step);
        // What is typed next begins a step of its own.
        if let Some(last) = self.undo.back_mut() {
            last.grows = false;
        }
        Some(self.selection)
    }

    /// Makes the step taken back last again; what is selected then, or `None` with nothing to redo.
    pub(super) fn redo(&mut self, orphans: &mut Orphans) -> Option<Selection> {
        let mut step = self.redo.pop()?;
        step.grows = false;
        self.bytes += step.bytes();
        let written = step.at..step.at + step.removed.as_str().len();
        self.text.put_back(written, &step.inserted, orphans);
        self.selection = step.after;
        self.undo.push_back(step);
        Some(self.selection)
    }

    /// Ends the history: another value is in the field.
    pub(super) fn let_go(self, orphans: &mut Orphans) {
        orphans.let_go(self.text);
        for step in self.undo.into_iter().chain(self.redo) {
            step.let_go(orphans);
        }
    }
}

impl Step {
    /// The change from `old` to `new`, as short as it can be written. One that could stand at
    /// several places, as the second of two equal letters could, stands where the selections are.
    /// Two placeholders are not alike: the one that is gone is the one in the step.
    fn between(
        old_value: &EditingText,
        new_value: &EditingText,
        before: Selection,
        after: Selection,
        replacement: Replacement,
    ) -> Self {
        if let Some(step) = Self::typed_over(old_value, new_value, before, after, replacement) {
            return step;
        }
        let (old, new) = (old_value.as_str(), new_value.as_str());
        let selected = before.range().start.min(after.range().start);
        let shorter = old.len().min(new.len());
        let (head, tail) = old_value.alike(new_value);
        // What is equal from the start may go on into what is equal from the end: the change
        // begins anywhere in the overlap.
        let mut at = head.min(selected.max(shorter - tail));
        while !(old.is_char_boundary(at) && new.is_char_boundary(at)) {
            at -= 1;
        }
        let mut tail = tail.min(shorter - at);
        while !old.is_char_boundary(old.len() - tail) || !new.is_char_boundary(new.len() - tail) {
            tail -= 1;
        }
        let removed = old_value.part(at..old.len() - tail);
        let inserted = new_value.part(at..new.len() - tail);
        // A letter is typed, and a character deleted, by a write of it alone: one that put a word in
        // place of a word is a replacement, however little of the text it changed.
        let alone = replacement
            == Replacement {
                removed: removed.as_str().len(),
                inserted: inserted.as_str().len(),
            };
        let typed =
            removed.as_str().is_empty() && is_one_character(&inserted) && inserted.as_str() != "\n";
        let deleted = inserted.as_str().is_empty() && is_one_character(&removed);
        Self {
            at,
            removed,
            inserted,
            before,
            after,
            grows: alone && (typed || deleted),
        }
    }

    /// The change of a character typed over a selection, which the letters typed after it join.
    /// It holds the whole of what was selected, also where a part of that is like the character:
    /// what is typed next goes on from it. `None` for any other change.
    fn typed_over(
        old: &EditingText,
        new: &EditingText,
        before: Selection,
        after: Selection,
        replacement: Replacement,
    ) -> Option<Self> {
        let selected = before.range();
        let written = selected.start..after.caret;
        let written_there = Replacement {
            removed: selected.len(),
            inserted: written.len(),
        };
        // A caret that is not after what was typed there, or stands where all was deleted.
        if selected.is_empty()
            || after.caret <= selected.start
            || after.anchor != after.caret
            || replacement != written_there
        {
            return None;
        }
        let (head, tail) = old.alike(new);
        if head < selected.start || tail < old.as_str().len() - selected.end {
            return None;
        }
        let inserted = new.part(written);
        (is_one_character(&inserted) && inserted.as_str() != "\n").then(|| Self {
            at: selected.start,
            removed: old.part(selected),
            inserted,
            before,
            after,
            grows: true,
        })
    }

    fn bytes(&self) -> usize {
        self.removed.bytes() + self.inserted.bytes()
    }

    fn let_go(self, orphans: &mut Orphans) {
        orphans.take_apart(self.removed);
        orphans.take_apart(self.inserted);
    }

    /// Joins `next` to this step where both are one run at one caret: letters typed one after
    /// another up to the next word, the first of them over a selection or not, or characters
    /// deleted one after another. `None` leaves `next`
    /// a step of its own.
    fn join(&mut self, next: &Self) -> Option<()> {
        if !(self.grows && next.grows) || !self.after.selects_as(next.before) {
            return None;
        }
        let is_space = |text: &str, last: bool| {
            let character = if last {
                text.chars().next_back()
            } else {
                text.chars().next()
            };
            character.is_some_and(char::is_whitespace)
        };
        let (removed, inserted) = (self.removed.as_str(), self.inserted.as_str());
        let types = removed.is_empty() || !inserted.is_empty();
        if types && next.removed.as_str().is_empty() {
            let typed = next.inserted.as_str();
            let begins_a_word = is_space(inserted, true) && !is_space(typed, false);
            if next.at != self.at + inserted.len() || begins_a_word {
                return None;
            }
            let end = inserted.len();
            put(&mut self.inserted, end, typed);
        } else if inserted.is_empty() && next.inserted.as_str().is_empty() {
            let deleted = next.removed.as_str();
            if next.at + deleted.len() == self.at {
                put(&mut self.removed, 0, deleted);
                self.at = next.at;
            } else if next.at == self.at {
                let end = removed.len();
                put(&mut self.removed, end, deleted);
            } else {
                return None;
            }
        } else {
            return None;
        }
        self.after = next.after;
        Some(())
    }
}

/// Puts `text` at an end of a run a step holds.
fn put(run: &mut EditingText, at: usize, text: &str) {
    run.replace(at..at, text)
        .expect("BUG: a run joins at one of its ends");
}

/// Whether `text` is one user-perceived character. A placeholder is none: it is no letter of a
/// word, so a step that holds one joins no other.
fn is_one_character(text: &EditingText) -> bool {
    let (characters, placeholders) = (text.as_str(), text.placeholders().len());
    placeholders == 0
        && !characters.is_empty()
        && next_grapheme_boundary(characters, 0) == characters.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A paste of a middle press goes in away from the caret. The step holds the paste alone: one
    /// that held the text from the caret on would push out the steps before it.
    #[test]
    fn a_change_away_from_the_caret_is_as_long_as_itself() {
        let mut text = EditingSnapshot::from(EditingText::from("é".repeat(400 << 10)));
        let mut history = EditHistory::of(text.clone(), Selection::collapsed(0));
        let orphans = &mut Orphans::default();
        for at in [0, text.as_str().len() / 2, text.as_str().len()] {
            text.replace(at..at, "pasted", orphans);
            history.selected(Selection::collapsed(0));
            let after = Selection::collapsed(at + "pasted".len());
            let write = Replacement {
                removed: 0,
                inserted: "pasted".len(),
            };
            history.committed(&text, after, write, orphans);
        }
        assert_eq!(history.bytes, 3 * "pasted".len());
        while history.undo(orphans).is_some() {}
        assert_eq!(history.text.as_str(), "é".repeat(400 << 10));
    }
}
