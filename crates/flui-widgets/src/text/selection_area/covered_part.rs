//! The part of one text that an area's selection covers, which its paragraph highlights
//! (ADR-0452 §6).
//!
//! A part is kept by what bounds it, and the bytes it takes are derived from the text and from
//! where the texts nested in it stand: again each time one of the two changes, so the paragraph
//! highlights what a copy of the selection holds.

use std::ops::Range;

use flui_foundation::TextEdit;
use flui_painting::text_boundaries;
use flui_semantics::SemanticsAnchor;

use super::order::CHARACTER;
use super::{SelectableEntry, SelectionRegistry};

/// What bounds the covered part of a text on one side.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum CoverBound {
    /// The text's own start or end, however long the text becomes.
    Edge,
    /// The selection's end, at this byte of the text.
    At(usize),
    /// The placeholder this text stands in: the selection's end is in it, or in one nested in it.
    /// The placeholder's character is left out.
    Beside(SemanticsAnchor),
}

/// The part of a text a selection covers.
#[derive(Debug)]
pub(super) struct CoveredPart {
    from: CoverBound,
    to: CoverBound,
    /// The bytes it takes of the text its entry holds.
    bytes: Range<usize>,
}

impl CoveredPart {
    /// The part from `from` to `to`, which takes `bytes` of its text now.
    pub(super) fn new(from: CoverBound, to: CoverBound, bytes: Range<usize>) -> Self {
        Self { from, to, bytes }
    }

    pub(super) fn bytes(&self) -> Range<usize> {
        self.bytes.clone()
    }

    fn is_beside(&self, nested: &SemanticsAnchor) -> bool {
        [&self.from, &self.to]
            .into_iter()
            .any(|cover_bound| matches!(cover_bound, CoverBound::Beside(at) if at == nested))
    }

    /// Moves the bytes with what turned the text `old` into `new`.
    fn follow_edit(&mut self, old: &str, new: &str) {
        let Some(edit) = TextEdit::between(old, new) else {
            return;
        };
        let moved = |byte: usize| {
            if byte <= edit.removed.start {
                byte
            } else if byte < edit.removed.end {
                edit.removed.start
            } else {
                byte - edit.removed.len() + edit.inserted
            }
        };
        self.bytes = moved(self.bytes.start)..moved(self.bytes.end);
    }

    /// Derives the bytes for `text`, in which `standing` finds the placeholder of
    /// a nested text. One that is not found is on its way out of the text: the bytes stay beside
    /// where it was.
    fn settle(&mut self, text: &str, standing: impl Fn(&SemanticsAnchor) -> Option<usize>) {
        let start = match &self.from {
            CoverBound::Edge => 0,
            CoverBound::At(byte) => *byte,
            CoverBound::Beside(nested) => {
                standing(nested).map_or(self.bytes.start, |byte| byte + CHARACTER)
            }
        };
        let end = match &self.to {
            CoverBound::Edge => text.len(),
            CoverBound::At(byte) => *byte,
            CoverBound::Beside(nested) => standing(nested).unwrap_or(self.bytes.end),
        };
        // An end stands before the character it splits now, as it does for a copy.
        let start = text_boundaries::grapheme_floor(text, start);
        self.bytes = start..text_boundaries::grapheme_floor(text, end).max(start);
    }
}

impl SelectionRegistry {
    /// Derives the bytes of `entry`'s covered part from its text and the places of the texts nested
    /// in it as they are now. Answers whether they changed.
    pub(super) fn settle_part(&self, entry: &SelectableEntry) -> bool {
        let mut part = entry.part.borrow_mut();
        let Some(part) = &mut *part else {
            return false;
        };
        let before = part.bytes();
        let entries = self.entries.borrow();
        let by_anchor = self.by_anchor.borrow();
        let placeholders = entry.placeholders.borrow();
        part.settle(&entry.text.borrow(), |nested| {
            let nested = by_anchor
                .get(nested)
                .and_then(|&index| entries.get(index))?;
            let host = nested.host.borrow();
            let host = host.as_ref().filter(|host| host.text == entry.anchor)?;
            let is_its = |&&(_, ordinal): &&(usize, _)| ordinal == Some(host.ordinal);
            placeholders.iter().find(is_its).map(|&(byte, _)| byte)
        });
        part.bytes != before
    }

    /// `entry`'s text was `old`: moves its covered part along.
    pub(super) fn text_replaced(&self, entry: &SelectableEntry, old: &str) {
        if let Some(part) = &mut *entry.part.borrow_mut() {
            part.follow_edit(old, &entry.text.borrow());
        }
        self.settle_part(entry);
    }

    /// The texts whose covered part ends beside `nested` and takes other bytes now that it stands
    /// elsewhere.
    pub(super) fn settle_beside(
        &self,
        nested: &SemanticsAnchor,
    ) -> Vec<std::rc::Rc<SelectableEntry>> {
        let entries = self.entries.borrow().clone();
        entries
            .into_iter()
            .filter(|entry| {
                let part = entry.part.borrow();
                part.as_ref().is_some_and(|part| part.is_beside(nested))
            })
            .filter(|entry| self.settle_part(entry))
            .collect()
    }
}
