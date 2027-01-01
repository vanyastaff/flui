//! `NSSpellChecker`, which every application of macOS shares: it tells the language of a text
//! by itself, among those the user chose in the settings of the keyboard.

use std::ops::Range;
use std::ptr::NonNull;

use block2::RcBlock;
use flui_foundation::panic::{AfterPanic, os_entry};
use flui_foundation::sync::CrossThreadMutex;
use flui_platform::Unsupported;
use flui_platform::capability::ProviderContext;
use flui_platform::text::spelling::{
    MisspelledReply, SpellChecker, Spelling, SpellingCapability, SuggestedReply,
};
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::NSSpellChecker;
use objc2_foundation::{
    NSArray, NSInteger, NSOrthography, NSRange, NSString, NSTextCheckingResult, NSTextCheckingType,
};

use crate::apple::main_thread;

/// The words are of no document whose ignored words AppKit would keep.
const NO_DOCUMENT: NSInteger = 0;

/// The provider's answer.
pub(crate) fn provide(ctx: &ProviderContext<'_>) -> Result<Spelling, Unsupported> {
    let mtm = main_thread::<SpellingCapability>()?;
    Ok(super::of_the_runtime(ctx, || MacSpelling { _mtm: mtm }))
}

/// Asked on the main thread, as AppKit wants. A text is checked in the system's own process,
/// and the main thread does not wait for it.
struct MacSpelling {
    _mtm: MainThreadMarker,
}

impl SpellChecker for MacSpelling {
    fn check(&self, text: String, answer: MisspelledReply) {
        let text = NSString::from_str(&text);
        // The block is called once, on a thread of AppKit's.
        let answer = CrossThreadMutex::new(Some(answer));
        let heard = RcBlock::new(
            move |_: NSInteger,
                  results: NonNull<NSArray<NSTextCheckingResult>>,
                  _: NonNull<NSOrthography>,
                  _: NSInteger| {
                os_entry(
                    "requestCheckingOfString",
                    (),
                    AfterPanic::Answer(|()| ()),
                    || {
                        let Some(answer) = answer.lock().take() else {
                            return;
                        };
                        // SAFETY: AppKit passes a live array for the time of the call.
                        let results = unsafe { results.as_ref() };
                        answer.found_utf16(results.iter().map(|result| units(result.range())));
                    },
                );
            },
        );
        // SAFETY: no options whose values could be of a wrong type; the range is the text's.
        unsafe {
            NSSpellChecker::sharedSpellChecker()
                .requestCheckingOfString_range_types_options_inSpellDocumentWithTag_completionHandler(
                    &text,
                    NSRange::new(0, text.length()),
                    NSTextCheckingType::Spelling.0,
                    None,
                    NO_DOCUMENT,
                    Some(&heard),
                );
        }
    }

    fn suggest(&self, word: String, answer: SuggestedReply) {
        let checker = NSSpellChecker::sharedSpellChecker();
        let word = NSString::from_str(&word);
        let whole = NSRange::new(0, word.length());
        let language: Option<Retained<NSString>> =
            checker.languageForWordRange_inString_orthography(whole, &word, None);
        let guesses = checker.guessesForWordRange_inString_language_inSpellDocumentWithTag(
            whole,
            &word,
            language.as_deref(),
            NO_DOCUMENT,
        );
        answer.found(guesses.iter().flatten().map(|guess| guess.to_string()));
    }

    fn learn(&self, word: String) {
        NSSpellChecker::sharedSpellChecker().learnWord(&NSString::from_str(&word));
    }

    fn learns(&self) -> bool {
        true
    }
}

fn units(range: NSRange) -> Range<usize> {
    range.location..range.location.saturating_add(range.length)
}
