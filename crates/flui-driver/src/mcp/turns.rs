//! Whose turn it is among the calls a client asked for.
//!
//! A call is made once every one before it was answered, so that a read finds what the act before it
//! did. One that only waits is asked of the app in its turn as well, and then stands apart: it holds up
//! none of those after it, which may bring about what it waits for.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::calls::{Call, Turn};
use super::message::{self, Era, Request};
use crate::Interrupt;
use crate::rows::Row;

/// How many calls wait for their turn. One more is refused, so the server goes on reading.
pub(super) const CALLS_WAITING: usize = 64;

/// How many waits are under way at once, each over a connection of its own. The app of a page has the
/// fewest, eight: two are `flui run`'s, two the server's others, and one is left to a person who
/// drives it. A wait past these is made when one of them ends, and what comes after it is not held up.
pub(super) const WAITS: usize = 3;

/// How often a client that asked to hear how a call goes is told that it still does.
const SAID_EVERY: Duration = Duration::from_secs(2);

/// Who asked for a call.
#[derive(Debug)]
pub(super) struct Caller {
    pub(super) id: Value,
    pub(super) era: Era,
    progress: Option<Progress>,
}

/// What a client is told of a call while it is not answered.
#[derive(Debug)]
struct Progress {
    /// The client's name for it.
    token: Value,
    asked: Instant,
    /// When it was last told of it, or asked for it.
    said: Instant,
}

impl Caller {
    /// Who asked for the call of `request`.
    pub(super) fn of(request: &Request, era: Era) -> Self {
        let now = Instant::now();
        let progress = request.progress_token().map(|token| Progress {
            token: token.clone(),
            asked: now,
            said: now,
        });
        Self {
            id: request.id.clone(),
            era,
            progress,
        }
    }
}

/// A call that was handed on.
#[derive(Debug)]
struct UnderWay {
    ticket: u64,
    /// `None` once they withdrew it: it is at its end within a moment.
    caller: Option<Caller>,
    row: &'static Row,
    interrupt: Interrupt,
    /// Whether it holds up no other.
    is_apart: bool,
}

/// The calls that are not answered yet.
#[derive(Debug, Default)]
pub(super) struct Turns {
    /// The next first.
    waiting: VecDeque<(Caller, Call)>,
    under_way: Vec<UnderWay>,
    /// How many were handed on.
    handed_on: u64,
}

impl Turns {
    pub(super) fn is_empty(&self) -> bool {
        self.waiting.is_empty() && self.under_way.is_empty()
    }

    /// Has `call` wait for its turn.
    ///
    /// # Errors
    ///
    /// With the call, when [`CALLS_WAITING`] do.
    pub(super) fn ask(&mut self, caller: Caller, call: Call) -> Result<(), Call> {
        if self.waiting.len() >= CALLS_WAITING {
            return Err(call);
        }
        self.waiting.push_back((caller, call));
        Ok(())
    }

    /// Has a wait that lost the app under way be made anew, before those that wait.
    pub(super) fn ask_again(&mut self, caller: Caller, call: Call) {
        self.waiting.push_front((caller, call));
    }

    /// The call to make now, which is under way from here on; `None` while one holds it up.
    pub(super) fn next(&mut self) -> Option<Turn> {
        if self.under_way.iter().any(|call| !call.is_apart) {
            return None;
        }
        let has_room = self.under_way.len() < WAITS;
        let mut waiting = self.waiting.iter();
        let next = waiting.position(|(_, call)| has_room || !call.only_waits)?;
        let (caller, call) = self.waiting.remove(next)?;
        self.handed_on += 1;
        self.under_way.push(UnderWay {
            ticket: self.handed_on,
            caller: Some(caller),
            row: call.row,
            interrupt: call.interrupt.clone(),
            is_apart: false,
        });
        Some(Turn {
            ticket: self.handed_on,
            call,
        })
    }

    /// Lets the calls after the wait `ticket` go on: the app holds it, and sees what they bring about.
    pub(super) fn stands_apart(&mut self, ticket: u64) {
        let mut under_way = self.under_way.iter_mut();
        if let Some(wait) = under_way.find(|call| call.ticket == ticket) {
            wait.is_apart = true;
        }
    }

    /// Notes the end of the call `ticket`, and says who waits for what it came to.
    pub(super) fn ended(&mut self, ticket: u64) -> Option<Caller> {
        let mut under_way = self.under_way.iter();
        let at = under_way.position(|call| call.ticket == ticket)?;
        self.under_way.swap_remove(at).caller
    }

    /// Lets the call of request `id` go: one whose turn has not come is never made. What was
    /// answered already is no longer here.
    pub(super) fn withdraw(&mut self, id: &Value) {
        self.waiting.retain(|(caller, _)| caller.id != *id);
        for call in &mut self.under_way {
            if call.caller.take_if(|caller| caller.id == *id).is_some() {
                call.interrupt.raise();
            }
        }
    }

    /// Lets every call go.
    pub(super) fn withdraw_all(&mut self) {
        self.waiting.clear();
        for call in &mut self.under_way {
            call.caller = None;
            call.interrupt.raise();
        }
    }

    /// When a client is next to be told that a call of its goes on.
    pub(super) fn to_be_said_at(&self) -> Option<Instant> {
        let under_way = self
            .under_way
            .iter()
            .filter_map(|call| call.caller.as_ref());
        let waiting = self.waiting.iter().map(|(caller, _)| caller);
        let told = under_way.chain(waiting);
        told.filter_map(|caller| Some(caller.progress.as_ref()?.said + SAID_EVERY))
            .min()
    }

    /// The messages that tell of each call that `now` is due that it goes on.
    pub(super) fn say(&mut self, now: Instant) -> Vec<Value> {
        let ahead = self.under_way.iter().find(|call| !call.is_apart);
        let ahead = ahead.map(|call| call.row.method().tool_name());
        let mut said = Vec::new();
        for call in &mut self.under_way {
            let progress = call.caller.as_mut().and_then(|it| it.progress.as_mut());
            said.extend(progress.and_then(|it| it.say(now, &call.row.method().tool_name())));
        }
        for (caller, call) in &mut self.waiting {
            let progress = caller.progress.as_mut();
            said.extend(progress.and_then(|it| {
                let tool = call.row.method().tool_name();
                let behind = ahead.as_deref().unwrap_or("the waits under way");
                it.say(now, &format!("{tool}, behind {behind}"))
            }));
        }
        said
    }
}

impl Progress {
    /// The message that the call, which is `at` this, goes on; `None` before the next is due.
    fn say(&mut self, now: Instant, at: &str) -> Option<Value> {
        if now < self.said + SAID_EVERY {
            return None;
        }
        self.said = now;
        let seconds = now.duration_since(self.asked).as_secs();
        let words = format!("{at}: {seconds} s");
        Some(message::progress(&self.token, seconds, &words))
    }
}
