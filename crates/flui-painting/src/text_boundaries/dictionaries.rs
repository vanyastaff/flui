//! The dictionaries that tell the words of a script written without spaces, each behind a feature
//! of the crate (ADR-0627).
//!
//! `southeast-asian-words` brings those of Thai, Lao, Khmer and Burmese, which say where a line may
//! end and where a word does; `chinese-japanese-words` the one of Chinese and Japanese, whose lines
//! end between any two ideographs by rule, so it tells words alone.

use icu_properties::props::Script;
use icu_provider::prelude::{
    DataError, DataErrorKind, DataMarker, DataProvider, DataRequest, DataResponse,
};
#[cfg(any(feature = "southeast-asian-words", feature = "chinese-japanese-words"))]
use icu_segmenter::provider::Baked;
use icu_segmenter::provider::{SegmenterDictionaryAutoV2, SegmenterDictionaryExtendedV2};
use parley::DictionaryProvider;
use parley_data::Properties;

/// Which dictionaries a segmenter is given.
#[derive(Clone, Copy)]
pub(crate) struct Dictionaries {
    southeast_asian: bool,
    chinese_japanese: bool,
}

impl Dictionaries {
    /// All this build holds.
    pub(super) const OF_THIS_BUILD: Self = Self {
        southeast_asian: cfg!(feature = "southeast-asian-words"),
        chinese_japanese: cfg!(feature = "chinese-japanese-words"),
    };

    /// Those of this build that say where a line may end.
    pub(super) const OF_LINES: Self = Self {
        chinese_japanese: false,
        ..Self::OF_THIS_BUILD
    };

    #[cfg(test)]
    pub(super) const NONE: Self = Self {
        southeast_asian: false,
        chinese_japanese: false,
    };

    /// What Parley is given to break the lines of `text`: [`OF_LINES`](Self::OF_LINES), or nothing
    /// where they have no part in it.
    ///
    /// Parley takes them in place of its own, which any crate of an application may turn on
    /// (`parley/complex-scripts`), so it breaks lines by what this crate was built with. It uses a
    /// dictionary for the word flags of its clusters too, which this crate does not read, so it is
    /// not given the one of Chinese and Japanese, which would double the time of its analysis.
    pub(crate) fn for_lines_of(text: &str) -> Option<&'static dyn DictionaryProvider> {
        text.contains(|c| needs_a_dictionary(c) && !is_chinese_or_japanese(c))
            .then_some(&Self::OF_LINES as &dyn DictionaryProvider)
    }

    /// Whether the word `c` is in is told by a dictionary that is not here.
    pub(super) fn lack(self, c: char) -> bool {
        if !needs_a_dictionary(c) {
            return false;
        }
        match Properties::get(c).script() {
            Script::Han | Script::Hiragana => !self.chinese_japanese,
            Script::Thai | Script::Lao | Script::Khmer | Script::Myanmar => !self.southeast_asian,
            _ => true,
        }
    }
}

/// Whether the word `c` is in is told by a dictionary.
pub(super) fn needs_a_dictionary(c: char) -> bool {
    // Thai is the first of those scripts, and most text is before it.
    c >= '\u{e00}' && Properties::get(c).needs_dictionary_word_break()
}

fn is_chinese_or_japanese(c: char) -> bool {
    matches!(Properties::get(c).script(), Script::Han | Script::Hiragana)
}

/// Answers for one kind of dictionary from the data compiled in with a feature, and refuses it as
/// unknown otherwise, the one refusal Parley and ICU4X take for "no dictionary".
macro_rules! dictionary {
    ($marker:ty, $field:ident, $feature:literal) => {
        impl DataProvider<$marker> for Dictionaries {
            fn load(&self, request: DataRequest<'_>) -> Result<DataResponse<$marker>, DataError> {
                #[cfg(feature = $feature)]
                if self.$field {
                    return DataProvider::<$marker>::load(&Baked, request);
                }
                Err(DataErrorKind::IdentifierNotFound
                    .with_req(<$marker as DataMarker>::INFO, request))
            }
        }
    };
}

dictionary!(
    SegmenterDictionaryExtendedV2,
    southeast_asian,
    "southeast-asian-words"
);
dictionary!(
    SegmenterDictionaryAutoV2,
    chinese_japanese,
    "chinese-japanese-words"
);
