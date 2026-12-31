//! The dictionaries that tell the words of a script written without spaces, each behind a feature
//! of the crate (ADR-0627).
//!
//! `southeast-asian-words` brings those of Thai, Lao, Khmer and Burmese, which say where a line may
//! end and where a word does; `chinese-japanese-words` the one of Chinese and Japanese, whose lines
//! end between any two ideographs by rule, so it tells words alone. Parley is given [`Dictionaries`]
//! too, so a line is broken, a word is selected and a caret steps by the same ones.

use icu_provider::prelude::{DataError, DataProvider, DataRequest, DataResponse};
#[cfg(any(feature = "southeast-asian-words", feature = "chinese-japanese-words"))]
use icu_segmenter::provider::Baked;
use icu_segmenter::provider::{SegmenterDictionaryAutoV2, SegmenterDictionaryExtendedV2};
use parley::DictionaryProvider;
use parley_data::Properties;

/// The dictionaries this build holds.
///
/// Parley takes them in place of its own, which any crate of an application may turn on
/// (`parley/complex-scripts`): what it breaks lines by is what this crate was built with.
pub(crate) struct Dictionaries;

impl Dictionaries {
    /// What Parley is given for `text`: these, or nothing where no character of it has a word a
    /// dictionary tells, since Parley loads all of them for each text it is given them for.
    pub(crate) fn for_text(text: &str) -> Option<&'static dyn DictionaryProvider> {
        let needs_one = may_need_one(text)
            && text.contains(|c| Properties::get(c).needs_dictionary_word_break());
        needs_one.then_some(&Self as &dyn DictionaryProvider)
    }
}

/// Whether a dictionary may be asked for a character of `text`: those characters are of three
/// bytes and of four.
pub(super) fn may_need_one(text: &str) -> bool {
    text.bytes().any(|byte| byte >= 0xE0)
}

/// Answers for one kind of dictionary from the data compiled in with a feature, and refuses it as unknown
/// otherwise, the one refusal Parley and ICU4X take for "no dictionary".
macro_rules! dictionary {
    ($marker:ty, $feature:literal) => {
        impl DataProvider<$marker> for Dictionaries {
            fn load(&self, request: DataRequest<'_>) -> Result<DataResponse<$marker>, DataError> {
                #[cfg(feature = $feature)]
                return DataProvider::<$marker>::load(&Baked, request);
                #[cfg(not(feature = $feature))]
                {
                    use icu_provider::prelude::{DataErrorKind, DataMarker};
                    Err(DataErrorKind::IdentifierNotFound
                        .with_req(<$marker as DataMarker>::INFO, request))
                }
            }
        }
    };
}

dictionary!(SegmenterDictionaryExtendedV2, "southeast-asian-words");
dictionary!(SegmenterDictionaryAutoV2, "chinese-japanese-words");

/// Whether the word `c` is in is told by a dictionary, and this build holds none for its script.
///
/// ICU4X gives a run of such characters as one word, where UAX #29 ends one after each of them
/// (WB999).
pub(super) fn has_no_dictionary(c: char) -> bool {
    use icu_properties::props::Script;

    let properties = Properties::get(c);
    let script = properties.script();
    let is_held = (cfg!(feature = "chinese-japanese-words")
        && matches!(script, Script::Han | Script::Hiragana))
        || (cfg!(feature = "southeast-asian-words")
            && matches!(
                script,
                Script::Thai | Script::Lao | Script::Khmer | Script::Myanmar
            ));
    properties.needs_dictionary_word_break() && !is_held
}
