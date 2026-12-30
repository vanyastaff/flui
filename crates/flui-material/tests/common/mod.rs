//! Thin re-export of the canonical headless harness shared by every
//! widget-layer test suite.
//!
//! Historically this file was a hand-maintained copy of `flui-widgets`'
//! harness, and the copies drifted: this crate's pointer dispatch kept
//! reusing `PointerId::PRIMARY` for every contact after the canonical
//! harness moved to a fresh pointer id per Down (production-faithful — a
//! platform never recycles an id into a still-tracked gesture). The harness
//! now lives once in [`flui_testing::widgets`], so mount ordering, contact
//! identity, and virtual-clock policy are shared instead of forked. Note the
//! dispatch consequences: a contact Move/Up requires a preceding Down, and a
//! contactless hover is `dispatch_pointer_hover`, not `dispatch_pointer_move`.

pub use flui_testing::widgets::*;

use flui_sdk::foundation::TextDirection;
use flui_sdk::platform::Locale;
use flui_sdk::view::{BoxedView, IntoView, ViewExt};
use flui_sdk::widgets::{
    BoxedLocalizationsDelegate, BoxedWidgetsLocalizations, DefaultWidgetsLocalizations,
    Localizations, LocalizationsDelegate, WidgetsLocalizations,
};

/// Runs every `(name, scenario)` row of a table-driven test. Every row runs,
/// and the failure report names each row that failed.
pub fn run_cases(cases: &[(&str, fn())]) {
    let mut failures = Vec::new();
    for (name, case) in cases {
        if let Err(payload) = std::panic::catch_unwind(case) {
            let message = payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| {
                    payload
                        .downcast_ref::<&str>()
                        .map(|text| (*text).to_owned())
                })
                .unwrap_or_else(|| "non-string panic payload".to_owned());
            failures.push(format!("case `{name}` failed: {message}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Ends `t` with its checks and says whether its report holds exactly the audit's
/// [`Unnamed`](flui_protocol::audit::AuditRule::Unnamed) findings on the nodes `unnamed`, one
/// each in any order, and nothing else unpassed, soft or skipped. A test of a control the
/// application cannot name ends here, so the control stays a finding until it can be named.
pub fn finish_with_unnamed(
    t: flui_testing::scenario::Tester,
    unnamed: &[flui_protocol::tree::ElementId],
) -> Result<(), String> {
    use flui_protocol::audit::AuditRule;
    use flui_protocol::report::{Check, UnpassedCheck};
    use flui_protocol::tree::ElementRef;

    let window = t.window();
    let mut findings: Vec<String> = unnamed
        .iter()
        .map(|id| {
            format!(
                "{:?} at {}: ",
                AuditRule::Unnamed,
                ElementRef::new(window, *id)
            )
        })
        .collect();
    findings.sort();
    let Err(report) = t.try_finish() else {
        return Err("the end passes, so the audit refused nothing".to_owned());
    };
    let audits: Vec<&Check> = report.unpassed.iter().map(UnpassedCheck::check).collect();
    let exactly_these = match audits.as_slice() {
        [check] if check.name == "audit" => {
            let mut evidence: Vec<&String> = check.evidence.iter().collect();
            evidence.sort();
            evidence.len() == findings.len()
                && evidence
                    .iter()
                    .zip(&findings)
                    .all(|(line, finding)| line.starts_with(finding.as_str()))
        }
        _ => false,
    };
    if exactly_these && report.soft.is_empty() && report.skipped.is_none() {
        Ok(())
    } else {
        Err(format!(
            "the end reports more or other than {findings:?}:\n{report}"
        ))
    }
}

/// `view` under a German [`Localizations`], whose strings are [`German`]'s.
pub fn in_german(view: impl IntoView) -> BoxedView {
    Localizations::new(
        Locale::try_new("de", None::<&str>).expect("valid German locale"),
        vec![BoxedLocalizationsDelegate::new(GermanDelegate)],
        view,
    )
    .boxed()
}

/// German widgets localizations: Flutter 3.50.1's German strings for the ones this package
/// builds into its controls' names (`deleteButtonTooltip` "Löschen", `backButtonTooltip`
/// "Zurück", `selectAllButtonLabel` "Alle auswählen"), a row checkbox's "Zeile N auswählen", and
/// the English default for every other string.
#[derive(Debug)]
struct German;

impl WidgetsLocalizations for German {
    fn text_direction(&self) -> TextDirection {
        TextDirection::Ltr
    }
    fn reorder_item_to_start(&self) -> &'static str {
        DefaultWidgetsLocalizations.reorder_item_to_start()
    }
    fn reorder_item_to_end(&self) -> &'static str {
        DefaultWidgetsLocalizations.reorder_item_to_end()
    }
    fn reorder_item_up(&self) -> &'static str {
        DefaultWidgetsLocalizations.reorder_item_up()
    }
    fn reorder_item_down(&self) -> &'static str {
        DefaultWidgetsLocalizations.reorder_item_down()
    }
    fn reorder_item_left(&self) -> &'static str {
        DefaultWidgetsLocalizations.reorder_item_left()
    }
    fn reorder_item_right(&self) -> &'static str {
        DefaultWidgetsLocalizations.reorder_item_right()
    }
    fn copy_button_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.copy_button_label()
    }
    fn cut_button_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.cut_button_label()
    }
    fn paste_button_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.paste_button_label()
    }
    fn select_all_button_label(&self) -> &'static str {
        "Alle auswählen"
    }
    fn add_to_dictionary_button_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.add_to_dictionary_button_label()
    }
    fn ignore_spelling_button_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.ignore_spelling_button_label()
    }
    fn look_up_button_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.look_up_button_label()
    }
    fn search_web_button_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.search_web_button_label()
    }
    fn share_button_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.share_button_label()
    }
    fn more_button_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.more_button_label()
    }
    fn back_button_label(&self) -> &'static str {
        "Zurück"
    }
    fn open_navigation_menu_label(&self) -> &'static str {
        "Navigationsmenü öffnen"
    }
    fn delete_button_tooltip(&self) -> &'static str {
        "Löschen"
    }
    fn modal_barrier_dismiss_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.modal_barrier_dismiss_label()
    }
    fn menu_dismiss_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.menu_dismiss_label()
    }
    fn menu_title(&self, menu: flui_sdk::widgets::StandardMenu) -> &'static str {
        DefaultWidgetsLocalizations.menu_title(menu)
    }
    fn select_row_label(&self, row: usize) -> String {
        format!("Zeile {row} auswählen")
    }
    fn radio_button_unselected_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.radio_button_unselected_label()
    }
    fn search_results_found(&self) -> &'static str {
        DefaultWidgetsLocalizations.search_results_found()
    }
    fn no_results_found(&self) -> &'static str {
        DefaultWidgetsLocalizations.no_results_found()
    }
    fn context_menu_button_label(&self, target: Option<&str>) -> String {
        DefaultWidgetsLocalizations.context_menu_button_label(target)
    }
    fn page_label(&self, page: usize, page_count: usize) -> String {
        DefaultWidgetsLocalizations.page_label(page, page_count)
    }
    fn scroll_position_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.scroll_position_label()
    }
    fn autoplay_pause_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.autoplay_pause_label()
    }
    fn reorder_item_moved(&self, item: Option<&str>, position: usize, count: usize) -> String {
        DefaultWidgetsLocalizations.reorder_item_moved(item, position, count)
    }
    fn autoplay_resume_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.autoplay_resume_label()
    }
    fn minimize_window_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.minimize_window_label()
    }
    fn maximize_window_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.maximize_window_label()
    }
    fn restore_window_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.restore_window_label()
    }
    fn close_window_label(&self) -> &'static str {
        DefaultWidgetsLocalizations.close_window_label()
    }
}

#[derive(Debug)]
struct GermanDelegate;
impl LocalizationsDelegate for GermanDelegate {
    type Resources = BoxedWidgetsLocalizations;
    fn is_supported(&self, _locale: &Locale) -> bool {
        true
    }
    fn load(&self, _locale: &Locale) -> Self::Resources {
        BoxedWidgetsLocalizations::new(German)
    }
}
