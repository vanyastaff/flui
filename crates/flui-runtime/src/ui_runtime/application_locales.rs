//! The languages of the application, as its build declares them: `[app]
//! languages` of `flui.toml`, which `flui` passes to every compilation in the
//! project as `FLUI_APP_LANGUAGES`.
//!
//! The runtime reads them, not a runner, so that a window of the application
//! and a test of its root widget resolve the same language.

use std::sync::Arc;

use flui_platform::{LanguageList, Locale};

use super::UiRuntime;

/// What this build declares; `None` where it names no language.
pub(super) fn declared() -> Option<Arc<[Locale]>> {
    locales_of(option_env!("FLUI_APP_LANGUAGES")?)
}

/// `languages`, joined with commas, as locales, read by the one parser of the
/// declaration (`LanguageList`, ADR-0550 §4) that the message catalogs read
/// too; `None` where the list is spelled another way than `flui` writes it,
/// which the catalogs also read as no declaration.
fn locales_of(languages: &str) -> Option<Arc<[Locale]>> {
    let Some(list) = LanguageList::parse(languages) else {
        tracing::warn!(
            languages,
            "FLUI_APP_LANGUAGES names no list of languages as `flui` writes one; ignored"
        );
        return None;
    };
    Some(list.locales().collect())
}

impl UiRuntime {
    /// State the languages of the application, the one to fall back to first,
    /// to every current and later presentation, in place of the ones its build
    /// declares (`[app] languages` of `flui.toml`). A list of none states
    /// none.
    pub fn set_application_locales(&self, locales: Option<Arc<[Locale]>>) {
        let locales = locales.filter(|locales| !locales.is_empty());
        self.application_locales.replace(locales.clone());
        for presentation in self.presentations.iter() {
            let locales = locales.clone();
            presentation
                .media_query
                .update(|data| data.application_locales = locales);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use flui_platform::testing::MockWindow;
    use flui_platform::{Locale, PlatformWindow, WindowId};
    use flui_widgets::SizedBox;

    use super::locales_of;
    use crate::runtime_services::RuntimeHostServices;
    use crate::ui_runtime::UiRuntime;

    /// A host's wake that panics keeps the languages from no window, one opened
    /// later included; a list of none is no list.
    #[test]
    fn every_window_has_the_languages_though_a_wake_panics() {
        // Set for one failure; the wake that fails takes it.
        let fails = Arc::new(AtomicBool::new(false));
        let failing = Arc::clone(&fails);
        // A presentation holds its window weakly; the host keeps it alive.
        let windows = [1, 2, 3].map(|id| {
            let id = WindowId::try_from_raw(id).expect("not zero");
            Rc::new(MockWindow::new().with_id(id)) as Rc<dyn PlatformWindow>
        });
        let mut ui_runtime = UiRuntime::try_new(
            Rc::clone(&windows[0]),
            1.0,
            RuntimeHostServices::new(
                Arc::new(move || {
                    assert!(!failing.swap(false, Ordering::SeqCst), "the wake fails");
                }),
                Arc::new(AtomicBool::new(false)),
                &flui_painting::FontCollection::new(),
                flui_scheduler::ClockSource::Platform,
            ),
        )
        .expect("a runtime");
        let first = ui_runtime.presentation_id();
        let assembled = ui_runtime
            .assemble_presentation(Rc::clone(&windows[1]))
            .expect("the presentation is assembled");
        let second = ui_runtime.install_presentation(assembled);
        for id in [first, second] {
            ui_runtime
                .attach_root_widget_to(id, &SizedBox::square(10.0))
                .expect("a root");
        }
        let mut sink = crate::testing::ScriptedSink::always_presents();
        // The host wakes for no frame it still owes.
        for _ in 0..4 {
            let _ = ui_runtime.pump(
                &mut crate::pump::SampledClock(web_time::Instant::now()),
                &mut sink,
            );
        }
        assert!(!ui_runtime.needs_redraw(), "every frame is drawn");
        let told = |ui_runtime: &UiRuntime, id| {
            let media_query = ui_runtime.media_query_for(id).expect("a presentation");
            media_query.snapshot().application_locales
        };

        let languages: Option<Arc<[Locale]>> = Some(Arc::from([Locale::en_us()]));
        fails.store(true, Ordering::SeqCst);
        ui_runtime.set_application_locales(languages.clone());
        assert!(!fails.load(Ordering::SeqCst), "the wake ran and failed");
        let assembled = ui_runtime
            .assemble_presentation(Rc::clone(&windows[2]))
            .expect("the presentation is assembled");
        let third = ui_runtime.install_presentation(assembled);
        for id in [first, second, third] {
            assert_eq!(told(&ui_runtime, id), languages);
        }

        ui_runtime.set_application_locales(Some(Arc::from([])));
        assert_eq!(told(&ui_runtime, second), None);
    }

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

    /// A list in another spelling than `flui` writes declares nothing, for
    /// the runtime as for the message catalogs (ADR-0550 §4).
    #[test]
    fn a_declaration_in_another_spelling_declares_nothing() {
        for list in ["DE", "de_AT", "en, de", "en-us", "de-1996"] {
            assert_eq!(locales_of(list), None, "{list}");
        }
        let declared = locales_of("iw,de-AT").expect("a list");
        let tags: Vec<String> = declared.iter().map(ToString::to_string).collect();
        assert_eq!(tags, ["he", "de-AT"]);
    }
}
