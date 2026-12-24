//! The explorations clients of the run endpoint ask for (`app.explore`, ADR-0238 §10).
//!
//! One takes as long as its client says and the shortening of what it finds, so it is made on a thread
//! of its own while the endpoint and the run go on, and one at a time: two would take the same desktop
//! from each other. A client that goes or withdraws its call ends it, and so does the end of the endpoint,
//! which lets go of every call it owes ([`Answering::interrupt`](super::serving::Answering::interrupt)) and
//! then waits for the thread: nothing it started is left behind.

use std::sync::{Arc, Weak};
use std::thread::{self, JoinHandle};

use flui_driver::Interrupt;
use flui_foundation::panic;
use flui_protocol::act::{Effect, EffectKind};
use flui_protocol::error::{ErrorCode, ErrorObject, Retry};
use flui_protocol::explore::{ExploreParams, ExploreReport, MAX_SECONDS};

use super::serving::{Answer, Taken, busy, handed_on, refused};
use crate::interrupt;

/// Builds and explores the run's application as the parameters say, for as long as the interrupt is not
/// raised.
pub(crate) type Explores =
    dyn Fn(&ExploreParams, &Interrupt) -> Result<ExploreReport, ErrorObject> + Send + Sync;

/// Makes the explorations, one at a time. Dropped, it ends the one under way and waits for it.
pub(super) struct Explorer {
    explores: Arc<Explores>,
    under_way: Option<UnderWay>,
}

struct UnderWay {
    /// Held by the exploration until it has come to its answer.
    turn: Weak<()>,
    interrupt: Interrupt,
    thread: JoinHandle<()>,
}

impl Explorer {
    pub(super) fn new(explores: Arc<Explores>) -> Self {
        Self {
            explores,
            under_way: None,
        }
    }

    /// Begins the exploration `params` ask for.
    ///
    /// # Errors
    ///
    /// The refusal of parameters no exploration takes, `busy` while another one is made, and `platform`
    /// where no thread starts.
    pub(super) fn explore(&mut self, params: ExploreParams) -> Result<Taken, ErrorObject> {
        checked(&params)?;
        if self
            .under_way
            .as_ref()
            .is_some_and(|last| last.turn.strong_count() > 0)
        {
            return Err(busy(
                "the app is being explored already; one exploration runs at a time",
            ));
        }
        let (answer, awaited) = handed_on("the run ended before the exploration did", false);
        let interrupt = answer.interrupt().clone();
        let turn = Arc::new(());
        let is_taken = Arc::downgrade(&turn);
        let explores = Arc::clone(&self.explores);
        let explore = move || {
            if !answer.begin() {
                return;
            }
            let told = explored(&*explores, &params, answer.interrupt());
            // Given up before the answer goes: who reads it may ask for the next one at once.
            drop(turn);
            if let Some(told) = told {
                answer.with(told);
            }
        };
        let thread = thread::Builder::new()
            .name("flui-explore".to_owned())
            .spawn(explore)
            .map_err(|why| {
                refused(
                    ErrorCode::Platform,
                    format!("no thread to explore the app on: {why}"),
                )
            })?;
        self.under_way = Some(UnderWay {
            turn: is_taken,
            interrupt,
            thread,
        });
        Ok(Taken::HandedOn(awaited))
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

/// The answer to an exploration as `params` say: its report, or why there is none. Nothing where it was
/// stopped before it found a failure: having found none is no news then, nor is a build that was ended, and
/// whoever still waits is told what stopped it. The end of the run stops it twice: by the word the run got
/// itself, and by the interrupt once the endpoint goes.
fn explored(explores: &Explores, params: &ExploreParams, stop: &Interrupt) -> Option<Answer> {
    let made = panic::catch(|| explores(params, stop));
    let found = matches!(&made, Ok(Ok(report)) if report.found.is_some());
    if (stop.is_raised() || interrupt::is_ending()) && !found {
        return None;
    }
    Some(match made {
        Ok(Ok(report)) => Answer::of(&report),
        Ok(Err(why)) => why.into(),
        Err(caught) => {
            let why = caught.text().unwrap_or("it panicked");
            ErrorObject::new(
                ErrorCode::Platform,
                format!("the exploration failed: {why}"),
            )
            .retry(Retry::Never)
            .effect(Effect::new(EffectKind::MayHaveRun))
            .into()
        }
    })
}

/// Refuses what the schema of [`ExploreParams`] says and a reader of it does not hold.
fn checked(params: &ExploreParams) -> Result<(), ErrorObject> {
    let why = if params
        .seconds
        .is_some_and(|seconds| !(1..=MAX_SECONDS).contains(&seconds))
    {
        format!("`seconds` is from 1 to {MAX_SECONDS}")
    } else if params
        .avoid
        .iter()
        .any(|locator| !locator.asks_of_one_element())
    {
        "`avoid` takes locators that say what an element is: its role, name, value, description, \
         identifier and state, not where it stands"
            .to_owned()
    } else {
        return Ok(());
    };
    Err(refused(ErrorCode::InvalidArgument, why))
}
