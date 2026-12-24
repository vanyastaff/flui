//! What a field's undo and redo put back.
//!
//! The history follows the committed text. The controller tells it of a write at the two places a
//! write is stored, so a key, a paste, an input method and assistive technology are undone alike
//! and none of them records anything itself. While an input method composes, nothing is told: what
//! the composition leaves when it ends is one step.

use std::collections::VecDeque;

use flui_painting::text_boundaries::next_grapheme_boundary;

use super::controller::Selection;
use super::shared_text::SharedText;

/// How many steps are kept; the oldest go first.
const MOST_STEPS: usize = 1000;

/// How many bytes of text the steps keep, the newest one aside: a step that took out a long text
/// can still be undone.
const MOST_BYTES: usize = 1 << 20;

/// One change of the text: `inserted` stands where `removed` stood.
struct Step {
    at: usize,
    removed: String,
    inserted: String,
    before: Selection,
    after: Selection,
    /// Whether a further edit may still join this step.
    grows: bool,
}

/// The steps a field can undo and redo.
pub(super) struct EditHistory {
    /// The committed text the newest step left.
    text: SharedText,
    /// What is selected in `text`, or was when a composition began.
    selection: Selection,
    undo: VecDeque<Step>,
    redo: Vec<Step>,
    /// The bytes `undo` keeps.
    bytes: usize,
}

impl EditHistory {
    /// A history that begins with `text`, `selection` selected.
    pub(super) fn of(text: SharedText, selection: Selection) -> Self {
        Self {
            text,
            selection,
            undo: VecDeque::new(),
            redo: Vec::new(),
            bytes: 0,
        }
    }

    /// The committed text as the history knows it.
    pub(super) fn text(&self) -> SharedText {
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

    /// The committed text is `text` now, with `after` selected.
    pub(super) fn committed(&mut self, text: &SharedText, after: Selection) {
        let before = std::mem::replace(&mut self.selection, after);
        if self.text == *text {
            return;
        }
        let step = Step::between(&self.text, text, before, after);
        self.text = text.clone();
        self.redo.clear();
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
        }
    }

    /// Takes the newest step back; what is selected then, or `None` with nothing to undo.
    pub(super) fn undo(&mut self) -> Option<Selection> {
        let step = self.undo.pop_back()?;
        self.bytes -= step.bytes();
        let written = step.at..step.at + step.inserted.len();
        self.text.replace(written, &step.removed);
        self.selection = step.before;
        self.redo.push(step);
        // What is typed next begins a step of its own.
        if let Some(last) = self.undo.back_mut() {
            last.grows = false;
        }
        Some(self.selection)
    }

    /// Makes the step taken back last again; what is selected then, or `None` with nothing to redo.
    pub(super) fn redo(&mut self) -> Option<Selection> {
        let mut step = self.redo.pop()?;
        step.grows = false;
        self.bytes += step.bytes();
        let written = step.at..step.at + step.removed.len();
        self.text.replace(written, &step.inserted);
        self.selection = step.after;
        self.undo.push_back(step);
        Some(self.selection)
    }
}

impl Step {
    /// The change from `old` to `new`, as short as it can be written. One that could stand at
    /// several places, as the second of two equal letters could, stands where the selections are.
    fn between(old: &str, new: &str, before: Selection, after: Selection) -> Self {
        let selected = before.range().start.min(after.range().start);
        let shorter = old.len().min(new.len());
        let tail = common_suffix(old.as_bytes(), new.as_bytes());
        // What is equal from the start may go on into what is equal from the end: the change
        // begins anywhere in the overlap.
        let mut at =
            common_prefix(old.as_bytes(), new.as_bytes()).min(selected.max(shorter - tail));
        while !(old.is_char_boundary(at) && new.is_char_boundary(at)) {
            at -= 1;
        }
        let mut tail = tail.min(shorter - at);
        while !old.is_char_boundary(old.len() - tail) || !new.is_char_boundary(new.len() - tail) {
            tail -= 1;
        }
        let removed = &old[at..old.len() - tail];
        let inserted = &new[at..new.len() - tail];
        let typed = removed.is_empty() && is_one_character(inserted) && inserted != "\n";
        let deleted = inserted.is_empty() && is_one_character(removed);
        Self {
            at,
            removed: removed.to_owned(),
            inserted: inserted.to_owned(),
            before,
            after,
            grows: typed || deleted,
        }
    }

    fn bytes(&self) -> usize {
        self.removed.len() + self.inserted.len()
    }

    /// Joins `next` to this step where both are one run at one caret: letters typed one after
    /// another up to the next word, or characters deleted one after another. `None` leaves `next`
    /// a step of its own.
    fn join(&mut self, next: &Self) -> Option<()> {
        if !(self.grows && next.grows) || self.after != next.before {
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
        if self.removed.is_empty() && next.removed.is_empty() {
            let begins_a_word = is_space(&self.inserted, true) && !is_space(&next.inserted, false);
            if next.at != self.at + self.inserted.len() || begins_a_word {
                return None;
            }
            self.inserted.push_str(&next.inserted);
        } else if self.inserted.is_empty() && next.inserted.is_empty() {
            if next.at + next.removed.len() == self.at {
                self.removed.insert_str(0, &next.removed);
                self.at = next.at;
            } else if next.at == self.at {
                self.removed.push_str(&next.removed);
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

fn is_one_character(text: &str) -> bool {
    !text.is_empty() && next_grapheme_boundary(text, 0) == text.len()
}

/// The bytes compared at once: a whole block is one `memcmp`, so a key in a long text does not
/// walk it byte by byte.
const BLOCK: usize = 4096;

fn common_prefix(a: &[u8], b: &[u8]) -> usize {
    let blocks = a
        .as_chunks::<BLOCK>()
        .0
        .iter()
        .zip(b.as_chunks::<BLOCK>().0);
    let same = BLOCK * blocks.take_while(|(a, b)| a == b).count();
    same + std::iter::zip(&a[same..], &b[same..])
        .take_while(|(a, b)| a == b)
        .count()
}

fn common_suffix(a: &[u8], b: &[u8]) -> usize {
    let blocks = std::iter::zip(
        a.as_rchunks::<BLOCK>().1.iter().rev(),
        b.as_rchunks::<BLOCK>().1.iter().rev(),
    );
    let same = BLOCK * blocks.take_while(|(a, b)| a == b).count();
    let (a, b) = (&a[..a.len() - same], &b[..b.len() - same]);
    same + std::iter::zip(a.iter().rev(), b.iter().rev())
        .take_while(|(a, b)| a == b)
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A paste of a middle press goes in away from the caret. The step holds the paste alone: one
    /// that held the text from the caret on would push out the steps before it.
    #[test]
    fn a_change_away_from_the_caret_is_as_long_as_itself() {
        let mut text = SharedText::from("é".repeat(400 << 10));
        let mut history = EditHistory::of(text.clone(), Selection::collapsed(0));
        for at in [0, text.len() / 2, text.len()] {
            text.replace(at..at, "pasted");
            history.selected(Selection::collapsed(0));
            history.committed(&text, Selection::collapsed(at + "pasted".len()));
        }
        assert_eq!(history.bytes, 3 * "pasted".len());
        while history.undo().is_some() {}
        assert_eq!(*history.text, *"é".repeat(400 << 10));
    }
}
