//! Spelling: which words of a text are misspelled, and what else each may have
//! been (ADR-0566).
//!
//! A text field acquires [`Spelling`] through
//! `ctx.capability::<SpellingCapability>()`. The marker and the handle live in
//! this contract crate because a framework widget names them; the system's checker
//! reaches the handle through a [`SpellChecker`] that a capability crate's provider
//! builds.
//!
//! What counts as a mistake is decided here, once, for every checker: an answer
//! goes through [`MisspelledReply`] and [`SuggestedReply`], which leave out a word the user
//! ignores, a word with a digit, a word of an address, two words in one, and a place that is none
//! of the text.

use flui_foundation::ShortSort as _;
use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::fmt;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::{
    ChangeNotifier, Listenable, ListenerCallback, ListenerObserver, Subscription,
};

use crate::capability::{Capability, Completion, CompletionSource, Resolver};

/// The spelling capability: `ctx.capability::<SpellingCapability>()` hands out
/// [`Spelling`].
#[derive(Debug)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a capability marker has no values; it is only ever named"
)]
pub enum SpellingCapability {}

impl Capability for SpellingCapability {
    type Handle = Spelling;
    const NAME: &'static str = "spelling";
}

/// A system's spell checker.
///
/// It is called on the owner thread and answers whenever it has found out, from
/// any thread. An answer dropped unanswered ends its request with no mark and no
/// suggestion.
///
/// Its languages are the user's. A word is misspelled where none of them knows it, so that
/// a user of two languages sees no marks over the second.
pub trait SpellChecker: 'static {
    /// Find the misspelled words of `text`.
    fn check(&self, text: String, answer: MisspelledReply);

    /// Find what else the misspelled `word` may have been.
    fn suggest(&self, word: String, answer: SuggestedReply);

    /// Add `word` to the words the user taught the system. A system without such a list
    /// says so by [`learns`](Self::learns).
    fn learn(&self, word: String);

    /// Whether the user can teach the system a word.
    fn learns(&self) -> bool;
}

/// A widget's way to the system's spell checker.
///
/// Cheap to clone; clones share the checker and the ignored words.
#[derive(Clone)]
pub struct Spelling {
    shared: Rc<Shared>,
}

struct Shared {
    checker: Box<dyn SpellChecker>,
    completions: CompletionSource,
    ignored: RefCell<Arc<Ignored>>,
    changes: ChangeNotifier,
}

/// The words the user ignores until the application ends.
type Ignored = BTreeSet<Box<str>>;

impl Spelling {
    /// The most suggestions a word has.
    pub const MAX_SUGGESTIONS: usize = 8;

    /// A handle over `checker`, whose answers settle on the owner `completions` is of.
    #[must_use]
    pub fn new(checker: impl SpellChecker, completions: CompletionSource) -> Self {
        Self {
            shared: Rc::new(Shared {
                checker: Box::new(checker),
                completions,
                ignored: RefCell::default(),
                changes: ChangeNotifier::new(),
            }),
        }
    }

    /// Find the misspelled words of `text`: the bytes of each, in the order of the text.
    pub fn check(&self, text: impl Into<String>) -> Completion<Vec<Range<usize>>> {
        let text = text.into();
        let (found, resolver) = self.shared.completions.pending();
        let answer = MisspelledReply {
            text: text.as_str().into(),
            ignored: Arc::clone(&self.shared.ignored.borrow()),
            resolver,
        };
        self.shared.checker.check(text, answer);
        found
    }

    /// Find what else the misspelled `word` may have been, the likeliest first, at most
    /// [`MAX_SUGGESTIONS`](Self::MAX_SUGGESTIONS).
    pub fn suggest(&self, word: impl Into<String>) -> Completion<Vec<String>> {
        let word = word.into();
        let (found, resolver) = self.shared.completions.pending();
        let answer = SuggestedReply {
            word: word.as_str().into(),
            resolver,
        };
        self.shared.checker.suggest(word, answer);
        found
    }

    /// Whether the user can teach the system a word.
    #[must_use]
    pub fn learns(&self) -> bool {
        self.shared.checker.learns()
    }

    /// Teach the system `word`, for every application of the user.
    pub fn learn(&self, word: impl Into<String>) {
        let word = word.into();
        self.shared.checker.learn(word.clone());
        // The system may take its time: until then the word is right here.
        self.ignore(word);
    }

    /// Take `word` for right until the application ends.
    pub fn ignore(&self, word: impl Into<String>) {
        let word: String = word.into();
        let new = Arc::make_mut(&mut self.shared.ignored.borrow_mut()).insert(word.into());
        if new {
            self.shared.changes.notify_listeners();
        }
    }
}

/// Hears that a text is to be checked again.
impl Listenable for Spelling {
    fn listen(&self, listener: ListenerCallback) -> Subscription {
        self.shared.changes.listen(listener)
    }

    fn listen_with_recovery(&self, listener: ListenerObserver) -> Subscription {
        self.shared.changes.listen_with_recovery(listener)
    }
}

impl fmt::Debug for Spelling {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Spelling").finish_non_exhaustive()
    }
}

/// Where a [`SpellChecker`] answers which words of a text are misspelled.
#[must_use = "a dropped answer marks nothing"]
pub struct MisspelledReply {
    text: Box<str>,
    ignored: Arc<Ignored>,
    resolver: Resolver<Vec<Range<usize>>>,
}

impl MisspelledReply {
    /// Answer with `words`, the bytes of each.
    pub fn found(self, words: impl IntoIterator<Item = Range<usize>>) {
        let mut found: Vec<Range<usize>> = words
            .into_iter()
            .filter(|word| self.is_mistake(word))
            .collect();
        found.sort_short_by_key(|word| (word.start, Reverse(word.end)));
        // The words of one stretch come in a row, and it is read once for them all.
        let mut stretch = 0..0;
        let mut is_of_address = false;
        found.retain(|word| {
            if word.end > stretch.end {
                stretch = around(&self.text, word);
                is_of_address = is_address(&self.text[stretch.clone()]);
            }
            !is_of_address
        });
        // A checker of several rules may answer twice for one stretch: the longer stands.
        found.dedup_by(|next, kept| next.start < kept.end);
        let _ = self.resolver.resolve(found);
    }

    /// Answer with `words`, the UTF-16 units of each: how Windows, Apple's systems and Android
    /// count.
    pub fn found_utf16(self, words: impl IntoIterator<Item = Range<usize>>) {
        let words: Vec<Range<usize>> = words.into_iter().collect();
        let mut units: Vec<usize> = words
            .iter()
            .flat_map(|word| [word.start, word.end])
            .collect();
        units.sort_short();
        units.dedup();
        let places = bytes_at(&self.text, &units);
        let byte = |unit: usize| {
            let at = places.binary_search_by_key(&unit, |&(at, _)| at).ok()?;
            Some(places[at].1)
        };
        let found: Vec<Range<usize>> = words
            .into_iter()
            .filter_map(|word| Some(byte(word.start)?..byte(word.end)?))
            .collect();
        self.found(found);
    }

    fn is_mistake(&self, word: &Range<usize>) -> bool {
        let Some(letters) = self.text.get(word.clone()) else {
            return false;
        };
        !letters.is_empty()
            && !letters.contains(|c: char| c.is_whitespace() || c.is_numeric())
            && !self.ignored.contains(letters)
    }
}

impl fmt::Debug for MisspelledReply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Not the text, which is the user's.
        f.debug_struct("MisspelledReply").finish_non_exhaustive()
    }
}

/// Each of `units`, which rise, with the byte it stands at in `text`: those past the end of the
/// text or inside a character are left out.
fn bytes_at(text: &str, units: &[usize]) -> Vec<(usize, usize)> {
    let mut places = Vec::with_capacity(units.len());
    let mut asked = units.iter().copied().peekable();
    let mut unit = 0;
    for (byte, c) in text.char_indices() {
        while asked.next_if(|&at| at < unit).is_some() {}
        if asked.next_if_eq(&unit).is_some() {
            places.push((unit, byte));
        }
        if asked.peek().is_none() {
            return places;
        }
        unit += c.len_utf16();
    }
    while asked.next_if(|&at| at < unit).is_some() {}
    if asked.next_if_eq(&unit).is_some() {
        places.push((unit, text.len()));
    }
    places
}

/// The stretch between two spaces that holds `word`.
fn around(text: &str, word: &Range<usize>) -> Range<usize> {
    let start = text[..word.start]
        .rfind(char::is_whitespace)
        .map_or(0, |at| text.ceil_char_boundary(at + 1));
    let end = text[word.end..]
        .find(char::is_whitespace)
        .map_or(text.len(), |at| word.end + at);
    start..end
}

/// Whether `stretch` is a web address, an address of mail or a name on a network: no language
/// has its words.
fn is_address(stretch: &str) -> bool {
    stretch.contains("://") || stretch.contains('@') || stretch.starts_with("www.")
}

/// Where a [`SpellChecker`] answers what else a word may have been.
#[must_use = "a dropped answer suggests nothing"]
pub struct SuggestedReply {
    word: Box<str>,
    resolver: Resolver<Vec<String>>,
}

impl SuggestedReply {
    /// Answer with `words`, the likeliest first.
    pub fn found(self, words: impl IntoIterator<Item = String>) {
        let mut found: Vec<String> = Vec::new();
        for word in words {
            if found.len() == Spelling::MAX_SUGGESTIONS {
                break;
            }
            let shows = !word.trim().is_empty() && !word.contains(char::is_control);
            if shows && *word != *self.word && !found.contains(&word) {
                found.push(word);
            }
        }
        let _ = self.resolver.resolve(found);
    }
}

impl fmt::Debug for SuggestedReply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SuggestedReply").finish_non_exhaustive()
    }
}
