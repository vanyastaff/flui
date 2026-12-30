//! The calls that only wait for something in the app. Each is made over a connection of its own, on
//! a thread of its own, since a conversation with the app is answered one request at a time: a wait
//! over the connection that reads would hold up every read until it ends.
//!
//! Such a call leaves nothing in the app, so its connection holds nothing and is closed behind it.

use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::time::Instant;

use flui_protocol::error::{ErrorCode, ErrorObject, Retry};

use super::calls::{CameTo, Made, Turn};
use super::session::{self, Answer};
use super::{Event, result, streams};
use crate::Driver;

/// The waits under way.
pub(super) struct Waits {
    events: SyncSender<Event>,
    /// Where each says that it ended.
    ends: Sender<Instant>,
    ended: Receiver<Instant>,
    under_way: usize,
    last_end: Option<Instant>,
}

impl Waits {
    /// The waits that tell `events` as the app holds them, and what they came to.
    pub(super) fn new(events: SyncSender<Event>) -> Self {
        let (ends, ended) = mpsc::channel();
        Self {
            events,
            ends,
            ended,
            under_way: 0,
            last_end: None,
        }
    }

    /// Makes the call of `turn` over `connection`.
    ///
    /// # Errors
    ///
    /// `busy`, when there is no thread for it.
    pub(super) fn make(&mut self, turn: Turn, connection: Driver) -> Result<(), ErrorObject> {
        // Counted first: one that gets no thread says that it ended as well.
        self.under_way += 1;
        let end = End(self.ends.clone());
        let spawned = streams::spawn("flui-mcp-wait", self.events.clone(), move |events| {
            let _end = end;
            wait(turn, connection, events);
        });
        spawned.map_err(|why| {
            let why = format!("there is no thread to wait on: {why}");
            let mut error = ErrorObject::new(ErrorCode::Busy, why);
            error.retry = Retry::Soon;
            error
        })
    }

    /// Until when one was under way: now, while one is.
    pub(super) fn lasted_until(&mut self) -> Option<Instant> {
        while let Ok(at) = self.ended.try_recv() {
            self.under_way -= 1;
            self.last_end = self.last_end.max(Some(at));
        }
        if self.under_way > 0 {
            Some(Instant::now())
        } else {
            self.last_end
        }
    }
}

/// Says that a wait ended, however it did.
struct End(Sender<Instant>);

impl Drop for End {
    fn drop(&mut self) {
        // A server that is gone counts none.
        let _ = self.0.send(Instant::now());
    }
}

/// Waits, and tells `events` as the app holds the wait and what it came to.
fn wait(turn: Turn, mut connection: Driver, events: &SyncSender<Event>) {
    let Turn { ticket, mut call } = turn;
    let run = connection.hello().epoch.mark();
    let ask = |connection: &mut Driver, params| {
        let params = session::with_a_window(connection, run, call.row, params)?;
        // The next call may bring about what this waits for, once and for no longer than a frame, and
        // goes over another connection, which nothing in the app orders with this one.
        let events = events.clone();
        connection.tell_once_parked(move || {
            // A server that is gone lets no call go on.
            let _ = events.send(Event::Parked(ticket));
        });
        connection.call_with_payload(call.row.name, params)
    };
    let answered = call.arguments.for_run(Some(run)).map(|params| {
        connection.interruptible(&call.interrupt, |connection| ask(connection, params))
    });
    // The place it has in the app is free before its client asks for the next.
    drop(connection);
    let result = |outcome| CameTo::Result(result::of(call.row, outcome, call.budget));
    let came_to = match answered {
        Err(refusal) => result(Err(refusal)),
        Ok(Ok((value, image))) => {
            let run = Some(run);
            result(Ok(Answer { value, image, run }))
        }
        Ok(Err(error)) if call.goes_again && session::has_lost_the_app(&error) => {
            call.goes_again = false;
            CameTo::Again(call)
        }
        Ok(Err(error)) => result(Err(session::refusal(&error, run))),
    };
    // Nobody waits for what a server that is gone was asked.
    let _ = events.send(Event::Made(Made { ticket, came_to }));
}
