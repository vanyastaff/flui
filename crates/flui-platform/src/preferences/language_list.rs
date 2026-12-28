//! [`LanguageList`]: the languages an application's build declares, read once.

use super::locale::{Locale, is_tag_of_three_subtags, same_language_bytes};

/// The languages an application declares (`[app] languages` of `flui.toml`,
/// which `flui` writes into every compilation as `FLUI_APP_LANGUAGES`),
/// checked.
///
/// The one reader of that declaration (ADR-0550 §4): a message catalog links
/// a pack by [`names`](Self::names) in a `const`, and the runtime declares
/// the [`locales`](Self::locales). The entries are separated by commas, each
/// a language of two or three lower-case letters, then a script in title
/// case, then a region of two upper-case letters or three digits, the last
/// two optional; a deprecated code such as `iw` is accepted. A list in any
/// other spelling (`DE`, `de_AT`, a space after a comma) is no list for
/// either reader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LanguageList<'a> {
    list: &'a str,
}

impl<'a> LanguageList<'a> {
    /// The list `list` spells; `None` where an entry is spelled another way
    /// or the list is empty.
    #[must_use]
    pub const fn parse(list: &'a str) -> Option<Self> {
        let bytes = list.as_bytes();
        let mut start = 0;
        let mut at = 0;
        while at <= bytes.len() {
            if at == bytes.len() || bytes[at] == b',' {
                let entry = bytes.split_at(at).0.split_at(start).1;
                if !is_tag_of_three_subtags(entry, true) {
                    return None;
                }
                start = at + 1;
            }
            at += 1;
        }
        Some(Self { list })
    }

    /// Whether an entry names `tag`'s language ([`Locale::same_language`]).
    #[must_use]
    pub const fn names(&self, tag: &str) -> bool {
        let bytes = self.list.as_bytes();
        let mut start = 0;
        let mut at = 0;
        while at <= bytes.len() {
            if at == bytes.len() || bytes[at] == b',' {
                let entry = bytes.split_at(at).0.split_at(start).1;
                if same_language_bytes(entry, tag.as_bytes()) {
                    return true;
                }
                start = at + 1;
            }
            at += 1;
        }
        false
    }

    /// The declared languages, in the order the list gives them.
    pub fn locales(&self) -> impl Iterator<Item = Locale> + '_ {
        self.list.split(',').map(|entry| {
            entry
                .parse()
                .expect("BUG: an entry `LanguageList::parse` accepted is a language tag")
        })
    }

    /// The list as it was given.
    #[must_use]
    pub const fn as_str(&self) -> &'a str {
        self.list
    }
}
