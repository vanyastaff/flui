//! The explorations and the checks clients of the run endpoint ask for (`app.explore` and `app.check`,
//! ADR-0238 §10).
//!
//! One takes as long as its client says and the shortening of what it finds, so it is made on a thread
//! of its own while the endpoint and the run go on, and one of either at a time: two would take the same
//! desktop from each other. A client that goes or withdraws its call ends it, and so does the end of the
//! endpoint, which lets go of every call it owes
//! ([`Answering::interrupt`](super::serving::Answering::interrupt)) and then waits for the thread: nothing it
//! started is left behind.

use std::sync::{Arc, Weak};
use std::thread::{self, JoinHandle};

use flui_driver::Interrupt;
use flui_foundation::panic;
use flui_protocol::act::{Effect, EffectKind};
use flui_protocol::check::{CheckParams, CheckReport};
use flui_protocol::error::{ErrorCode, ErrorObject, Retry};
use flui_protocol::explore::{ExploreParams, ExploreReport, MAX_SECONDS};
use flui_protocol::locator::Locator;
use serde::Serialize;

use super::serving::{Answer, CallDisposition, busy, handed_on, refused};
use crate::interrupt;

/// Builds and explores the run's application as the parameters say, for as long as the interrupt is not
/// raised.
pub(crate) type Explores =
    dyn Fn(&ExploreParams, &Interrupt) -> Result<ExploreReport, ErrorObject> + Send + Sync;

/// Builds and checks the run's application, as [`Explores`] explores it.
pub(crate) type Checks =
    dyn Fn(&CheckParams, &Interrupt) -> Result<CheckReport, ErrorObject> + Send + Sync;

/// What a run does with its application where nobody tried.
#[derive(Clone)]
pub(crate) struct Searches {
    /// Answers `app.explore`.
    pub(crate) explores: Arc<Explores>,
    /// Answers `app.check`.
    pub(crate) checks: Arc<Checks>,
}

/// Makes the searches, one at a time. Dropped, it ends the one under way and waits for it.
pub(super) struct Explorer {
    searches: Searches,
    under_way: Option<UnderWay>,
}

struct UnderWay {
    /// Held by the search until it has come to its answer.
    turn: Weak<()>,
    interrupt: Interrupt,
    thread: JoinHandle<()>,
}

impl Explorer {
    pub(super) fn new(searches: Searches) -> Self {
        Self {
            searches,
            under_way: None,
        }
    }

    /// Begins the exploration `params` ask for.
    ///
    /// # Errors
    ///
    /// The refusal of parameters no exploration takes, `busy` while another search is made, and `platform`
    /// where no thread starts.
    pub(super) fn explore(
        &mut self,
        params: ExploreParams,
    ) -> Result<CallDisposition, ErrorObject> {
        check_parameters(params.seconds, &params.avoid)?;
        let explores = Arc::clone(&self.searches.explores);
        self.begin(
            "exploration",
            "the run ended before the exploration did",
            move |stop| explores(&params, stop),
            |report| report.found.is_some(),
        )
    }

    /// Begins the check `params` ask for.
    ///
    /// # Errors
    ///
    /// Those of [`Self::explore`].
    pub(super) fn check(&mut self, params: CheckParams) -> Result<CallDisposition, ErrorObject> {
        check_parameters(params.seconds, &params.avoid)?;
        let checks = Arc::clone(&self.searches.checks);
        self.begin(
            "check",
            "the run ended before the check did",
            move |stop| checks(&params, stop),
            |report| !report.found.is_empty(),
        )
    }

    /// Has a thread `search`, a `what` whose report says by `has_found` whether it found a failure, and
    /// that a client hears of as `unanswered` where the run ends first.
    fn begin<R: Serialize + 'static>(
        &mut self,
        what: &'static str,
        unanswered: &'static str,
        search: impl Fn(&Interrupt) -> Result<R, ErrorObject> + Send + 'static,
        has_found: fn(&R) -> bool,
    ) -> Result<CallDisposition, ErrorObject> {
        if self
            .under_way
            .as_ref()
            .is_some_and(|last| last.turn.strong_count() > 0)
        {
            return Err(busy(
                "the app is being explored or checked already; one of these runs at a time",
            ));
        }
        let (answer, awaited) = handed_on(unanswered, false);
        let interrupt = answer.interrupt().clone();
        let turn = Arc::new(());
        let is_taken = Arc::downgrade(&turn);
        let make = move || {
            if !answer.begin() {
                return;
            }
            let told = made(what, search, has_found, answer.interrupt());
            // Given up before the answer goes: who reads it may ask for the next one at once.
            drop(turn);
            if let Some(told) = told {
                answer.with(told);
            }
        };
        let thread = thread::Builder::new()
            .name("flui-explore".to_owned())
            .spawn(make)
            .map_err(|why| {
                refused(
                    ErrorCode::Platform,
                    format!("no thread for the {what}: {why}"),
                )
            })?;
        self.under_way = Some(UnderWay {
            turn: is_taken,
            interrupt,
            thread,
        });
        Ok(CallDisposition::HandedOn(awaited))
    }
}

impl Drop for Explorer {
    fn drop(&mut self) {
        if let Some(last) = self.under_way.take() {
            last.interrupt.raise();
            // What it panicked with was answered.
            let _ = last.thread.join();
        }
    }
}

/// The answer to a `search`, a `what`: its report, or why there is none. Nothing where it was
/// stopped before it found a failure: having found none is no news then, nor is a build that was ended, and
/// whoever still waits is told what stopped it. The end of the run stops it twice: by the word the run got
/// itself, and by the interrupt once the endpoint goes.
fn made<R: Serialize>(
    what: &str,
    search: impl Fn(&Interrupt) -> Result<R, ErrorObject>,
    has_found: fn(&R) -> bool,
    stop: &Interrupt,
) -> Option<Answer> {
    let made = panic::catch(|| search(stop));
    let found = matches!(&made, Ok(Ok(report)) if has_found(report));
    if (stop.is_raised() || interrupt::is_ending()) && !found {
        return None;
    }
    Some(match made {
        Ok(Ok(report)) => Answer::of(&report),
        Ok(Err(why)) => why.into(),
        Err(caught) => {
            let why = caught.text().unwrap_or("it panicked");
            ErrorObject::new(ErrorCode::Platform, format!("the {what} failed: {why}"))
                .retry(Retry::Never)
                .effect(Effect::new(EffectKind::MayHaveRun))
                .into()
        }
    })
}

/// Refuses what the schema of the parameters says and a reader of them does not hold.
fn check_parameters(seconds: Option<u32>, avoid: &[Locator]) -> Result<(), ErrorObject> {
    let why = if seconds.is_some_and(|seconds| !(1..=MAX_SECONDS).contains(&seconds)) {
        format!("`seconds` is from 1 to {MAX_SECONDS}")
    } else if avoid.iter().any(|locator| !locator.asks_of_one_element()) {
        "`avoid` takes locators that say what an element is: its role, name, value, description, \
         identifier and state, not where it stands"
            .to_owned()
    } else {
        return Ok(());
    };
    Err(refused(ErrorCode::InvalidArgument, why))
}
