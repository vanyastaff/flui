//! What counts as a misspelled word, whatever checker says so (ADR-0566 §2).

#![expect(
    clippy::single_range_in_vec_init,
    reason = "a list of one word is one range"
)]

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use flui_foundation::Listenable;
use flui_platform::testing::WordListChecker;
use flui_platform::text::spelling::{MisspelledReply, SpellChecker, Spelling, SuggestedReply};

use crate::capability::Owner;

/// A checker that answers what it is told to.
struct Answers<C, S>(C, S);

impl<C, S> SpellChecker for Answers<C, S>
where
    C: Fn(MisspelledReply) + 'static,
    S: Fn(SuggestedReply) + 'static,
{
    fn check(&self, _: String, answer: MisspelledReply) {
        (self.0)(answer);
    }

    fn suggest(&self, _: String, answer: SuggestedReply) {
        (self.1)(answer);
    }

    fn learn(&self, _: String) {}

    fn learns(&self) -> bool {
        false
    }
}

fn marked(owner: &Owner, spelling: &Spelling, text: &str) -> Option<Vec<Range<usize>>> {
    let mut found = spelling.check(text);
    owner.turn();
    found.poll().and_then(Result::ok)
}

fn words<'a>(owner: &Owner, spelling: &Spelling, text: &'a str) -> Vec<&'a str> {
    marked(owner, spelling, text)
        .expect("an answer")
        .into_iter()
        .map(|word| &text[word])
        .collect()
}

#[test]
fn an_address_and_a_word_with_a_digit_are_no_mistakes() {
    let owner = Owner::new();
    let spelling = Spelling::new(WordListChecker::knowing([]), owner.source.clone());
    assert_eq!(
        words(
            &owner,
            &spelling,
            "thx http://exampl.com/pag www.sampx.org ann@exampl.com\u{a0}wxrd"
        ),
        ["thx", "wxrd"]
    );
    assert_eq!(
        words(
            &owner,
            &spelling,
            "ann@exampl.com thx-wxrd www.sampx.org/pag wxrd"
        ),
        ["thx", "wxrd", "wxrd"]
    );

    // Checkers cut a text their own way: this one takes the digits in.
    let whole = Spelling::new(
        Answers(|answer: MisspelledReply| answer.found([0..5]), |_| {}),
        owner.source.clone(),
    );
    assert_eq!(marked(&owner, &whole, "utf16"), Some(vec![]));
    assert_eq!(marked(&owner, &whole, "utfxx"), Some(vec![0..5]));
}

#[test]
fn an_ignored_word_is_right_until_the_application_ends_and_every_field_hears_so() {
    let owner = Owner::new();
    let checker = WordListChecker::knowing(["a"]);
    let spelling = Spelling::new(checker.clone(), owner.source.clone());
    let heard = Rc::new(RefCell::new(0));
    let sink = Rc::clone(&heard);
    let _listening = spelling.listen(Rc::new(move || *sink.borrow_mut() += 1));

    spelling.ignore("Flui");
    assert_eq!(*heard.borrow(), 1);
    assert_eq!(words(&owner, &spelling, "a Flui flui"), ["flui"]);
    assert_eq!(checker.learned(), [""; 0], "the system was told nothing");

    spelling.ignore("Flui");
    assert_eq!(*heard.borrow(), 1, "nothing changed");

    spelling.learn("flui");
    assert_eq!(*heard.borrow(), 2);
    assert_eq!(checker.learned(), ["flui"]);
    assert_eq!(words(&owner, &spelling, "a Flui flui"), [""; 0]);
}

#[test]
fn a_place_that_is_none_of_the_text_is_left_out() {
    let owner = Owner::new();
    let answering = |answer: fn(MisspelledReply)| {
        let spelling = Spelling::new(Answers(answer, |_| {}), owner.source.clone());
        marked(&owner, &spelling, "ab йцу ab")
    };
    // Past the end, inside a character, empty, a space, and one answer twice over.
    assert_eq!(
        answering(|answer| answer.found([7..40, 4..6, 0..0, 2..3, 3..9, 3..5, 0..2])),
        Some(vec![0..2, 3..9])
    );
    assert_eq!(
        answering(|answer| answer.found([0..9])),
        Some(vec![]),
        "two words are no word"
    );
    #[expect(clippy::reversed_empty_ranges, reason = "a system may say anything")]
    let backwards = answering(|answer| answer.found([2..0]));
    assert_eq!(backwards, Some(vec![]));
    assert_eq!(answering(drop), None, "a dropped answer marks nothing");
}

#[test]
fn a_checker_that_counts_utf16_marks_the_same_letters() {
    let owner = Owner::new();
    let answering = |text: &str, answer: fn(MisspelledReply)| {
        let spelling = Spelling::new(Answers(answer, |_| {}), owner.source.clone());
        marked(&owner, &spelling, text)
    };
    // "😀" is four bytes and two units, "й" two and one.
    let text = "😀 йцу ab";
    assert_eq!(
        answering(text, |answer| answer.found_utf16([7..9, 3..6])),
        Some(vec![5..11, 12..14])
    );
    assert_eq!(
        answering(text, |answer| answer.found_utf16([1..6, 3..10, 7..9])),
        Some(vec![12..14]),
        "a unit inside a character and one past the end name no place"
    );
    assert_eq!(
        answering("", |answer| answer.found_utf16([0..1])),
        Some(vec![])
    );
}

#[test]
fn a_menu_gets_a_few_other_words() {
    let owner = Owner::new();
    let spelling = Spelling::new(
        Answers(drop, |answer: SuggestedReply| {
            let many = (0..20).map(|n| format!("word{n}"));
            answer.found(
                ["", "thx", "the", "the", "a\nb"]
                    .map(str::to_owned)
                    .into_iter()
                    .chain(many),
            );
        }),
        owner.source.clone(),
    );
    let mut found = spelling.suggest("thx");
    owner.turn();
    assert_eq!(
        found.poll(),
        Some(Ok([
            "the", "word0", "word1", "word2", "word3", "word4", "word5", "word6"
        ]
        .map(str::to_owned)
        .to_vec()))
    );
}
