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

use flui_sdk::platform::Locale;
use flui_sdk::view::{BoxedView, IntoView, ViewExt};
use flui_sdk::widgets::{Localizations, Pack, WidgetsMessages, pack};

/// Flutter 3.50.1's German strings for the ones this package builds into its
/// controls' names (`deleteButtonTooltip` "Löschen", `backButtonTooltip`
/// "Zurück", `selectAllButtonLabel` "Alle auswählen") and a row checkbox's
/// "Zeile N auswählen", bound over the catalog's own: every other message
/// reads from the next pack of the order.
const GERMAN: Pack<WidgetsMessages> = pack!(WidgetsMessages, "de", "l10n/de.toml");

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

/// `view` under a German [`Localizations`] that binds [`GERMAN`].
pub fn in_german(view: impl IntoView) -> BoxedView {
    Localizations::new(
        Locale::try_new("de", None::<&str>).expect("valid German locale"),
        view,
    )
    .message_packs([GERMAN.bound()])
    .boxed()
}
