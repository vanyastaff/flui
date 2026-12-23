//! The text of a field as its controller, its view and its platform session hold it.

use std::ops::{Deref, Range};
use std::rc::Rc;

use flui_interaction::text_input::committed_text;

/// A text that everything reading it shares.
///
/// A clone counts one more holder and copies nothing, so what a key press costs
/// does not multiply by how many read the field's text. An edit copies the text
/// once when another holder keeps the older version, and not at all otherwise.
#[derive(Clone, Default)]
pub(super) struct SharedText(Rc<String>);

impl SharedText {
    /// Puts `with` in place of the bytes `range`, both ends of which are on
    /// character boundaries.
    pub(super) fn replace(&mut self, range: Range<usize>, with: &str) {
        if let Some(text) = Rc::get_mut(&mut self.0) {
            text.replace_range(range, with);
            return;
        }
        let mut text = String::with_capacity(self.len() - range.len() + with.len());
        text.push_str(&self[..range.start]);
        text.push_str(with);
        text.push_str(&self[range.end..]);
        *self = text.into();
    }

    /// The text with `composing`, a byte range and what it stands for, replaced by
    /// the latter; the same text, shared, without a composition.
    pub(super) fn committed(&self, composing: Option<(Range<usize>, &str)>) -> Self {
        match composing {
            None => self.clone(),
            Some(composing) => committed_text(self, Some(composing)).into(),
        }
    }
}

impl Deref for SharedText {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl From<String> for SharedText {
    fn from(text: String) -> Self {
        Self(Rc::new(text))
    }
}

impl PartialEq for SharedText {
    /// Two holders of one text are equal without a look at it.
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0) || self.0 == other.0
    }
}

impl Eq for SharedText {}

impl std::fmt::Debug for SharedText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use super::SharedText;

    /// An edit leaves the holders of the older text theirs, whether it adds,
    /// replaces or removes, and one that nobody else holds is made in place.
    #[test]
    fn an_edit_is_seen_by_its_holder_alone() {
        for (range, with, edited) in [
            (3..3, "é", "aбéв"),
            (0..0, "x", "xaбв"),
            (1..3, "", "aв"),
            (1..5, "bc", "abc"),
            (5..5, "!", "aбв!"),
        ] {
            let shown = SharedText::from("aбв".to_owned());
            let mut text = shown.clone();
            text.replace(range.clone(), with);
            assert_eq!((&*text, &*shown), (edited, "aбв"));
            assert!(text != shown && shown == shown.clone());

            let mut alone = SharedText::from("aбв".to_owned());
            alone.replace(range, with);
            assert_eq!(alone, text);
        }
    }
}
