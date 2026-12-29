//! The spell checker of a Linux desktop: Hunspell's dictionaries, in the languages of the
//! user's messages.

use std::ffi::OsString;
use std::path::PathBuf;

use flui_platform::Unsupported;
use flui_platform::capability::ProviderContext;
use flui_platform::text::spelling::Spelling;

use super::hunspell::{Dictionaries, Places};
use super::{CheckerThread, Dictionary, Words};

/// The provider's answer.
#[expect(
    clippy::unnecessary_wraps,
    reason = "a provider's signature; a desktop without a dictionary marks nothing, and may get one"
)]
pub(crate) fn provide(ctx: &ProviderContext<'_>) -> Result<Spelling, Unsupported> {
    Ok(super::of_the_runtime(ctx, || {
        CheckerThread::new(|| {
            let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
            Some(Dictionaries::open(&languages(var), &places(var)))
        })
    }))
}

impl Dictionary for Dictionaries {
    fn check(&mut self, text: &str) -> Words {
        Words::Bytes(self.misspelled(text))
    }

    fn suggest(&mut self, word: &str) -> Vec<String> {
        Self::suggest(self, word)
    }

    fn learn(&mut self, word: &str) {
        if let Err(error) = Self::learn(self, word) {
            // Not the word, which is the user's.
            tracing::warn!(%error, "the user's word was not written down");
        }
    }
}

/// The user's languages as the names of dictionaries, read as gettext reads those of messages:
/// `LANGUAGE`, and then the first of `LC_ALL`, `LC_MESSAGES` and `LANG`.
fn languages(var: impl Fn(&str) -> Option<OsString>) -> Vec<String> {
    let text = |name: &str| Some(var(name)?.to_string_lossy().into_owned());
    let messages = ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter().find_map(text);
    let list = text("LANGUAGE").unwrap_or_default();
    let mut languages: Vec<String> = Vec::new();
    for name in list.split(':').chain(messages.as_deref()) {
        // The charset and the modifier name no language.
        let name = name.split(['.', '@']).next().unwrap_or_default();
        // It goes into a path.
        let is_name = name.starts_with(|c: char| c.is_ascii_alphabetic())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        let is_new = !languages.iter().any(|known| known == name);
        if is_name && is_new && !matches!(name, "C" | "POSIX") {
            languages.push(name.to_owned());
        }
    }
    languages
}

/// Where the dictionaries are: `DICPATH`, as Hunspell has it, the user's data folder, and those
/// of the system. The user's words are Enchant's.
fn places(var: impl Fn(&str) -> Option<OsString>) -> Places {
    // A relative folder is ignored, as the base directory specification says.
    let split = |list: OsString| {
        std::env::split_paths(&list)
            .filter(|folder| folder.is_absolute())
            .collect::<Vec<PathBuf>>()
    };
    let folder = |name: &str| {
        var(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let home = folder("HOME");
    let below_home =
        |name: &str, fallback: &str| folder(name).or_else(|| Some(home.as_ref()?.join(fallback)));
    let mut folders = var("DICPATH").map_or_default(split);
    let user = below_home("XDG_DATA_HOME", ".local/share");
    let system = var("XDG_DATA_DIRS").map_or_default(split);
    let usual = ["/usr/local/share", "/usr/share"].map(PathBuf::from);
    let data: Vec<PathBuf> = user.into_iter().chain(system).chain(usual).collect();
    for below in ["hunspell", "myspell", "myspell/dicts"] {
        folders.extend(data.iter().map(|folder| folder.join(below)));
    }
    Places {
        folders,
        lists: folder("ENCHANT_CONFIG_DIR")
            .or_else(|| Some(below_home("XDG_CONFIG_HOME", ".config")?.join("enchant"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(variables: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        move |name| {
            let (_, value) = variables.iter().find(|(variable, _)| *variable == name)?;
            Some(OsString::from(value))
        }
    }

    #[test]
    fn the_languages_are_those_of_the_messages_the_preferred_first() {
        for (variables, expected) in [
            (&[("LANG", "ru_RU.UTF-8")][..], &["ru_RU"][..]),
            (
                &[
                    ("LANG", "de_DE.UTF-8"),
                    ("LANGUAGE", "sr_RS@latin:en_GB:en:de_DE"),
                ],
                &["sr_RS", "en_GB", "en", "de_DE"],
            ),
            (&[("LC_ALL", "fr_FR"), ("LANG", "de_DE")], &["fr_FR"]),
            (&[("LANG", "C.UTF-8")], &[]),
            (&[("LANG", "../../etc/x")], &[]),
            (&[], &[]),
        ] {
            assert_eq!(languages(with(variables)), expected, "{variables:?}");
        }
    }

    #[test]
    fn dictionaries_come_from_the_users_folders_before_the_systems() {
        let places = places(with(&[
            ("HOME", "/home/u"),
            ("DICPATH", "/opt/dict:relative"),
            ("XDG_DATA_DIRS", "/app/share"),
        ]));
        let folders: Vec<&str> = places
            .folders
            .iter()
            .filter_map(|path| path.to_str())
            .collect();
        assert_eq!(
            folders[..5],
            [
                "/opt/dict",
                "/home/u/.local/share/hunspell",
                "/app/share/hunspell",
                "/usr/local/share/hunspell",
                "/usr/share/hunspell"
            ]
        );
        assert_eq!(places.lists, Some(PathBuf::from("/home/u/.config/enchant")));
    }
}
