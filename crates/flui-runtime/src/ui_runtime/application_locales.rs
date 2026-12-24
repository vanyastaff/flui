//! The languages of the application, as its build declares them: `[app]
//! languages` of `flui.toml`, which `flui` passes to every compilation in the
//! project as `FLUI_APP_LANGUAGES`.
//!
//! The runtime reads them, not a runner, so that a window of the application
//! and a test of its root widget resolve the same language.

use std::sync::Arc;

use flui_platform::Locale;

use super::UiRuntime;

/// What this build declares; `None` where it names no language.
pub(super) fn declared() -> Option<Arc<[Locale]>> {
    locales_of(option_env!("FLUI_APP_LANGUAGES")?)
}

/// `languages`, joined with commas, as locales; `None` where one is no language
/// tag. `flui` checked them, so only a value set by hand is refused.
fn locales_of(languages: &str) -> Option<Arc<[Locale]>> {
    languages
        .split(',')
        .map(str::parse)
        .collect::<Result<Arc<[Locale]>, _>>()
        .inspect_err(|error| {
            tracing::warn!(%error, languages, "FLUI_APP_LANGUAGES names no list of languages; ignored");
        })
        .ok()
}

impl UiRuntime {
    /// State the languages of the application, the one to fall back to first,
    /// to every current and later presentation, in place of the ones its build
    /// declares (`[app] languages` of `flui.toml`).
    pub fn set_application_locales(&self, locales: Option<Arc<[Locale]>>) {
        for presentation in self.presentations.iter() {
            let locales = locales.clone();
            presentation
                .media_query
                .update(|data| data.application_locales = locales);
        }
        self.application_locales.replace(locales);
    }
}

#[cfg(test)]
mod tests {
    use super::locales_of;

    /// The languages arrive in their order, and a value that is no list of
    /// tags is left aside whole.
    #[test]
    fn the_declared_languages_are_read_as_locales() {
        let tags = |languages: &str| -> Option<Vec<String>> {
            let locales = locales_of(languages)?;
            Some(locales.iter().map(ToString::to_string).collect())
        };
        assert_eq!(
            tags("en-US,zh-Hant,ar"),
            Some(["en-US", "zh-Hant", "ar"].map(str::to_owned).to_vec())
        );
        assert_eq!(tags("en,,ar"), None);
        assert_eq!(tags(""), None);
    }
}
