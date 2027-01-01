//! `UITextChecker`, one for every language of the user's that iOS has words of.

use std::ops::Range;

use flui_platform::Unsupported;
use flui_platform::capability::ProviderContext;
use flui_platform::text::spelling::{
    MisspelledReply, SpellChecker, Spelling, SpellingCapability, SuggestedReply,
};
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_foundation::{NSCharacterSet, NSLocale, NSNotFound, NSRange, NSString};
use objc2_ui_kit::UITextChecker;

use super::languages::{in_turn, refused_by_all, the_users};
use crate::apple::main_thread;

/// The provider's answer.
pub(crate) fn provide(ctx: &ProviderContext<'_>) -> Result<Spelling, Unsupported> {
    let mtm = main_thread::<SpellingCapability>()?;
    Ok(super::of_the_runtime(ctx, || IOSSpelling::new(mtm)))
}

/// Asked and answering on the main thread, which UIKit's classes belong to: the texts are a
/// field's lines, a few KiB at most.
struct IOSSpelling {
    checker: Retained<UITextChecker>,
    languages: Vec<Language>,
    mtm: MainThreadMarker,
}

struct Language {
    tag: Retained<NSString>,
    letters: Retained<NSCharacterSet>,
}

impl IOSSpelling {
    fn new(mtm: MainThreadMarker) -> Self {
        let strings = |tags: &objc2_foundation::NSArray<NSString>| -> Vec<String> {
            tags.iter().map(|tag| tag.to_string()).collect()
        };
        let preferred = strings(&NSLocale::preferredLanguages());
        let known = strings(&UITextChecker::availableLanguages(mtm));
        let languages = the_users(&preferred, &known).into_iter().map(|tag| {
            let tag = NSString::from_str(tag);
            Language {
                letters: NSLocale::localeWithLocaleIdentifier(&tag).exemplarCharacterSet(),
                tag,
            }
        });
        Self {
            languages: languages.collect(),
            checker: UITextChecker::new(mtm),
            mtm,
        }
    }
}

impl Language {
    /// Whether the language is written in the letters of `word`: it says nothing of another.
    fn speaks(&self, word: &str) -> bool {
        word.chars()
            .filter(|c| c.is_alphabetic())
            .flat_map(char::to_lowercase)
            .all(|c| self.letters.longCharacterIsMember(u32::from(c)))
    }

    /// The UTF-16 units of the words of `text` it refuses.
    fn refused(&self, checker: &UITextChecker, text: &NSString) -> Vec<Range<usize>> {
        let length = text.length();
        let whole = NSRange::new(0, length);
        let mut refused = Vec::new();
        let mut from = 0;
        while from < length {
            let word = checker.rangeOfMisspelledWordInString_range_startingAt_wrap_language(
                text,
                whole,
                from.cast_signed(),
                false,
                &self.tag,
            );
            let end = word.location.saturating_add(word.length);
            // An answer that goes no further would be asked for for ever.
            if word.location == NSNotFound.cast_unsigned() || end <= from {
                break;
            }
            refused.push(word.location..end);
            from = end;
        }
        refused
    }
}

impl SpellChecker for IOSSpelling {
    fn check(&self, text: String, answer: MisspelledReply) {
        let string = NSString::from_str(&text);
        let refused: Vec<_> = self
            .languages
            .iter()
            .map(|language| language.refused(&self.checker, &string))
            .collect();
        let units: Vec<u16> = text.encode_utf16().collect();
        answer.found_utf16(refused_by_all(&refused, |language, word| {
            let word = units.get(word.clone()).unwrap_or_default();
            self.languages[language].speaks(&String::from_utf16_lossy(word))
        }));
    }

    fn suggest(&self, word: String, answer: SuggestedReply) {
        let string = NSString::from_str(&word);
        let whole = NSRange::new(0, string.length());
        let speaking = self
            .languages
            .iter()
            .filter(|language| language.speaks(&word));
        let guesses = speaking.map(|language| {
            let guesses =
                self.checker
                    .guessesForWordRange_inString_language(whole, &string, &language.tag);
            guesses
                .iter()
                .flatten()
                .map(|guess| guess.to_string())
                .collect()
        });
        answer.found(in_turn(guesses.collect()));
    }

    fn learn(&self, word: String) {
        UITextChecker::learnWord(&NSString::from_str(&word), self.mtm);
    }

    fn learns(&self) -> bool {
        true
    }
}
