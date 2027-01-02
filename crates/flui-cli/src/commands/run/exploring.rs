//! What answers `app.explore` ([`crate::agent::explorer`]): the run's application, built from its sources
//! as they are now, and explored in processes beside the one that runs.

use std::sync::Arc;
use std::time::Duration;

use flui_driver::explore::{Defect, Exploration, FoundDefect, Mix, Step};
use flui_driver::trace::CodegenOptions;
use flui_driver::{Driver, Error, Explore, Interrupt, TextScale};
use flui_protocol::audit::NotChecked;
use flui_protocol::error::{ErrorCode, ErrorObject, Retry};
use flui_protocol::explore::{
    ExploreParams, ExploreReport, FoundFailure, MAX_DEFECTS, MAX_REFUSED, MAX_SILENT,
    MAX_STEPS_TO_A_DEFECT, SHORTENING_SECONDS, ScreenDefect,
};

use super::BuildOf;
use super::built_app::{BuiltApp, Heap};
use crate::agent::explorer::Explores;
use crate::build::platform::BuildUnit;
use crate::error::CliError;
use crate::interrupt::Stop;

/// The test a failure is told by, which its reader names after what it is about.
const TEST: &str = "what_an_exploration_found";

/// Explores the application of the project in the working directory.
pub(super) fn explorer() -> Arc<Explores> {
    Arc::new(explore)
}

fn explore(params: &ExploreParams, interrupt: &Interrupt) -> Result<ExploreReport, ErrorObject> {
    let build = BuildOf::Exploration(Stop::from(interrupt));
    let app = BuiltApp::build(&BuildUnit::DefaultBinary, false, Heap::AsItIs, &build)
        .map_err(|why| not_built(&why))?;
    let mut explore =
        Explore::new(|| Driver::launch(app.launch().quiet().interruptible(interrupt)))
            .seed(params.seed)
            .steps(u32::MAX)
            .lasting(params.looks_for())
            .shortening_for(Duration::from_secs(SHORTENING_SECONDS.into()))
            .audits([])
            .at_larger_text(TextScale::DOUBLE)
            .interruptible(interrupt);
    if params.keyboard {
        explore = explore.mix(Mix::KEYBOARD);
    }
    if !params.avoid.is_empty() {
        explore = explore.avoid(|node| params.avoid.iter().any(|locator| locator.describes(node)));
    }
    match explore.run() {
        Ok(explored) => Ok(told(&explored, app.name())),
        Err(why) => Err(not_explored(&why, "explored")),
    }
}

pub(in crate::commands) fn not_built(why: &CliError) -> ErrorObject {
    let why = match why {
        CliError::BuildFailed { .. } => {
            format!("{why}; a reload answers with the compiler's errors")
        }
        why => why.to_string(),
    };
    // The same sources do not build the second time either.
    ErrorObject::new(ErrorCode::Platform, why).retry(Retry::Never)
}

/// Why the application could not be `what`, explored or checked. It is of a process the exploration started: told with a
/// code and a handle of its own, the client would take it for one of the app it is connected to.
pub(in crate::commands) fn not_explored(why: &Error, what: &str) -> ErrorObject {
    let told = format!("the app cannot be {what}: {why}");
    ErrorObject::new(ErrorCode::Platform, told).retry(Retry::Never)
}

/// `explored` as the run's client reads it.
fn told(explored: &Exploration, binary: &str) -> ExploreReport {
    let count = |of: usize| u32::try_from(of).unwrap_or(u32::MAX);
    let mut report = ExploreReport::default();
    report.seed = explored.seed;
    report.steps = explored.steps;
    report.launches = explored.launches;
    report.screens = count(explored.screens);
    report.places = count(explored.places.len());
    let steps =
        |of: &[Step], most: usize| -> Vec<String> { of.iter().take(most).map(brief).collect() };
    report.silent = steps(&explored.silent, MAX_SILENT);
    report.refused = steps(&explored.refused, MAX_REFUSED);
    report.audits = explored.audits.answered;
    for (audits, at) in [
        (&explored.audits, ""),
        (&explored.audits_at_larger_text, " with larger text"),
    ] {
        report.truncated = report.truncated.max(audits.truncated);
        if let Some(why) = &audits.why_unanswered {
            let line = format!("unanswered: {}{at}, {why}", audits.unanswered);
            report.unanswered.push(brief(&line));
        }
        for unchecked in &audits.not_checked {
            let rules = &mut report.not_checked;
            if !rules.iter().any(|told| told.rule == unchecked.rule) {
                let reason = format!("{}{at}", unchecked.reason);
                rules.push(NotChecked::new(unchecked.rule, reason));
            }
        }
    }
    let defects = explored.defects.iter();
    report.defects = defects.take(MAX_DEFECTS).map(screen_defect).collect();
    report.more_defects = count(explored.defects.len().saturating_sub(MAX_DEFECTS));
    report.cut_short.clone_from(&explored.cut_short);
    report.found = explored
        .found
        .first()
        .map(|found_defect| failure_told(found_defect, binary));
    report
}

/// `of` as a client of the run reads it.
pub(in crate::commands) fn screen_defect(of: &Defect) -> ScreenDefect {
    let mut told = ScreenDefect::new(of.rule, brief(&of.detail));
    told.element = of.named().as_ref().map(brief);
    told.elements = of.elements;
    told.is_seen_again = of.is_seen_again;
    told.text_scale = of.text_scale;
    let steps = (of.steps.len() <= MAX_STEPS_TO_A_DEFECT).then_some(&of.steps);
    told.steps = steps.map(|steps| steps.iter().map(brief).collect());
    told
}

/// The most steps of a failure a client is told.
const STEPS_TOLD: usize = 50;

/// The longest test a client is told, in bytes.
const LONGEST_TEST: usize = 32 * 1024;

/// The longest text of the application's in an answer, in bytes: a button may be named by a whole letter,
/// and the endpoint keeps a megabyte for a client.
const LONGEST_TEXT: usize = 1000;

/// `text` as an answer holds it.
pub(in crate::commands) fn brief(text: &impl ToString) -> String {
    let mut text = text.to_string();
    if text.len() > LONGEST_TEXT {
        text.truncate(text.floor_char_boundary(LONGEST_TEXT));
        text.push('…');
    }
    text
}

/// `found_defect` as a client of the run reads it, in an application whose binary is `binary`.
pub(in crate::commands) fn failure_told(found_defect: &FoundDefect, binary: &str) -> FoundFailure {
    let launch = format!("Launch::executable(env!(\"CARGO_BIN_EXE_{binary}\"))");
    let mut failure = FoundFailure::default();
    failure.what = brief(&found_defect.violation);
    failure.steps = found_defect
        .steps
        .iter()
        .take(STEPS_TOLD)
        .map(brief)
        .collect();
    let more = found_defect.steps.len().saturating_sub(STEPS_TOLD);
    failure.more_steps = u32::try_from(more).unwrap_or(u32::MAX);
    failure.is_minimal = found_defect.is_minimal;
    failure.failed = found_defect.again.failed;
    failure.runs = found_defect.again.runs;
    // A test that cannot be written, or is too long for an answer, is no reason to keep the failure back.
    let test = found_defect
        .to_test(&CodegenOptions::new(TEST, &launch))
        .ok();
    failure.test = test.filter(|test| test.len() <= LONGEST_TEST);
    failure
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{Exploration, MAX_DEFECTS, MAX_REFUSED, MAX_SILENT, MAX_STEPS_TO_A_DEFECT, told};

    fn tap(name: &str) -> Value {
        json!({ "act": { "on": [{ "role": "button", "name": { "match": "exact", "text": name } }, "tap"] } })
    }

    /// A client is told each figure under its own name, the steps as a person reads them, no more controls
    /// that do nothing than it was promised, and a test that starts the binary by the name cargo gives it.
    #[test]
    fn a_report_says_what_the_exploration_came_to() {
        let taps = |name: &str, most: usize| -> Vec<Value> {
            (0..=most).map(|at| tap(&format!("{name} {at}"))).collect()
        };
        let explored: Exploration = serde_json::from_value(json!({
            "seed": 7, "steps": 41, "launches": 3, "screens": 5,
            "silent": taps("Mute", MAX_SILENT), "refused": taps("Let", MAX_REFUSED),
            "places": ["handler src/lib.rs:46:26", "write src/lib.rs:47:9"],
            "found": [{
                "violation": { "broken": { "name": "total", "message": "three is too many" } },
                "steps": [tap("Add"), tap("Add")],
                "first": 19, "runs": 12, "is_minimal": true, "again": { "failed": 2, "runs": 3 },
                "times": 1, "patience": { "secs": 0, "nanos": 500_000_000 },
            }],
            "audits": {
                "answered": 40, "unanswered": 2, "why_unanswered": "it is busy", "truncated": 7,
                "not_checked": [{ "rule": "text_contrast", "audits": 1, "reason": "a gradient" }],
            },
            "audits_at_larger_text": {
                "answered": 4, "unanswered": 1, "why_unanswered": "it is hidden",
                "not_checked": [
                    { "rule": "text_contrast", "audits": 1, "reason": "another" },
                    { "rule": "text_cut", "audits": 1, "reason": "not laid out" },
                ],
            },
            "defects": (0..=MAX_DEFECTS).map(|at| json!({
                "rule": "unnamed", "detail": format!("no name {at}"), "elements": 2,
                "element": { "role": "button", "identifier": "help" },
                "steps": (0..at).map(|_| tap("Add")).collect::<Vec<_>>(),
                "is_seen_again": at != 1,
            })).collect::<Vec<_>>(),
            "cut_short": "the app did not start again",
        }))
        .expect("an exploration");
        let report = told(&explored, "shop");
        assert_eq!(
            [report.steps, report.launches, report.screens, report.places],
            [41, 3, 5, 2]
        );
        assert_eq!(report.seed, 7);
        assert_eq!(report.silent.len(), MAX_SILENT);
        assert!(report.silent[0].contains("Mute 0"), "{report:?}");
        assert_eq!(report.refused.len(), MAX_REFUSED);
        assert!(report.refused[0].contains("Let 0"), "{report:?}");
        assert_eq!(
            report.cut_short.as_deref(),
            Some("the app did not start again")
        );
        assert_eq!((report.audits, report.more_defects), (40, 1));
        assert_eq!(report.truncated, 7);
        let not_checked: Vec<_> = (report.not_checked.iter())
            .map(|skipped| (skipped.rule.name(), skipped.reason.as_str()))
            .collect();
        let wanted = [
            ("text_contrast", "a gradient"),
            ("text_cut", "not laid out with larger text"),
        ];
        assert_eq!(not_checked, wanted);
        let unanswered = [
            "unanswered: 2, it is busy",
            "unanswered: 1 with larger text, it is hidden",
        ];
        assert_eq!(report.unanswered, unanswered);
        assert_eq!(report.defects.len(), MAX_DEFECTS);
        let second = &report.defects[1];
        assert_eq!(second.element.as_deref(), Some("button #help"));
        assert_eq!((second.elements, second.detail.as_str()), (2, "no name 1"));
        assert!(!second.is_seen_again && report.defects[2].is_seen_again);
        let ways = report
            .defects
            .iter()
            .map(|it| it.steps.as_ref().map(Vec::len));
        assert!(
            ways.eq((0..MAX_DEFECTS).map(|at| (at <= MAX_STEPS_TO_A_DEFECT).then_some(at))),
            "a way too long is left out, not cut"
        );
        let found = report.found.expect("the failure");
        assert!(found.what.contains("three is too many"), "{found:?}");
        assert_eq!(
            (found.failed, found.runs, found.is_minimal),
            (2, 3, true),
            "how often it failed again, not what shortening it took"
        );
        assert_eq!(found.steps.len(), 2);
        assert!(found.steps[1].contains("Add"), "{found:?}");
        let test = found.test.expect("a test");
        assert!(test.contains("CARGO_BIN_EXE_shop"), "{test}");
        assert!(test.contains("fn what_an_exploration_found()"), "{test}");
    }
}
