//! A spell checker of a few words, for tests: the double of
//! [`SpellChecker`].

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::ops::Range;
use std::rc::Rc;

use crate::text::spelling::{MisspelledReply, SpellChecker, SuggestedReply};

/// A spell checker that knows the words it was given and takes every other for a
/// mistake; the default one was given none and finds no mistake.
///
/// It answers at once, or, after [`hold`](Self::hold), as [`release`](Self::release) says.
/// Cheap to clone; clones share the words, so a test keeps one and hands another to the
/// provider.
#[derive(Clone, Default)]
pub struct WordListChecker {
    list: Rc<RefCell<List>>,
}

#[derive(Default)]
struct List {
    /// `None` until the checker is given words: it knows every one.
    known: Option<BTreeSet<String>>,
    suggestions: BTreeMap<String, Vec<String>>,
    learned: Vec<String>,
    checked: Vec<String>,
    delayed_calls: Option<VecDeque<DelayedCall>>,
    /// The user cannot teach it a word.
    is_fixed: bool,
}

enum DelayedCall {
    Check(String, MisspelledReply),
    Suggest(String, SuggestedReply),
}

impl WordListChecker {
    /// A checker that knows `words`, in lower case.
    #[must_use]
    pub fn knowing<'a>(words: impl IntoIterator<Item = &'a str>) -> Self {
        let checker = Self::default();
        checker.list.borrow_mut().known = Some(words.into_iter().map(str::to_owned).collect());
        checker
    }

    /// Suggest `words` for the misspelled `word`.
    #[must_use]
    pub fn suggesting<'a>(self, word: &str, words: impl IntoIterator<Item = &'a str>) -> Self {
        let words = words.into_iter().map(str::to_owned).collect();
        self.list
            .borrow_mut()
            .suggestions
            .insert(word.to_owned(), words);
        self
    }

    /// Take no word of the user's, as an Android application's checker.
    #[must_use]
    pub fn learning_nothing(self) -> Self {
        self.list.borrow_mut().is_fixed = true;
        self
    }

    /// Keep each later request unanswered.
    pub fn hold(&self) {
        self.list.borrow_mut().delayed_calls.get_or_insert_default();
    }

    /// Answer the oldest request kept; `false` where none is.
    pub fn release(&self) -> bool {
        let oldest = self
            .list
            .borrow_mut()
            .delayed_calls
            .as_mut()
            .and_then(VecDeque::pop_front);
        match oldest {
            Some(DelayedCall::Check(text, answer)) => self.answer_check(&text, answer),
            Some(DelayedCall::Suggest(word, answer)) => self.answer_suggest(&word, answer),
            None => return false,
        }
        true
    }

    /// The texts that were checked, in their order.
    #[must_use]
    pub fn checked(&self) -> Vec<String> {
        self.list.borrow().checked.clone()
    }

    /// The words the user taught the system.
    #[must_use]
    pub fn learned(&self) -> Vec<String> {
        self.list.borrow().learned.clone()
    }

    /// Whether this checker takes `word` for right.
    #[must_use]
    pub fn knows(&self, word: &str) -> bool {
        let list = self.list.borrow();
        let known = list.known.as_ref();
        known.is_none_or(|known| known.contains(&word.to_lowercase()))
    }

    fn answer_check(&self, text: &str, answer: MisspelledReply) {
        let wrong: Vec<Range<usize>> = words(text)
            .filter(|word| !self.knows(&text[word.clone()]))
            .collect();
        answer.found(wrong);
    }

    fn answer_suggest(&self, word: &str, answer: SuggestedReply) {
        let found = self.list.borrow().suggestions.get(word).cloned();
        answer.found(found.unwrap_or_default());
    }
}

/// The runs of letters of `text`.
fn words(text: &str) -> impl Iterator<Item = Range<usize>> {
    let mut from = 0;
    std::iter::from_fn(move || {
        let start = from + text[from..].find(char::is_alphabetic)?;
        let len = text[start..].find(|c: char| !c.is_alphabetic());
        from = len.map_or(text.len(), |len| start + len);
        Some(start..from)
    })
}

impl SpellChecker for WordListChecker {
    fn check(&self, text: String, answer: MisspelledReply) {
        let mut list = self.list.borrow_mut();
        list.checked.push(text.clone());
        if let Some(delayed_calls) = &mut list.delayed_calls {
            delayed_calls.push_back(DelayedCall::Check(text, answer));
            return;
        }
        drop(list);
        self.answer_check(&text, answer);
    }

    fn suggest(&self, word: String, answer: SuggestedReply) {
        if let Some(delayed_calls) = &mut self.list.borrow_mut().delayed_calls {
            delayed_calls.push_back(DelayedCall::Suggest(word, answer));
            return;
        }
        self.answer_suggest(&word, answer);
    }

    fn learn(&self, word: String) {
        let mut list = self.list.borrow_mut();
        if let Some(known) = &mut list.known {
            known.insert(word.to_lowercase());
        }
        list.learned.push(word);
    }

    fn learns(&self) -> bool {
        !self.list.borrow().is_fixed
    }
}

impl fmt::Debug for WordListChecker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WordListChecker").finish_non_exhaustive()
    }
}
