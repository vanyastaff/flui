//! The languages of an Apple bundle: the `Info.plist` keys that name them, and
//! one `.lproj` directory a language.
//!
//! The system offers a language for this application alone, in its Settings, out
//! of what the bundle names. The App Store lists the languages it finds as
//! `.lproj` directories, whatever the keys say
//! ([QA1828](https://developer.apple.com/library/archive/qa/qa1828/_index.html)),
//! so the bundle has both. A directory holds the application's shown name, the
//! one text of it that the system itself draws: a directory with nothing in it
//! may be left out of an archive.

use std::path::Path;

use serde_json::Value;

use crate::build::apple_opening::plist_xml_document;
use crate::build::error::{BuildError, BuildResult};
use crate::languages::{Language, Languages};

/// The file in each `.lproj` that translates `Info.plist`.
const STRINGS: &str = "InfoPlist.strings";

/// The keys for `languages`: all of them, and the one to fall back to. None
/// for an application that declares no language, which then speaks the one the
/// system takes it to.
pub(crate) fn info_plist_keys(languages: Option<&Languages>) -> serde_json::Map<String, Value> {
    let mut keys = serde_json::Map::new();
    if let Some(languages) = languages {
        keys.insert(
            "CFBundleDevelopmentRegion".to_owned(),
            Value::from(languages.fallback().as_str()),
        );
        keys.insert(
            "CFBundleLocalizations".to_owned(),
            languages.iter().map(Language::as_str).collect(),
        );
    }
    keys
}

/// Write the directories of `languages` into `resources`, the bundle's.
///
/// # Errors
///
/// When a directory or its file cannot be written.
pub(crate) fn stage(
    languages: Option<&Languages>,
    shown_name: &str,
    resources: &Path,
) -> BuildResult<()> {
    // A property list, which the system reads in place of the older syntax and
    // which escapes the name.
    let mut name = serde_json::Map::new();
    name.insert("CFBundleDisplayName".to_owned(), Value::from(shown_name));
    let strings = plist_xml_document(&name);
    for language in languages.into_iter().flat_map(Languages::iter) {
        let directory = resources.join(format!("{language}.lproj"));
        std::fs::create_dir(&directory).map_err(|error| {
            BuildError::Other(format!("could not make {}: {error}", directory.display()))
        })?;
        std::fs::write(directory.join(STRINGS), &strings)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bundle_names_its_languages_in_its_keys_and_its_directories() {
        let languages =
            Languages::try_from(vec!["en-US".to_owned(), "zh-Hant".to_owned()]).expect("languages");
        let keys = info_plist_keys(Some(&languages));
        assert_eq!(keys["CFBundleDevelopmentRegion"], "en-US");
        assert_eq!(
            keys["CFBundleLocalizations"],
            serde_json::json!(["en-US", "zh-Hant"])
        );
        assert!(info_plist_keys(None).is_empty());

        let resources = tempfile::tempdir().expect("a temporary directory");
        stage(None, "R&D", resources.path()).expect("nothing to stage");
        assert_eq!(
            std::fs::read_dir(resources.path())
                .expect("resources")
                .count(),
            0
        );
        stage(Some(&languages), "R&D", resources.path()).expect("staged");
        for directory in ["en-US.lproj", "zh-Hant.lproj"] {
            let strings =
                std::fs::read_to_string(resources.path().join(directory).join("InfoPlist.strings"))
                    .expect("the strings");
            assert!(
                strings.contains("<key>CFBundleDisplayName</key>\n    <string>R&amp;D</string>"),
                "{strings}"
            );
        }
    }
}
