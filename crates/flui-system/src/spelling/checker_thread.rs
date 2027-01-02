//! A checker that blocks, on a thread of its own.
//!
//! The thread starts with the first text to check and lives as long as the UI runtime: a
//! dictionary takes up to a third of a second to read, and Windows' checkers belong to the
//! thread that made them. One of a runtime, it takes none of the places for work off the owner's
//! thread ([`crate::off_owner`]), which others wait for.

use std::cell::OnceCell;
use std::ops::Range;
use std::sync::mpsc;

use flui_foundation::panic::{catch, discard_payload};
use flui_platform::text::spelling::{MisspelledReply, SpellChecker, SuggestedReply};

/// What answers on the thread.
pub(crate) trait Dictionary {
    /// Answer which words of `text` are misspelled.
    fn check(&mut self, text: &str) -> Words;

    /// What else the misspelled `word` may have been.
    fn suggest(&mut self, word: &str) -> Vec<String>;

    /// Keep `word` for the user.
    fn learn(&mut self, word: &str);
}

/// Stretches of a text, as the dictionary counts it.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "a system counts in one of the two")
)]
pub(crate) enum Words {
    Bytes(Vec<Range<usize>>),
    Utf16(Vec<Range<usize>>),
}

enum Request {
    Check(String, MisspelledReply),
    Suggest(String, SuggestedReply),
    Learn(String),
}

/// How the thread makes its dictionary.
type Open = Box<dyn FnOnce() -> Option<Box<dyn Dictionary>> + Send>;

/// The most requests that wait for a thread that is behind: a field has one out at a time.
const MOST_WAITING: usize = 64;

/// The way to the thread. Dropped, it ends it.
pub(crate) struct CheckerThread {
    open: std::cell::Cell<Option<Open>>,
    requests: OnceCell<Option<mpsc::SyncSender<Request>>>,
}

impl CheckerThread {
    /// A checker over the dictionary that `open` makes on the thread. Where it makes none, no
    /// word is misspelled.
    pub(crate) fn new<D: Dictionary + 'static>(
        open: impl FnOnce() -> Option<D> + Send + 'static,
    ) -> Self {
        let open: Open = Box::new(|| Some(Box::new(open()?)));
        Self {
            open: std::cell::Cell::new(Some(open)),
            requests: OnceCell::new(),
        }
    }

    /// Hand `request` to the thread. One it does not take drops, which answers nothing.
    fn send(&self, request: Request) {
        let requests = self.requests.get_or_init(|| start(self.open.take()?));
        if let Some(requests) = requests
            && let Err(mpsc::TrySendError::Full(_)) = requests.try_send(request)
        {
            tracing::warn!("the spell checker is behind and takes no more");
        }
    }
}

fn start(open: Open) -> Option<mpsc::SyncSender<Request>> {
    let (requests, asked) = mpsc::sync_channel(MOST_WAITING);
    std::thread::Builder::new()
        .name("flui-spelling".to_owned())
        .spawn(move || {
            let Some(mut dictionary) = open() else {
                return;
            };
            for request in asked {
                // A text no dictionary was made for may be more than it bears: that text gets no
                // answer, and the next one does.
                let answered = catch(|| match request {
                    Request::Check(text, answer) => match dictionary.check(&text) {
                        Words::Bytes(words) => answer.found(words),
                        Words::Utf16(words) => answer.found_utf16(words),
                    },
                    Request::Suggest(word, answer) => answer.found(dictionary.suggest(&word)),
                    Request::Learn(word) => dictionary.learn(&word),
                });
                if let Err(panic) = answered {
                    // Not what it says: that may have the user's words in it.
                    tracing::error!(at = ?panic.location(), "the spell checker panicked");
                    discard_payload(panic.into_payload());
                }
            }
        })
        .inspect_err(|error| tracing::warn!(%error, "no thread for the spell checker"))
        .ok()?;
    Some(requests)
}

impl SpellChecker for CheckerThread {
    fn check(&self, text: String, answer: MisspelledReply) {
        self.send(Request::Check(text, answer));
    }

    fn suggest(&self, word: String, answer: SuggestedReply) {
        self.send(Request::Suggest(word, answer));
    }

    fn learn(&self, word: String) {
        self.send(Request::Learn(word));
    }

    fn learns(&self) -> bool {
        true
    }
}

#[cfg(test)]
#[expect(
    clippy::single_range_in_vec_init,
    reason = "a list of one word is one range"
)]
mod tests {
    use std::sync::Arc;

    use flui_foundation::sync::CrossThreadMutex;
    use flui_platform::text::spelling::Spelling;

    use super::*;
    use crate::testing::owner::TestOwner;

    /// Refuses the capitals a text begins with, and fails at the text "panic".
    struct Quiet(Arc<CrossThreadMutex<Vec<String>>>);

    impl Dictionary for Quiet {
        fn check(&mut self, text: &str) -> Words {
            assert!(text != "panic", "the dictionary fails");
            let capitals = text.chars().take_while(|c| c.is_uppercase());
            if text.is_ascii() {
                Words::Bytes(vec![0..capitals.count()])
            } else {
                Words::Utf16(vec![0..capitals.map(char::len_utf16).sum()])
            }
        }

        fn suggest(&mut self, word: &str) -> Vec<String> {
            vec![word.to_lowercase()]
        }

        fn learn(&mut self, word: &str) {
            self.0.lock().push(word.to_owned());
        }
    }

    fn spelling(owner: &TestOwner, checker: CheckerThread) -> Spelling {
        Spelling::new(checker, owner.completions().clone())
    }

    #[test]
    fn the_thread_answers_in_bytes_and_in_utf16_and_learns() {
        let owner = TestOwner::new();
        let learned = Arc::<CrossThreadMutex<Vec<String>>>::default();
        let list = Arc::clone(&learned);
        let spelling = spelling(&owner, CheckerThread::new(|| Some(Quiet(list))));
        let found = |text: &str| owner.settle(spelling.check(text));
        assert_eq!(found("LOUD voice"), Ok(vec![0..4]));
        assert_eq!(found("ЖУК жук"), Ok(vec![0..6]));
        assert_eq!(
            owner.settle(spelling.suggest("LOUD")),
            Ok(vec!["loud".to_owned()])
        );
        spelling.learn("LOUD");
        assert_eq!(owner.settle(spelling.check("LOUD")), Ok(Vec::new()));
        assert_eq!(*learned.lock(), ["LOUD"]);
    }

    /// While the dictionary is read, a bounded number of requests wait; the rest is told so.
    #[test]
    fn a_thread_that_is_behind_takes_no_more() {
        let owner = TestOwner::new();
        let (open, opened) = mpsc::channel::<()>();
        let slow = CheckerThread::new(move || opened.recv().ok().map(|()| Quiet(Arc::default())));
        let spelling = spelling(&owner, slow);
        let mut asked = Vec::new();
        for _ in 0..MOST_WAITING + 3 {
            asked.push(spelling.check("LOUD"));
        }
        open.send(()).expect("the thread waits");
        let answered = asked.into_iter().flat_map(|words| owner.settle(words));
        assert_eq!(answered.count(), MOST_WAITING);
        assert_eq!(owner.settle(spelling.check("LOUD")), Ok(vec![0..4]));
    }

    #[test]
    fn a_dictionary_that_is_not_there_or_fails_gives_no_answer() {
        let owner = TestOwner::new();
        let none = spelling(&owner, CheckerThread::new(|| None::<Quiet>));
        assert!(owner.settle(none.check("LOUD")).is_err());

        let broken = spelling(&owner, CheckerThread::new(|| Some(Quiet(Arc::default()))));
        assert!(owner.settle(broken.check("panic")).is_err());
        assert_eq!(owner.settle(broken.check("LOUD")), Ok(vec![0..4]));
    }
}
