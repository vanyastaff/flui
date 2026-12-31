//! The language a text is written in.

use std::fmt;
use std::num::NonZeroU16;
use std::str::FromStr;

use parley::style::Language;
use smallvec::SmallVec;

/// The language a text is written in: what a font is asked for the glyph forms of, and what the
/// faces of its Han characters are picked by (ADR-0574).
///
/// It is parsed from a BCP 47 tag, of which it keeps the language, the script and the region. The
/// other subtags are checked and left out, since the shaper takes no more. The shape of a tag is checked
/// and not its place in the registry, so `jp` is parsed and picks nothing. A `_` separates as a `-` does,
/// and two tags that differ in case alone are equal.
///
/// ```
/// use flui_painting::typography::{TextLanguage, TextStyle};
///
/// let serbian: TextLanguage = "sr-Cyrl-RS".parse()?;
/// let style = TextStyle::new().with_language(serbian);
/// assert_eq!(style.language(), Some(serbian));
/// assert!("Serbian".parse::<TextLanguage>().is_err());
/// # Ok::<(), flui_painting::typography::InvalidTextLanguage>(())
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(try_from = "String", into = "String")
)]
pub struct TextLanguage {
    /// Three letters of five bits, the first one highest.
    language: NonZeroU16,
    /// Four letters of five bits, then the region in twelve: a number and one, or
    /// [`Self::LETTERS`] and two letters.
    script_and_region: [u16; 2],
}

// Every text on a page holds the one around it.
const _: () = assert!(size_of::<Option<TextLanguage>>() == 6);

/// A tag that names no language a text can be shaped in: a malformed one, a private-use one, or
/// one with an extended language (`zh-yue`, whose own tag is `yue`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("not the BCP 47 tag of a language a text can be shaped in")]
#[non_exhaustive]
pub struct InvalidTextLanguage {}

impl TextLanguage {
    const LETTERS: u32 = 1 << 11;

    fn of(language: Language) -> Option<Self> {
        let letters = |subtag: &str| {
            subtag.bytes().fold(0, |packed, letter| {
                packed << 5 | u32::from(letter.to_ascii_lowercase() - b'a' + 1)
            })
        };
        let script = language.script().map_or(0, letters);
        let region = match language.region() {
            None => 0,
            Some(region) => match region.parse::<u32>() {
                Ok(number) => number + 1,
                Err(_) => Self::LETTERS + letters(region),
            },
        };
        let script_and_region = script << 12 | region;
        Some(Self {
            language: NonZeroU16::new(u16::try_from(letters(language.language())).ok()?)?,
            script_and_region: [
                u16::try_from(script_and_region >> 16).ok()?,
                u16::try_from(script_and_region & 0xFFFF).ok()?,
            ],
        })
    }

    /// Its language subtag where that has two letters, as most have; in lower case.
    #[cfg(feature = "english-hyphenation")]
    pub(crate) fn two_letters(self) -> Option<[u8; 2]> {
        let packed = self.language.get();
        let letter = |packed: u16| u8::try_from(packed & 31).map_or(0, |letter| b'a' - 1 + letter);
        (packed >> 10 == 0 && packed >> 5 != 0).then(|| [letter(packed >> 5), letter(packed)])
    }

    #[expect(
        clippy::expect_used,
        reason = "a value is made only from a tag Parley parsed, and gives that tag back"
    )]
    pub(crate) fn to_parley(self) -> Language {
        fn letters(tag: &mut SmallVec<[u8; Language::MAX_LEN]>, packed: u32) {
            let letters = [15, 10, 5, 0].map(|shift| packed >> shift & 31);
            let letters = letters.into_iter().filter(|letter| *letter != 0);
            tag.extend(
                letters
                    .filter_map(|letter| u8::try_from(letter).ok())
                    .map(|letter| b'a' - 1 + letter),
            );
        }
        let [high, low] = self.script_and_region.map(u32::from);
        let (script, region) = (high << 4 | low >> 12, low & 0xFFF);
        let mut tag = SmallVec::<[u8; Language::MAX_LEN]>::new();
        letters(&mut tag, u32::from(self.language.get()));
        if script != 0 {
            tag.push(b'-');
            letters(&mut tag, script);
        }
        if region >= Self::LETTERS {
            tag.push(b'-');
            letters(&mut tag, region - Self::LETTERS);
        } else if let Some(number) = region.checked_sub(1) {
            tag.push(b'-');
            tag.extend(
                [number / 100, number / 10 % 10, number % 10]
                    .into_iter()
                    .filter_map(|digit| u8::try_from(digit).ok())
                    .map(|digit| b'0' + digit),
            );
        }
        let tag = std::str::from_utf8(&tag).expect("BUG: a tag is letters, digits and hyphens");
        Language::parse(tag).expect("BUG: a packed tag was parsed from one")
    }
}

impl FromStr for TextLanguage {
    type Err = InvalidTextLanguage;

    fn from_str(tag: &str) -> Result<Self, Self::Err> {
        // The parser of Parley skips an empty subtag.
        if tag.split(['-', '_']).any(str::is_empty) {
            return Err(InvalidTextLanguage {});
        }
        let language = Language::parse(tag).map_err(|_| InvalidTextLanguage {})?;
        Self::of(language).ok_or(InvalidTextLanguage {})
    }
}

impl fmt::Display for TextLanguage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.to_parley().as_str())
    }
}

impl fmt::Debug for TextLanguage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("TextLanguage")
            .field(&self.to_parley().as_str())
            .finish()
    }
}

#[cfg(feature = "serde")]
impl TryFrom<String> for TextLanguage {
    type Error = InvalidTextLanguage;

    fn try_from(tag: String) -> Result<Self, Self::Error> {
        tag.parse::<Self>()
    }
}

#[cfg(feature = "serde")]
impl From<TextLanguage> for String {
    fn from(language: TextLanguage) -> Self {
        language.to_string()
    }
}
