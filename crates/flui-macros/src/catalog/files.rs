//! A locale file (ADR-0550 §1, §3, §7): its name, the TOML it holds, and the
//! spelling of its tag.

use std::path::{Path, PathBuf};

/// What a locale file says.
#[derive(Debug, Default)]
pub(crate) struct LocaleToml {
    pub(crate) inherits: Option<String>,
    pub(crate) pending: Vec<String>,
    /// The messages in the order the file writes them.
    pub(crate) messages: Vec<(String, String)>,
}

/// Read a locale file's TOML: `inherits`, `pending` and the table
/// `[messages]` of strings, and nothing else.
pub(crate) fn parse_toml(text: &str) -> Result<LocaleToml, String> {
    let document = toml_edit::Document::parse(text).map_err(|error| error.to_string())?;
    let mut file = LocaleToml::default();
    for (key, item) in document.as_table() {
        match key {
            "inherits" => {
                let tag = item
                    .as_str()
                    .ok_or_else(|| "`inherits` is a string: the tag of a file".to_owned())?;
                file.inherits = Some(tag.to_owned());
            }
            "pending" => {
                let array = item
                    .as_array()
                    .ok_or_else(|| "`pending` is an array of message keys".to_owned())?;
                for value in array {
                    let key = value
                        .as_str()
                        .ok_or_else(|| "`pending` is an array of message keys".to_owned())?;
                    file.pending.push(key.to_owned());
                }
            }
            "messages" => {
                let table = item
                    .as_table_like()
                    .ok_or_else(|| "`messages` is a table".to_owned())?;
                for (key, value) in table.iter() {
                    let text = value.as_str().ok_or_else(|| {
                        format!("message `{key}`: a message is a string of MessageFormat 2")
                    })?;
                    file.messages.push((key.to_owned(), text.to_owned()));
                }
            }
            other => {
                return Err(format!(
                    "the key `{other}` is none of `inherits`, `pending` and `messages`"
                ));
            }
        }
    }
    Ok(file)
}

/// The deprecated language codes `Locale` respells, beside their
/// replacements: repeated from `flui-platform` for the wording of an error,
/// which `checked` backs with `Locale::is_preferred_tag`.
const LANGUAGE_ALIASES: [(&str, &str); 3] = [("in", "id"), ("iw", "he"), ("ji", "yi")];
const REGION_ALIASES: [(&str, &str); 6] = [
    ("BU", "MM"),
    ("DD", "DE"),
    ("FX", "FR"),
    ("TP", "TL"),
    ("YD", "YE"),
    ("ZR", "CD"),
];

/// Whether `tag` is a pack's tag in its one spelling (ADR-0550 §1), or why
/// not.
pub(crate) fn check_tag(tag: &str) -> Result<(), String> {
    let refused = || {
        format!(
            "`{tag}` is not a tag as `flui` writes a language: a language of two or three lower-case letters, then a script in title case, then a region of two upper-case letters or three digits, with `-` between them and nothing after"
        )
    };
    let subtags: Vec<&str> = tag.split('-').collect();
    let lower = |text: &str| text.bytes().all(|byte| byte.is_ascii_lowercase());
    let upper = |text: &str| text.bytes().all(|byte| byte.is_ascii_uppercase());
    let digits = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
    let mut parts = subtags.iter().copied().peekable();
    let language = parts.next().unwrap_or_default();
    if !matches!(language.len(), 2 | 3) || !lower(language) {
        return Err(refused());
    }
    if let Some((_, preferred)) = LANGUAGE_ALIASES.iter().find(|(old, _)| *old == language) {
        return Err(format!(
            "`{language}` of `{tag}` is a deprecated language code: write `{preferred}`"
        ));
    }
    if let Some(script) = parts.next_if(|part| part.len() == 4) {
        let (first, rest) = script.split_at(1);
        if !upper(first) || !lower(rest) {
            return Err(refused());
        }
    }
    if let Some(region) = parts.next() {
        if !(region.len() == 2 && upper(region) || region.len() == 3 && digits(region)) {
            return Err(refused());
        }
        if let Some((_, preferred)) = REGION_ALIASES.iter().find(|(old, _)| *old == region) {
            return Err(format!(
                "`{region}` of `{tag}` is a deprecated region code: write `{preferred}`"
            ));
        }
    }
    if parts.next().is_some() {
        return Err(refused());
    }
    Ok(())
}

/// The language subtag of a tag.
pub(crate) fn language(tag: &str) -> &str {
    tag.split('-').next().unwrap_or_default()
}

/// The directory or file `relative` names, read relative to the file that
/// writes the path (`written_in`, from the path literal's span), as
/// `include_bytes!` reads one.
pub(crate) fn beside(written_in: Option<PathBuf>, relative: &str) -> Result<PathBuf, String> {
    let file = written_in.ok_or_else(|| {
        format!(
            "the path `{relative}` is read relative to the file that writes it, and the compiler gave its span no file"
        )
    })?;
    // The compiler names a file relative to its working directory; an
    // absolute path is what `include_bytes!` reads the same way.
    let file = if file.is_absolute() {
        file
    } else {
        std::env::current_dir()
            .map_err(|error| format!("the path `{relative}`: {error}"))?
            .join(file)
    };
    Ok(file
        .parent()
        .map_or_else(|| PathBuf::from(relative), |parent| parent.join(relative)))
}

/// The `*.toml` files of `directory`, by name.
pub(crate) fn locale_files(directory: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = std::fs::read_dir(directory)
        .map_err(|error| format!("the directory `{}`: {error}", directory.display()))?;
    let mut files = Vec::new();
    for entry in entries {
        let path = entry
            .map_err(|error| format!("the directory `{}`: {error}", directory.display()))?
            .path();
        if path
            .extension()
            .is_some_and(|extension| extension == "toml")
            && path.is_file()
        {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::check_tag;

    #[test]
    fn a_tag_has_one_spelling() {
        for tag in [
            "en",
            "de-AT",
            "zh-Hant-HK",
            "sr-Latn",
            "es-419",
            "kok-Latn-IN",
        ] {
            assert_eq!(check_tag(tag), Ok(()), "{tag}");
        }
        for tag in [
            "EN",
            "de_AT",
            "de-at",
            "de-1996",
            "en-US-u-nu-latn",
            "deutsch",
            "",
            "de-",
        ] {
            assert!(check_tag(tag).is_err(), "{tag}");
        }
        assert!(check_tag("iw").is_err_and(|error| error.contains("write `he`")));
        assert!(check_tag("de-DD").is_err_and(|error| error.contains("write `DE`")));
    }
}
