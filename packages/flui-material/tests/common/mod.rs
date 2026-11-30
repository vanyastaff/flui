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

/// Ends `t` with its checks and says whether its report holds exactly one finding: the audit's
/// [`Unnamed`](flui_protocol::audit::AuditRule::Unnamed) on the node `unnamed`, and nothing
/// else unpassed, soft or skipped. A test of a control the application cannot name ends here,
/// so the control stays the one finding until it can be named.
pub fn finish_with_one_unnamed(
    t: flui_testing::scenario::Tester,
    unnamed: flui_protocol::tree::ElementId,
) -> Result<(), String> {
    use flui_protocol::audit::AuditRule;
    use flui_protocol::report::{Check, UnpassedCheck};
    use flui_protocol::tree::ElementRef;

    let finding = format!(
        "{:?} at {}: ",
        AuditRule::Unnamed,
        ElementRef::new(t.window(), unnamed)
    );
    let Err(report) = t.try_finish() else {
        return Err("the end passes, so the audit refused nothing".to_owned());
    };
    let audits: Vec<&Check> = report.unpassed.iter().map(UnpassedCheck::check).collect();
    let named_exactly_this = matches!(
        audits.as_slice(),
        [check] if check.name == "audit"
            && matches!(check.evidence.as_slice(), [only] if only.starts_with(&finding))
    );
    if named_exactly_this && report.soft.is_empty() && report.skipped.is_none() {
        Ok(())
    } else {
        Err(format!(
            "the end reports more or other than `{finding}…`:\n{report}"
        ))
    }
}
