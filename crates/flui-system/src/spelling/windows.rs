//! Windows' spell checkers, one per language of the user (`ISpellChecker`, Windows 8).

use std::cell::Cell;
use std::ops::Range;

use flui_platform::Unsupported;
use flui_platform::capability::ProviderContext;
use flui_platform::text::spelling::Spelling;
use windows::System::UserProfile::GlobalizationPreferences;
use windows::Win32::Foundation::S_OK;
use windows::Win32::Globalization::{
    CORRECTIVE_ACTION_DELETE, GSS_ALLOW_INHERITED_COMMON, GetLocaleInfoEx, GetStringScripts,
    ISpellChecker, ISpellCheckerFactory, LOCALE_SSCRIPTS, SpellCheckerFactory,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::core::{HSTRING, PCWSTR, PWSTR, Result};

use super::languages::{in_turn, refused_by_all};
use super::{CheckerThread, Dictionary, Words};
use crate::win32::{Apartment, ApartmentKind};

/// The most spellings read of one language: the most a menu shows.
const MOST_SPELLINGS: usize = Spelling::MAX_SUGGESTIONS;

/// The most mistakes read of one text: a field asks for a few KiB at a time.
const MOST_MISTAKES: usize = 4096;

/// The provider's answer.
#[expect(
    clippy::unnecessary_wraps,
    reason = "a provider's signature; a user without a checker sees no marks, and may add one"
)]
pub(crate) fn provide(ctx: &ProviderContext<'_>) -> std::result::Result<Spelling, Unsupported> {
    Ok(super::of_the_runtime(ctx, || {
        CheckerThread::new(|| {
            Checkers::open()
                .inspect_err(|error| tracing::warn!(%error, "Windows' spell checkers"))
                .ok()
        })
    }))
}

struct Checkers {
    languages: Vec<Language>,
    /// Left after the checkers.
    _apartment: Apartment,
}

struct Language {
    checker: ISpellChecker,
    /// Packed 4-byte ISO-15924 script tags (`"Latn"`, `"Cyrl"`), empty when Windows reports none.
    script_tags: Vec<u32>,
}

impl Checkers {
    /// The checkers of the languages in the user's settings, on this thread, which waits on
    /// calls alone.
    fn open() -> Result<Self> {
        let apartment = Apartment::enter_kind(ApartmentKind::MultiThreaded);
        // SAFETY: a call inside the apartment entered above, which outlives the object.
        let factory: ISpellCheckerFactory =
            unsafe { CoCreateInstance(&SpellCheckerFactory, None, CLSCTX_INPROC_SERVER)? };
        let languages = GlobalizationPreferences::Languages()?
            .into_iter()
            .filter_map(|tag| Language::open(&factory, &tag))
            .collect();
        Ok(Self {
            languages,
            _apartment: apartment,
        })
    }

    fn speaking<'a>(&'a self, word: &str) -> impl Iterator<Item = &'a Language> {
        let mut buf = [0_u32; 16];
        let units: Vec<u16> = word.encode_utf16().collect();
        let len = scripts_of_utf16(&units, &mut buf);
        self.languages
            .iter()
            .filter(move |language| language.speaks_tags(&buf[..len]))
    }
}

impl Language {
    fn open(factory: &ISpellCheckerFactory, tag: &HSTRING) -> Option<Self> {
        // SAFETY: a live COM object of this apartment, and a string that outlives the call.
        let supported = unsafe { factory.IsSupported(tag) }.ok()?;
        if !supported.as_bool() {
            return None;
        }
        // SAFETY: as above.
        let checker = unsafe { factory.CreateSpellChecker(tag) }.ok()?;
        let scripts = filled(|buffer| {
            // SAFETY: the name is terminated and outlives the call, and the buffer is
            // borrowed for it with its length.
            unsafe { GetLocaleInfoEx(tag, LOCALE_SSCRIPTS, buffer) }
        });
        let script_tags = parts(&scripts).filter_map(pack_script_tag).collect();
        Some(Self {
            checker,
            script_tags,
        })
    }

    /// Whether the language is written in each of `word_tags`. It says nothing of a word in
    /// another, and one the system names no script of speaks for every word.
    fn speaks_tags(&self, word_tags: &[u32]) -> bool {
        self.script_tags.is_empty()
            || word_tags
                .iter()
                .all(|script| self.script_tags.contains(script))
    }

    /// The UTF-16 units of the words of `text` it refuses.
    fn refused(&self, text: &HSTRING) -> Vec<Range<usize>> {
        let mut refused = Vec::new();
        // SAFETY: a live COM object of this apartment, and a string that outlives the call.
        let Ok(errors) = (unsafe { self.checker.ComprehensiveCheck(text) }) else {
            return refused;
        };
        while refused.len() < MOST_MISTAKES {
            let mut error = None;
            // SAFETY: the out parameter is a live local; the call answers `S_FALSE` and sets
            // none at the end.
            if unsafe { errors.Next(&raw mut error) } != S_OK {
                break;
            }
            let Some(error) = error else {
                break;
            };
            // SAFETY: three reads of a live COM object of this apartment.
            let read = unsafe {
                error
                    .StartIndex()
                    .and_then(|start| Ok((start, error.Length()?, error.CorrectiveAction()?)))
            };
            let Ok((start, length, action)) = read else {
                break;
            };
            // A word written twice is spelled right.
            if action != CORRECTIVE_ACTION_DELETE {
                let start = start as usize;
                refused.push(start..start.saturating_add(length as usize));
            }
        }
        refused
    }

    fn suggest(&self, word: &HSTRING) -> Vec<String> {
        let mut found = Vec::new();
        // SAFETY: a live COM object of this apartment, and a string that outlives the call.
        let Ok(spellings) = (unsafe { self.checker.Suggest(word) }) else {
            return found;
        };
        while found.len() < MOST_SPELLINGS {
            let mut spelling = [PWSTR::null()];
            // SAFETY: the array of one element is a live local; at the end the call answers
            // `S_FALSE` and sets none.
            if unsafe { spellings.Next(&mut spelling, None) } != S_OK || spelling[0].is_null() {
                break;
            }
            // SAFETY: the call above gave a terminated string that is this caller's to free,
            // read before it is freed once.
            let text = unsafe {
                let text = spelling[0].to_string();
                CoTaskMemFree(Some(spelling[0].as_ptr().cast_const().cast()));
                text
            };
            found.extend(text);
        }
        found
    }
}

impl Dictionary for Checkers {
    fn check(&mut self, text: &str) -> Words {
        // A terminator inside would hide the rest: a space has its place.
        let units: Vec<u16> = text
            .encode_utf16()
            .map(|unit| if unit == 0 { u16::from(b' ') } else { unit })
            .collect();
        let text = HSTRING::from_wide(&units);
        let refused: Vec<_> = self
            .languages
            .iter()
            .map(|language| language.refused(&text))
            .collect();
        let cached: Cell<((usize, usize), [u32; 16], usize)> =
            Cell::new(((usize::MAX, usize::MAX), [0; 16], 0));
        let speaks = |language: usize, word: &Range<usize>| {
            let span = (word.start, word.end);
            let (last_span, mut tags, mut len) = cached.get();
            if last_span != span {
                let slice = units.get(word.clone()).unwrap_or_default();
                len = scripts_of_utf16(slice, &mut tags);
                cached.set((span, tags, len));
            }
            self.languages[language].speaks_tags(&tags[..len])
        };
        Words::Utf16(refused_by_all(&refused, speaks))
    }

    fn suggest(&mut self, word: &str) -> Vec<String> {
        let text = HSTRING::from(word);
        in_turn(
            self.speaking(word)
                .map(|language| language.suggest(&text))
                .collect(),
        )
    }

    fn learn(&mut self, word: &str) {
        let text = HSTRING::from(word);
        if let Some(language) = self.speaking(word).next() {
            // SAFETY: a live COM object of this apartment, and a string that outlives the call.
            if let Err(error) = unsafe { language.checker.Add(&text) } {
                // Not the word, which is the user's.
                tracing::warn!(%error, "the user's word was not written down");
            }
        }
    }
}

/// Packs a 4-ASCII-byte ISO-15924 script tag (`"Latn"`) into a `u32`.
fn pack_script_tag(tag: &str) -> Option<u32> {
    let bytes: [u8; 4] = tag.as_bytes().try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

/// Extracts packed 4-byte ISO-15924 script tags directly from a UTF-16 word slice without
/// allocating intermediate `String`, `Vec<u16>`, or `HSTRING` buffers.
fn scripts_of_utf16(units: &[u16], out: &mut [u32; 16]) -> usize {
    if units.is_empty() {
        return 0;
    }
    let Ok(length) = i32::try_from(units.len()) else {
        return 0;
    };
    let mut buffer = [0_u16; 128];
    // SAFETY: `units` is valid for `length` UTF-16 code units (`length > 0`, so `GetStringScripts`
    // reads exactly `length` units without requiring a trailing NUL), and `buffer` is stack-live.
    let written = usize::try_from(unsafe {
        GetStringScripts(
            GSS_ALLOW_INHERITED_COMMON,
            PCWSTR(units.as_ptr()),
            length,
            Some(&mut buffer),
        )
    })
    .unwrap_or_default();
    let slice = &buffer[..written.saturating_sub(1).min(buffer.len())];
    let mut count = 0;
    for chunk in slice.split(|&u| u == u16::from(b';')) {
        if let [a, b, c, d] = *chunk
            && let (Ok(a), Ok(b), Ok(c), Ok(d)) = (
                u8::try_from(a),
                u8::try_from(b),
                u8::try_from(c),
                u8::try_from(d),
            )
        {
            let bytes = [a, b, c, d];
            if !matches!(&bytes, b"Zyyy" | b"Qaii" | b"Zinh") && count < out.len() {
                out[count] = u32::from_le_bytes(bytes);
                count += 1;
            }
        }
    }
    count
}

/// The scripts of `word`, each before a `;`: `Latn;`. Marks and signs of every script are none.
#[cfg(test)]
fn scripts_of(word: &str) -> String {
    let units: Vec<u16> = word.encode_utf16().collect();
    let Ok(length) = i32::try_from(units.len()) else {
        return String::new();
    };
    let text = HSTRING::from_wide(&units);
    filled(|buffer| {
        // SAFETY: the string outlives the call and has `length` units, and the buffer is
        // borrowed for it with its length.
        unsafe { GetStringScripts(GSS_ALLOW_INHERITED_COMMON, &text, length, buffer) }
    })
}

/// The names of scripts in one of the system's lists, without the ones for "of any".
fn parts(scripts: &str) -> impl Iterator<Item = &str> {
    scripts
        .split(';')
        .filter(|script| !matches!(*script, "" | "Zyyy" | "Qaii" | "Zinh"))
}

/// The string `read` writes into a buffer and answers the length of, its terminator counted;
/// empty where it fails. No language is written in more than a few scripts.
fn filled(read: impl FnOnce(Option<&mut [u16]>) -> i32) -> String {
    let mut buffer = [0; 128];
    let length = usize::try_from(read(Some(&mut buffer))).unwrap_or_default();
    String::from_utf16_lossy(&buffer[..length.saturating_sub(1).min(buffer.len())])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_is_of_the_scripts_of_its_letters() {
        assert_eq!(parts(&scripts_of("don't")).collect::<Vec<_>>(), ["Latn"]);
        assert_eq!(parts(&scripts_of("привет")).collect::<Vec<_>>(), ["Cyrl"]);
        assert_eq!(parts(&scripts_of("-")).count(), 0);
    }

    #[test]
    fn the_checker_of_a_language_answers_the_words_it_refuses() {
        let mut checkers = Checkers::open().expect("Windows has its checkers");
        // Every edition has English, whatever languages its user reads.
        // SAFETY: a call inside the apartment that `checkers` holds.
        let factory: ISpellCheckerFactory =
            unsafe { CoCreateInstance(&SpellCheckerFactory, None, CLSCTX_INPROC_SERVER) }
                .expect("as above");
        let english = Language::open(&factory, &HSTRING::from("en-US")).expect("English");
        checkers.languages = vec![english];
        let Words::Utf16(words) = checkers.check("A flowerr wurd, привет") else {
            panic!("Windows counts UTF-16 units");
        };
        assert!(words.contains(&(2..9)), "{words:?}");
        assert!(checkers.suggest("flowerr").contains(&"flower".to_owned()));
        let Words::Utf16(words) = checkers.check("the the") else {
            panic!("Windows counts UTF-16 units");
        };
        assert_eq!(words, []);
    }
}
