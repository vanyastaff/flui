//! Complete language identity for resource selection and platform observations.

use flui_foundation::ShortSort as _;
use language_tags::LanguageTag;
use std::{fmt, str::FromStr};

use super::writing_direction::is_right_to_left;

/// A malformed language identifier or component combination.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("invalid language tag")]
pub struct InvalidLocale;

/// A syntactically validated BCP 47 language tag.
///
/// Variants, extensions and private-use subtags remain part of equality and
/// serialization. Parsing normalizes casing and accepts legacy `_` separators.
/// Historical `in`/`iw`/`ji` language aliases and six deprecated region aliases
/// retain their preferred spellings. This is not CLDR maximization or registry
/// validation. Explicit scripts are retained.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Locale(LanguageTag);

/// The deprecated language codes `Locale` respells, each beside the code it
/// becomes (IANA's registry). `Locale`'s parser, [`Locale::same_language`] and
/// [`Locale::is_preferred_tag`] read this one table.
const LANGUAGE_ALIASES: [(&str, &str); 3] = [("in", "id"), ("iw", "he"), ("ji", "yi")];

/// The deprecated region codes `Locale` respells, each beside the code it
/// becomes.
const REGION_ALIASES: [(&str, &str); 6] = [
    ("BU", "MM"),
    ("DD", "DE"),
    ("FX", "FR"),
    ("TP", "TL"),
    ("YD", "YE"),
    ("ZR", "CD"),
];

/// Whether two byte strings are equal, in a `const`.
const fn bytes_equal(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut at = 0;
    while at < left.len() {
        if left[at] != right[at] {
            return false;
        }
        at += 1;
    }
    true
}

/// The preferred code for `code` from `table`, or `code` itself.
const fn alias<'a>(table: &[(&'static str, &'static str)], code: &'a str) -> &'a str {
    let mut at = 0;
    while at < table.len() {
        if bytes_equal(table[at].0.as_bytes(), code.as_bytes()) {
            return table[at].1;
        }
        at += 1;
    }
    code
}

/// Whether `code` is one of `table`'s deprecated codes.
const fn is_deprecated(table: &[(&'static str, &'static str)], code: &[u8]) -> bool {
    let mut at = 0;
    while at < table.len() {
        if bytes_equal(table[at].0.as_bytes(), code) {
            return true;
        }
        at += 1;
    }
    false
}

/// The preferred code for the bytes `code` from `table`, or `code` itself.
const fn alias_bytes<'a>(table: &[(&'static str, &'static str)], code: &'a [u8]) -> &'a [u8] {
    let mut at = 0;
    while at < table.len() {
        if bytes_equal(table[at].0.as_bytes(), code) {
            return table[at].1.as_bytes();
        }
        at += 1;
    }
    code
}

/// [`Locale::same_language`] over the bytes of two tags.
pub(crate) const fn same_language_bytes(left: &[u8], right: &[u8]) -> bool {
    bytes_equal(
        alias_bytes(&LANGUAGE_ALIASES, first_subtag(left)),
        alias_bytes(&LANGUAGE_ALIASES, first_subtag(right)),
    )
}
const fn language_alias(language: &str) -> &str {
    alias(&LANGUAGE_ALIASES, language)
}

const fn region_alias(region: &str) -> &str {
    alias(&REGION_ALIASES, region)
}

/// The first subtag of `tag`: its bytes up to the first `-`.
const fn first_subtag(bytes: &[u8]) -> &[u8] {
    let mut end = 0;
    while end < bytes.len() && bytes[end] != b'-' {
        end += 1;
    }
    bytes.split_at(end).0
}

/// Whether `tag` is a pack's tag (ADR-0550 §1): a language of two or three
/// lower-case letters, then a script in title case, then a region of two
/// upper-case letters or three digits, each but the language optional, with
/// `-` between them and nothing after. A deprecated code is accepted where
/// `deprecated` says so.
pub(crate) const fn is_tag_of_three_subtags(tag: &[u8], deprecated: bool) -> bool {
    // The subtags' bounds: at most three, each found by its `-`.
    let mut starts = [0usize; 3];
    let mut ends = [0usize; 3];
    let mut count = 0;
    let mut start = 0;
    let mut at = 0;
    while at <= tag.len() {
        if at == tag.len() || tag[at] == b'-' {
            if count == 3 || at == start {
                return false;
            }
            starts[count] = start;
            ends[count] = at;
            count += 1;
            start = at + 1;
        }
        at += 1;
    }
    let language = tag.split_at(ends[0]).0;
    if !(language.len() == 2 || language.len() == 3) || !all_bytes(language, Class::Lower) {
        return false;
    }
    if !deprecated && is_deprecated(&LANGUAGE_ALIASES, language) {
        return false;
    }
    let mut next = 1;
    if next < count {
        let subtag = tag.split_at(ends[next]).0.split_at(starts[next]).1;
        if subtag.len() == 4 {
            let (first, rest) = subtag.split_at(1);
            if !all_bytes(first, Class::Upper) || !all_bytes(rest, Class::Lower) {
                return false;
            }
            next += 1;
        }
    }
    if next < count {
        let subtag = tag.split_at(ends[next]).0.split_at(starts[next]).1;
        let region = (subtag.len() == 2 && all_bytes(subtag, Class::Upper))
            || (subtag.len() == 3 && all_bytes(subtag, Class::Digit));
        if !region || (!deprecated && is_deprecated(&REGION_ALIASES, subtag)) {
            return false;
        }
        next += 1;
    }
    next == count
}

/// A class of ASCII bytes a subtag is made of.
#[derive(Clone, Copy)]
enum Class {
    Lower,
    Upper,
    Digit,
}

const fn all_bytes(bytes: &[u8], class: Class) -> bool {
    let mut at = 0;
    while at < bytes.len() {
        let byte = bytes[at];
        let fits = match class {
            Class::Lower => byte.is_ascii_lowercase(),
            Class::Upper => byte.is_ascii_uppercase(),
            Class::Digit => byte.is_ascii_digit(),
        };
        if !fits {
            return false;
        }
        at += 1;
    }
    true
}

impl FromStr for Locale {
    type Err = InvalidLocale;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let input = input.replace('_', "-");
        // The upstream private-use fast path does not check subtag lengths or
        // empty segments. Enforce the shared lexical boundary before parsing.
        if input.split('-').any(|part| {
            part.is_empty() || part.len() > 8 || !part.bytes().all(|b| b.is_ascii_alphanumeric())
        }) {
            return Err(InvalidLocale);
        }
        let parsed = LanguageTag::parse(&input).map_err(|_| InvalidLocale)?;
        #[expect(
            clippy::disallowed_types,
            reason = "keyed by subtags of a tag read from outside the process"
        )]
        let mut variants = std::collections::HashSet::new();
        #[expect(
            clippy::disallowed_types,
            reason = "keyed by subtags of a tag read from outside the process"
        )]
        let mut extensions = std::collections::HashSet::new();
        if parsed.variant_subtags().any(|part| !variants.insert(part))
            || parsed
                .extension_subtags()
                .any(|(key, _)| !extensions.insert(key))
        {
            return Err(InvalidLocale);
        }
        let language = language_alias(parsed.primary_language());
        let region = parsed.region();
        if language == parsed.primary_language()
            && region.is_none_or(|value| region_alias(value) == value)
        {
            return Ok(Self(parsed));
        }
        let mut normalized = language.to_owned();
        let mut region_pending = region;
        for part in parsed.as_str()[parsed.primary_language().len()..]
            .split('-')
            .skip(1)
        {
            normalized.push('-');
            if region_pending == Some(part) {
                normalized.push_str(region_alias(part));
                region_pending = None;
            } else {
                normalized.push_str(part);
            }
        }
        LanguageTag::parse(&normalized)
            .map(Self)
            .map_err(|_| InvalidLocale)
    }
}

impl Locale {
    /// Create a language and optional region identifier.
    ///
    /// # Errors
    /// Rejects malformed components; use string parsing for full language tags.
    pub fn try_new(
        language: impl AsRef<str>,
        country: Option<impl AsRef<str>>,
    ) -> Result<Self, InvalidLocale> {
        Self::with_script(language, country, None::<&str>)
    }

    /// Create a language, optional region and optional script identifier.
    ///
    /// # Errors
    /// Rejects malformed components and components supplied in the wrong role.
    pub fn with_script(
        language: impl AsRef<str>,
        country: Option<impl AsRef<str>>,
        script: Option<impl AsRef<str>>,
    ) -> Result<Self, InvalidLocale> {
        let language = language.as_ref().to_ascii_lowercase();
        let country = country
            .as_ref()
            .map(|value| value.as_ref().to_ascii_uppercase());
        let script = script.as_ref().map(AsRef::as_ref);
        let mut tag = language.clone();
        for part in [script, country.as_deref()].into_iter().flatten() {
            tag.push('-');
            tag.push_str(part);
        }
        let locale: Self = tag.parse()?;
        if locale.language() != language_alias(&language)
            || locale.country() != country.as_deref().map(region_alias)
            || !match (locale.script(), script) {
                (Some(actual), Some(authored)) => actual.eq_ignore_ascii_case(authored),
                (None, None) => true,
                _ => false,
            }
            || language.contains('-')
            || language.contains('_')
            || locale.0.variant().is_some()
            || locale.0.extension().is_some()
            || locale.0.private_use().is_some()
            || locale.0.extended_language().is_some()
        {
            return Err(InvalidLocale);
        }
        Ok(locale)
    }

    /// Whether the first subtags of two tags name one language, a deprecated
    /// code and its replacement alike (`iw` and `he`): the comparison by
    /// which a pack's language and a declared language are matched
    /// (ADR-0550 §4). The subtags are compared as bytes, as a tag in its
    /// preferred spelling writes them.
    #[must_use]
    pub const fn same_language(left: &str, right: &str) -> bool {
        same_language_bytes(left.as_bytes(), right.as_bytes())
    }

    /// Whether `tag` is spelled as a message pack's tag is (ADR-0550 §1): a
    /// language of two or three lower-case letters, then a script in title
    /// case, then a region of two upper-case letters or three digits, the
    /// last two optional, with `-` between them, and no deprecated code
    /// `Locale` respells. Every such tag parses to itself; a variant, an
    /// extension, another case or `_` is refused.
    #[must_use]
    pub const fn is_preferred_tag(tag: &str) -> bool {
        is_tag_of_three_subtags(tag.as_bytes(), false)
    }

    /// The value of a keyword of the `u` extension (`latn` for `nu` in
    /// `ar-u-nu-latn`), its subtags joined by `-` as the tag writes them;
    /// `None` where the tag has no such keyword.
    #[must_use]
    pub fn unicode_keyword(&self, key: &str) -> Option<&str> {
        let tag = self.0.as_str();
        // Each subtag with the byte offset it starts at.
        let mut start = 0;
        let mut parts = tag.split('-').map(|part| {
            let at = start;
            start += part.len() + 1;
            (at, part)
        });
        // Skip to the `u` singleton; a private-use part ends the search.
        loop {
            let (_, part) = parts.next()?;
            if part.eq_ignore_ascii_case("x") {
                return None;
            }
            if part.eq_ignore_ascii_case("u") {
                break;
            }
        }
        let mut value: Option<(usize, usize)> = None;
        let mut in_key = false;
        for (at, part) in parts {
            match part.len() {
                1 => break,
                2 if in_key => break,
                2 => in_key = part.eq_ignore_ascii_case(key),
                _ if in_key => {
                    let end = at + part.len();
                    value = Some(value.map_or((at, end), |(first, _)| (first, end)));
                }
                _ => {}
            }
        }
        value.and_then(|(start, end)| tag.get(start..end))
    }
    /// Language component; grandfathered and private-use-only tags retain their full identity.
    #[must_use]
    pub fn language(&self) -> &str {
        self.0.primary_language()
    }
    /// Optional region component.
    #[must_use]
    pub fn country(&self) -> Option<&str> {
        self.0.region()
    }
    /// Optional script component.
    #[must_use]
    pub fn script(&self) -> Option<&str> {
        self.0.script()
    }
    /// Complete normalized BCP 47 tag, including variants and extensions.
    #[must_use]
    pub fn to_language_tag(&self) -> String {
        self.0.as_str().to_owned()
    }
    /// Whether text in this locale runs left to right.
    #[must_use]
    pub fn is_ltr(&self) -> bool {
        !self.is_rtl()
    }
    /// Whether text in this locale runs right to left: its script says so
    /// where the tag names one (`pa-Arab`, and not `ur-Latn`), and otherwise
    /// the script its language is usually written in where its region is, by
    /// CLDR (`pa-PK`, and not `pa-IN`).
    #[must_use]
    pub fn is_rtl(&self) -> bool {
        is_right_to_left(self.language(), self.script(), self.country())
    }

    /// [`is_rtl`](Self::is_rtl) of the locale `tag` spells as a language, a
    /// script and a region, the last two optional, without building it: a
    /// message pack's tag (ADR-0550 §1), read on every message resolved.
    #[doc(hidden)]
    #[must_use]
    pub fn tag_is_rtl(tag: &str) -> bool {
        let mut subtags = tag.split('-');
        let language = subtags.next().unwrap_or_default();
        let mut script = None;
        let mut region = None;
        for subtag in subtags {
            if subtag.len() == 4 {
                script = Some(subtag);
            } else {
                region = Some(subtag);
            }
        }
        is_right_to_left(language, script, region)
    }
    /// Parse a full language tag, returning `None` for malformed input.
    #[must_use]
    pub fn from_language_tag(tag: &str) -> Option<Self> {
        tag.parse().ok()
    }

    /// This locale with `keywords` added to its `u` extension, each a key and
    /// its value. A key the locale already carries keeps its value. The
    /// extensions stay in singleton order and the keywords in key order, as
    /// canonical form has them. A tag with no language subtag first (a
    /// private-use or irregular grandfathered tag), or one that does not
    /// parse with the keywords added, is returned as it is.
    pub(crate) fn with_unicode_keywords(&self, keywords: &[(&str, String)]) -> Self {
        let tag = self.0.as_str();
        let subtags: Vec<&str> = tag.split('-').collect();
        if keywords.is_empty() || subtags.first().is_none_or(|first| first.len() == 1) {
            return self.clone();
        }
        // The subtags before the first singleton, the extensions by
        // singleton, and the private-use part from its `x` on.
        let prefix_end = subtags
            .iter()
            .position(|part| part.len() == 1)
            .unwrap_or(subtags.len());
        let mut extensions: Vec<(String, Vec<&str>)> = Vec::new();
        let mut private_use: &[&str] = &[];
        let mut at = prefix_end;
        while at < subtags.len() {
            let singleton = subtags[at].to_ascii_lowercase();
            if singleton == "x" {
                private_use = &subtags[at..];
                break;
            }
            let end = subtags[at + 1..]
                .iter()
                .position(|part| part.len() == 1)
                .map_or(subtags.len(), |offset| at + 1 + offset);
            extensions.push((singleton, subtags[at + 1..end].to_vec()));
            at = end;
        }
        let u = if let Some(index) = extensions
            .iter()
            .position(|(singleton, _)| singleton == "u")
        {
            index
        } else {
            extensions.push(("u".to_owned(), Vec::new()));
            extensions.len() - 1
        };
        // The `u` extension: attributes (three to eight characters) first,
        // then keywords, each a two-character key and its value subtags.
        let body = &extensions[u].1;
        let attributes_end = body
            .iter()
            .position(|part| part.len() == 2)
            .unwrap_or(body.len());
        let mut merged: Vec<(String, Vec<String>)> = Vec::new();
        for part in &body[attributes_end..] {
            if part.len() == 2 {
                merged.push((part.to_ascii_lowercase(), Vec::new()));
            } else if let Some((_, values)) = merged.last_mut() {
                values.push((*part).to_owned());
            }
        }
        for (key, value) in keywords {
            if !merged.iter().any(|(present, _)| present == key) {
                merged.push(((*key).to_owned(), vec![value.clone()]));
            }
        }
        merged.sort_short_by(|(left, _), (right, _)| left.cmp(right));
        let mut u_body: Vec<String> = body[..attributes_end]
            .iter()
            .map(|part| (*part).to_owned())
            .collect();
        for (key, values) in merged {
            u_body.push(key);
            u_body.extend(values);
        }
        extensions.sort_short_by(|(left, _), (right, _)| left.cmp(right));

        let mut rebuilt = subtags[..prefix_end].join("-");
        for (singleton, body) in &extensions {
            rebuilt.push('-');
            rebuilt.push_str(singleton);
            if singleton == "u" {
                for part in &u_body {
                    rebuilt.push('-');
                    rebuilt.push_str(part);
                }
            } else {
                for part in body {
                    rebuilt.push('-');
                    rebuilt.push_str(part);
                }
            }
        }
        for part in private_use {
            rebuilt.push('-');
            rebuilt.push_str(part);
        }
        rebuilt.parse::<Self>().unwrap_or_else(|_| self.clone())
    }
    /// English (United States).
    #[must_use]
    pub fn en_us() -> Self {
        "en-US".parse().expect("BUG: valid built-in locale")
    }
    /// English (United Kingdom).
    #[must_use]
    pub fn en_gb() -> Self {
        "en-GB".parse().expect("BUG: valid built-in locale")
    }
    /// Spanish (Spain).
    #[must_use]
    pub fn es_es() -> Self {
        "es-ES".parse().expect("BUG: valid built-in locale")
    }
    /// French (France).
    #[must_use]
    pub fn fr_fr() -> Self {
        "fr-FR".parse().expect("BUG: valid built-in locale")
    }
    /// German (Germany).
    #[must_use]
    pub fn de_de() -> Self {
        "de-DE".parse().expect("BUG: valid built-in locale")
    }
    /// Chinese (China).
    #[must_use]
    pub fn zh_cn() -> Self {
        "zh-CN".parse().expect("BUG: valid built-in locale")
    }
    /// Japanese (Japan).
    #[must_use]
    pub fn ja_jp() -> Self {
        "ja-JP".parse().expect("BUG: valid built-in locale")
    }
}

impl fmt::Display for Locale {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0.as_str())
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for Locale {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.0.as_str())
    }
}
#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for Locale {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let tag = <String as serde::Deserialize>::deserialize(deserializer)?;
        tag.parse().map_err(serde::de::Error::custom)
    }
}
