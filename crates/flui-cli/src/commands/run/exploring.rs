//! What answers `app.explore` ([`crate::agent::explorer`]): the run's application, built from its sources
//! as they are now, and explored in processes beside the one that runs.

use std::sync::Arc;
use std::time::Duration;

use flui_driver::explore::{Exploration, Mix, Step};
use flui_driver::trace::CodegenOptions;
use flui_driver::{Driver, Error, Explore, Interrupt};
use flui_protocol::error::{ErrorCode, ErrorObject, Retry};
use flui_protocol::explore::{
    ExploreParams, ExploreReport, FoundFailure, MAX_REFUSED, MAX_SILENT, SHORTENING_SECONDS,
};

use super::BuildOf;
use super::built_app::BuiltApp;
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
    let app =
        BuiltApp::build(&BuildUnit::DefaultBinary, false, &build).map_err(|why| not_built(&why))?;
    let mut explore =
        Explore::new(|| Driver::launch(app.launch().quiet().interruptible(interrupt)))
            .seed(params.seed)
            .steps(u32::MAX)
            .lasting(params.looks_for())
            .shortening_for(Duration::from_secs(SHORTENING_SECONDS.into()))
            .interruptible(interrupt);
    if params.keyboard {
        explore = explore.mix(Mix::KEYBOARD);
    }
    if !params.avoid.is_empty() {
        explore = explore.avoid(|node| params.avoid.iter().any(|locator| locator.describes(node)));
    }
    match explore.run() {
        Ok(explored) => Ok(told(&explored, app.name())),
        Err(why) => Err(not_explored(&why)),
    }
}

fn not_built(why: &CliError) -> ErrorObject {
    let why = match why {
        CliError::BuildFailed { .. } => {
            format!("{why}; a reload answers with the compiler's errors")
        }
        why => why.to_string(),
    };
    // The same sources do not build the second time either.
    ErrorObject::new(ErrorCode::Platform, why).retry(Retry::Never)
}

/// Why the application could not be explored. It is of a process the exploration started: told with a
/// code and a handle of its own, the client would take it for one of the app it is connected to.
fn not_explored(why: &Error) -> ErrorObject {
    let mut told = format!("the app cannot be explored: {why}");
    if matches!(why, Error::Gone { exit: Some(0), .. }) {
        told.push_str(
            ". One that keeps a single instance hands its start on to the one that runs already: explore \
             it with `flui drive explore` while no other runs",
        );
    }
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
    let steps = |of: &[Step], most: usize| -> Vec<String> {
        of.iter().take(most).map(ToString::to_string).collect()
    };
    report.silent = steps(&explored.silent, MAX_SILENT);
    report.refused = steps(&explored.refused, MAX_REFUSED);
    report.cut_short.clone_from(&explored.cut_short);
    report.found = explored.found.first().map(|found| {
        let launch = format!("Launch::executable(env!(\"CARGO_BIN_EXE_{binary}\"))");
        let mut failure = FoundFailure::default();
        failure.what = found.violation.to_string();
        failure.steps = found.steps.iter().map(ToString::to_string).collect();
        failure.is_minimal = found.is_minimal;
        failure.failed = found.again.failed;
        failure.runs = found.again.runs;
        // A test that cannot be written is no reason to keep the failure back.
        failure.test = found.to_test(&CodegenOptions::new(TEST, &launch)).ok();
        failure
    });
    report
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{Exploration, MAX_REFUSED, MAX_SILENT, told};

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
