//! The languages an application is translated into, which each package states
//! so that the system offers the user a language for this application alone.

use std::fmt;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// The most languages an application lists: the most `Resource` elements an
/// `AppxManifest.xml` may hold.
const MOST: usize = 200;

/// Why a list of languages is refused.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub(crate) enum LanguagesError {
    /// The list names no language.
    #[error("`languages` is empty: name the application's own language, or leave the key out")]
    Empty,
    /// The list names more than a package may state.
    #[error("`languages` names {0} languages; a Windows package states {MOST} at most")]
    TooMany(usize),
    /// An entry is not a tag every system reads the same way.
    #[error(
        "`{0}` is not a language tag of the form `en`, `pt-BR`, `zh-Hant` or `zh-Hant-HK` \
         (a language, then a script, then a region)"
    )]
    NotATag(String),
    /// Two entries name one language.
    #[error("`languages` names `{0}` twice")]
    Twice(Language),
}

/// One language: an ISO 639 language, then a script, then a region, each of
/// the last two optional, in the case BCP 47 recommends (`zh-Hant-HK`).
///
/// Variants and extensions are refused: Android's `locale-config`, an Apple
/// `.lproj` and an Appx `Resource` agree on these three subtags alone.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Language(String);

impl Language {
    fn parse(text: &str) -> Result<Self, LanguagesError> {
        let refused = || LanguagesError::NotATag(text.to_owned());
        let mut subtags = text.split('-').peekable();
        let letters = |subtag: &str| subtag.bytes().all(|byte| byte.is_ascii_alphabetic());
        let mut tag = subtags
            .next()
            .filter(|language| matches!(language.len(), 2 | 3) && letters(language))
            .ok_or_else(refused)?
            .to_ascii_lowercase();
        if let Some(script) = subtags.next_if(|subtag| subtag.len() == 4 && letters(subtag)) {
            tag.push('-');
            tag.push_str(&script[..1].to_ascii_uppercase());
            tag.push_str(&script[1..].to_ascii_lowercase());
        }
        if let Some(region) = subtags.next_if(|subtag| {
            subtag.len() == 2 && letters(subtag)
                || subtag.len() == 3 && subtag.bytes().all(|byte| byte.is_ascii_digit())
        }) {
            tag.push('-');
            tag.push_str(&region.to_ascii_uppercase());
        }
        match subtags.next() {
            None => Ok(Self(tag)),
            Some(_) => Err(refused()),
        }
    }

    /// The tag, such as `zh-Hant-HK`: ASCII letters, digits and `-`, so it
    /// stands in XML, a property list or a file name as it is.
    #[must_use]
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Language {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// `flui.toml`'s `[app] languages`: at least one language, none twice. The
/// first is the one the application falls back to where it speaks none of
/// the user's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Vec<String>", into = "Vec<String>")]
pub(crate) struct Languages(Vec<Language>);

impl Languages {
    /// The language the application falls back to.
    #[must_use]
    pub(crate) fn fallback(&self) -> &Language {
        self.0.first().expect("BUG: a list names a language")
    }

    /// Every language, the fallback first.
    pub(crate) fn iter(&self) -> impl ExactSizeIterator<Item = &Language> {
        self.0.iter()
    }

    /// The tags joined with commas, as the application is compiled with them
    /// (`FLUI_APP_LANGUAGES`).
    #[must_use]
    pub(crate) fn joined(&self) -> String {
        let tags: Vec<&str> = self.iter().map(Language::as_str).collect();
        tags.join(",")
    }
}

impl TryFrom<Vec<String>> for Languages {
    type Error = LanguagesError;

    fn try_from(tags: Vec<String>) -> Result<Self, Self::Error> {
        if tags.is_empty() {
            return Err(LanguagesError::Empty);
        }
        if tags.len() > MOST {
            return Err(LanguagesError::TooMany(tags.len()));
        }
        let mut languages: Vec<Language> = Vec::with_capacity(tags.len());
        for tag in &tags {
            let language = Language::parse(tag)?;
            if languages.contains(&language) {
                return Err(LanguagesError::Twice(language));
            }
            languages.push(language);
        }
        Ok(Self(languages))
    }
}

impl From<Languages> for Vec<String> {
    fn from(languages: Languages) -> Self {
        languages.0.into_iter().map(|language| language.0).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn languages(tags: &[&str]) -> Result<Languages, LanguagesError> {
        Languages::try_from(tags.iter().map(|&tag| tag.to_owned()).collect::<Vec<_>>())
    }

    #[test]
    fn a_tag_is_written_in_one_case() {
        let list = languages(&["EN-us", "ar", "zh-hant-hk", "sr-LATN", "es-419", "fil"])
            .expect("languages");
        assert_eq!(list.joined(), "en-US,ar,zh-Hant-HK,sr-Latn,es-419,fil");
        assert_eq!(list.fallback().as_str(), "en-US");
    }

    #[test]
    fn a_tag_the_systems_read_apart_is_refused() {
        for tag in [
            "",
            "e",
            "english",
            "en_US",
            "en-",
            "-US",
            "en-US-x-mine",
            "de-1996",
            "en-US-Latn",
            "ar-u-nu-latn",
            "en US",
            "ру",
            "a1",
            "en-U1",
        ] {
            assert_eq!(
                languages(&["en", tag]),
                Err(LanguagesError::NotATag(tag.to_owned())),
                "{tag:?}"
            );
        }
    }

    #[test]
    fn a_list_names_each_language_once_and_not_too_many() {
        assert_eq!(languages(&[]), Err(LanguagesError::Empty));
        assert_eq!(
            languages(&["pt-BR", "en", "pt-br"]).map_err(|error| error.to_string()),
            Err("`languages` names `pt-BR` twice".to_owned())
        );
        let regions: Vec<String> = (0..=MOST).map(|region| format!("en-{region:03}")).collect();
        assert_eq!(
            Languages::try_from(regions.clone()),
            Err(LanguagesError::TooMany(MOST + 1))
        );
        assert!(Languages::try_from(regions[1..].to_vec()).is_ok());
    }
}
