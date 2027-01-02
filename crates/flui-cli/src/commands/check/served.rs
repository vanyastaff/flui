//! What answers `app.check` ([`crate::agent::explorer`]): the run's application, built from its sources as
//! they are now, and checked in processes beside the one that runs. Each check is held against an earlier
//! one of the run ([`Baselines`]), so that a client that edits and checks again reads what its edit changed.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use flui_driver::Interrupt;
use flui_foundation::sync::CrossThreadMutex;
use flui_protocol::check::{CheckParams, CheckReport, MAX_FAILURES, SHORTENING_SECONDS};
use flui_protocol::error::ErrorObject;

use super::against::Earlier;
use super::report::Report;
use super::{FAILURES, Search};
use crate::agent::explorer::Checks;
use crate::build::platform::BuildUnit;
use crate::commands::run::built_app::{BuiltApp, Heap};
use crate::commands::run::{BuildOf, not_built, not_explored};
use crate::interrupt::Stop;

/// How many baselines a run keeps, each of a check that was asked for otherwise.
const BASELINES: usize = 4;

// A baseline has fewer failures than its check looked for, and one that takes its place has none it had not.
const _: () = assert!(FAILURES + (FAILURES - 1) == MAX_FAILURES as usize);

/// Checks the application of the project in the working directory, for as long as the run lives.
pub(in crate::commands) fn checker() -> Arc<Checks> {
    let baselines = CrossThreadMutex::new(Baselines::default());
    Arc::new(move |params: &CheckParams, interrupt: &Interrupt| {
        check(params, interrupt, &baselines)
    })
}

fn check(
    params: &CheckParams,
    interrupt: &Interrupt,
    baselines: &CrossThreadMutex<Baselines>,
) -> Result<CheckReport, ErrorObject> {
    baselines.lock().begin(params);
    let build = BuildOf::Exploration(Stop::from(interrupt));
    let app = BuiltApp::build(&BuildUnit::DefaultBinary, false, Heap::Counted, &build)
        .map_err(|why| not_built(&why))?;
    let earlier = baselines.lock().of(params, app.package(), app.name());
    let failures = FAILURES + earlier.as_ref().map_or(0, |earlier| earlier.failures());
    let checked = Search {
        seed: params.seed,
        steps: u32::MAX,
        lasting: params.looks_for(),
        shortening: Duration::from_secs(SHORTENING_SECONDS.into()),
        failures,
        avoid: &params.avoid,
        args: &[],
    }
    .of(&app, interrupt, |_| {})
    .map_err(|why| not_explored(&why, "checked"))?;
    let mut report = Report::new(
        app.name(),
        app.package(),
        // The same words for each: a check is held against one that was asked for alike.
        "app_check".to_owned(),
        checked.lasted,
        &checked.explored,
        checked.step_report,
    );
    if let Some(earlier) = &earlier {
        report.hold_against(earlier);
    }
    let mut answer = report.answer();
    if !interrupt.is_raised()
        && let Some(check) = Earlier::of(&report, &checked.explored)
    {
        let is_worse = answer.since.as_ref().is_some_and(|since| since.is_worse);
        let refused = baselines.lock().settle(params, check, failures, is_worse);
        answer.failures.notes.extend(refused);
    }
    Ok(answer)
}

/// The checks of a run that later ones are held against: of those asked for alike, the last that was not
/// worse than the one it was held against itself. A defect an edit brought is so told as new by every check
/// until it is mended.
#[derive(Debug, Default)]
struct Baselines {
    /// The one used last at the end.
    kept: VecDeque<(CheckParams, Arc<Earlier>)>,
}

impl Baselines {
    /// A check asked for by `params` begins. One that is to begin afresh drops what was kept, whatever comes
    /// of it: the caller said that it is no measure any more.
    fn begin(&mut self, params: &CheckParams) {
        if params.afresh {
            self.kept.retain(|(asked, _)| !asks_alike(asked, params));
        }
    }

    /// What a check asked for by `params` of the target `app` of `package` is held against.
    fn of(&self, params: &CheckParams, package: &str, app: &str) -> Option<Arc<Earlier>> {
        let mut kept = self.kept.iter();
        kept.find(|(asked, earlier)| {
            asks_alike(asked, params) && earlier.check_same_app(package, app).is_ok()
        })
        .map(|(_, earlier)| Arc::clone(earlier))
    }

    /// Takes in a `check` made as `params` asked, which went on until its time was up or it had found `limit`
    /// failures. One that stopped at them saw less than the next will, and is not kept: the answer is why.
    fn settle(
        &mut self,
        params: &CheckParams,
        check: Earlier,
        limit: usize,
        is_worse: bool,
    ) -> Option<String> {
        if check.failures() >= limit {
            return Some(format!(
                "it stopped at {limit} failures, so no later check is held against it"
            ));
        }
        let at = (self.kept.iter()).position(|(asked, _)| asks_alike(asked, params));
        let had = at.and_then(|at| self.kept.remove(at));
        let kept = match had {
            Some((_, had)) if is_worse => had,
            _ => Arc::new(check),
        };
        if self.kept.len() == BASELINES {
            self.kept.pop_front();
        }
        self.kept.push_back((params.clone(), kept));
        None
    }
}

/// Whether two checks look for as long, by the same choices, at the same of the application.
fn asks_alike(one: &CheckParams, other: &CheckParams) -> bool {
    one.looks_for() == other.looks_for() && one.seed == other.seed && one.avoid == other.avoid
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn asking(params: serde_json::Value) -> CheckParams {
        serde_json::from_value(params).expect("parameters")
    }

    /// The score of what a check asked for by `params` is held against.
    fn held(baselines: &Baselines, params: &CheckParams) -> Option<u8> {
        let earlier = baselines.of(params, "shop", "shop");
        earlier.map(|earlier| earlier.score())
    }

    /// A check that went on to its end came to `score`.
    fn keep(baselines: &mut Baselines, params: &CheckParams, score: u8, is_worse: bool) {
        let refused = baselines.settle(params, Earlier::scoring(score, 0), FAILURES, is_worse);
        assert_eq!(refused, None);
    }

    /// What an edit made worse is new in each check until it is mended or taken for the state to go on from.
    #[test]
    fn a_check_is_held_against_the_last_that_was_not_worse() {
        let mut baselines = Baselines::default();
        let asked = CheckParams::default();
        baselines.begin(&asked);
        assert_eq!(held(&baselines, &asked), None);
        keep(&mut baselines, &asked, 90, false);
        keep(&mut baselines, &asked, 70, true);
        baselines.begin(&asked);
        assert_eq!(held(&baselines, &asked), Some(90));
        keep(&mut baselines, &asked, 95, false);
        assert_eq!(held(&baselines, &asked), Some(95));
        assert!(
            baselines.of(&asked, "shop", "till").is_none(),
            "another app"
        );

        let afresh = asking(json!({ "afresh": true }));
        baselines.begin(&afresh);
        assert_eq!(held(&baselines, &afresh), None);
        assert_eq!(held(&baselines, &asked), None, "whatever comes of it");
        keep(&mut baselines, &afresh, 70, false);
        assert_eq!(held(&baselines, &asked), Some(70));
    }

    /// What lies behind the failures it stopped at would be new to the next, though it was there. The one
    /// kept before stays.
    #[test]
    fn a_check_that_stopped_at_its_failures_is_no_measure() {
        let mut baselines = Baselines::default();
        let asked = CheckParams::default();
        keep(&mut baselines, &asked, 90, false);
        let stopped = Earlier::scoring(20, FAILURES);
        let refused = baselines.settle(&asked, stopped, FAILURES, false);
        let refused = refused.expect("the reader is told why");
        assert!(refused.contains("stopped at 3 failures"), "{refused}");
        assert_eq!(held(&baselines, &asked), Some(90));
        let short_of_it = Earlier::scoring(40, FAILURES - 1);
        assert_eq!(baselines.settle(&asked, short_of_it, FAILURES, false), None);
        assert_eq!(held(&baselines, &asked), Some(40));
    }

    /// A shorter look, or one that leaves something alone, is no measure of another. The default written out is
    /// the default. The one not used for the longest goes first.
    #[test]
    fn a_check_is_held_against_one_that_was_asked_for_alike() {
        let mut baselines = Baselines::default();
        let default = CheckParams::default();
        let others = [
            json!({ "seconds": 5 }),
            json!({ "seed": 1 }),
            json!({ "avoid": [{ "role": "button" }] }),
        ]
        .map(asking);
        keep(&mut baselines, &default, 90, false);
        assert_eq!(
            held(&baselines, &asking(json!({ "seconds": 30 }))),
            Some(90)
        );
        for (score, other) in (1..).zip(&others) {
            assert_eq!(held(&baselines, other), None, "{other:?}");
            keep(&mut baselines, other, score, false);
        }
        keep(&mut baselines, &default, 20, true);
        keep(&mut baselines, &asking(json!({ "seed": 2 })), 4, false);
        assert_eq!(held(&baselines, &others[0]), None, "it made room");
        assert_eq!(held(&baselines, &others[1]), Some(2));
        assert_eq!(held(&baselines, &default), Some(90));
    }
}
