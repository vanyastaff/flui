//! The thread that makes the calls in their turn, and hands those that only wait on to the
//! [`Waits`]: while it waits for the app, the server goes on answering its client.

use std::io;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use serde_json::Value;

use super::budget::Budget;
use super::session::Session;
use super::waits::Waits;
use super::{Event, Grant, Host, result};
use crate::Interrupt;
use crate::rows::{Arguments, Row};

/// A tool's call, checked.
#[derive(Debug)]
pub(super) struct Call {
    pub(super) row: &'static Row,
    pub(super) arguments: Arguments,
    pub(super) budget: Budget,
    /// Raised once nobody waits for it.
    pub(super) interrupt: Interrupt,
    /// Whether it is one of the [`Waits`], which hold up no other.
    pub(super) only_waits: bool,
    /// Whether such a one may still be made anew, once, where the app goes meanwhile.
    pub(super) goes_again: bool,
}

/// A call whose turn it is.
#[derive(Debug)]
pub(super) struct Turn {
    /// What the events of it name it by.
    pub(super) ticket: u64,
    pub(super) call: Call,
}

/// The end of a call.
#[derive(Debug)]
pub(super) struct FinishedCall {
    /// Its [`Turn`]'s.
    pub(super) ticket: u64,
    pub(super) came_to: CameTo,
}

/// What a call came to.
#[derive(Debug)]
pub(super) enum CameTo {
    /// The tool's result.
    Result(Value),
    /// Nothing yet: the app a wait was asked of is gone, and it is to be made anew.
    Again(Call),
}

/// The thread, and the way to it.
pub(super) struct Calls {
    /// `None` once no call is to come.
    to_make: Option<SyncSender<Turn>>,
    /// Raised once nobody waits for what the thread does between the calls.
    left: Interrupt,
    /// `None` once it ended.
    thread: Option<JoinHandle<()>>,
}

impl Calls {
    /// Starts the thread, which tells `events` what each call came to and tends the connections
    /// between them.
    pub(super) fn start(
        host: impl Host + Send + 'static,
        grant: &Grant,
        events: SyncSender<Event>,
    ) -> io::Result<Self> {
        let (to_make, asked) = mpsc::sync_channel(1);
        let grant = grant.clone();
        let left = Interrupt::new();
        let leaves = left.clone();
        let thread = thread::Builder::new()
            .name("flui-mcp-calls".to_owned())
            .spawn(move || {
                let events = Ending(events);
                let mut session = Session::new(host, &grant, leaves);
                make(&asked, &events.0, &mut session);
                session.end();
            })?;
        Ok(Self {
            to_make: Some(to_make),
            left,
            thread: Some(thread),
        })
    }

    /// Makes the call of `turn`, whose end is an [`Event::Made`]. The one before it ended, or stands
    /// apart since its [`Event::Queued`].
    pub(super) fn make(&self, turn: Turn) {
        if let Some(to_make) = &self.to_make {
            // A thread that ended says so by an event of its own, which ends the server.
            let _ = to_make.send(turn);
        }
    }

    /// Tells the thread that no call is to come. It closes the connections and ends, which is an
    /// [`Event::CallsEnded`], once it is done with what it does.
    pub(super) fn close(&mut self) {
        self.to_make = None;
    }

    /// Has the thread give up what it does between two calls: nobody waits for that either.
    pub(super) fn leave(&self) {
        self.left.raise();
    }

    /// Takes the end of the thread, which said that it ended.
    ///
    /// # Panics
    ///
    /// With what the thread panicked with.
    pub(super) fn end(&mut self) {
        if let Some(thread) = self.thread.take()
            && let Err(payload) = thread.join()
        {
            std::panic::resume_unwind(payload);
        }
    }

    pub(super) const fn have_ended(&self) -> bool {
        self.thread.is_none()
    }
}

/// Says that the thread ended, however it did.
struct Ending(SyncSender<Event>);

impl Drop for Ending {
    fn drop(&mut self) {
        // A server that is gone has nothing to end.
        let _ = self.0.send(Event::CallsEnded);
    }
}

fn make<H: Host>(asked: &Receiver<Turn>, events: &SyncSender<Event>, session: &mut Session<H>) {
    let mut waits = Waits::new(events.clone());
    loop {
        let until = session.next_tending(waits.lasted_until());
        let turn = match receive(asked, until) {
            Ok(turn) => turn,
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {
                session.tend(waits.lasted_until());
                continue;
            }
        };
        let (ticket, row, budget) = (turn.ticket, turn.call.row, turn.call.budget);
        let connection = if turn.call.only_waits {
            let (connection, news) = session.connect_a_wait(&turn.call);
            // Told before the wait is made, whose own result may be the first to say it.
            let _ = events.send(Event::News(news));
            connection
        } else {
            Ok(None)
        };
        let answer = match connection {
            Ok(Some(connection)) => match waits.make(turn, connection) {
                Ok(()) => continue,
                Err(why) => Err(why),
            },
            Ok(None) => {
                let call = turn.call;
                let (answer, news) = session.call(row, &call.arguments, budget, call.interrupt);
                let _ = events.send(Event::News(news));
                answer
            }
            Err(why) => Err(why),
        };
        let came_to = CameTo::Result(result::of(row, answer, budget));
        let made = Event::Made(FinishedCall { ticket, came_to });
        if events.send(made).is_err() {
            return;
        }
    }
}

/// The next of `messages`, waited for `until` then, or for as long as it takes.
pub(super) fn receive<T>(
    messages: &Receiver<T>,
    until: Option<Instant>,
) -> Result<T, RecvTimeoutError> {
    match until {
        Some(until) => messages.recv_timeout(until.saturating_duration_since(Instant::now())),
        None => messages
            .recv()
            .map_err(|mpsc::RecvError| RecvTimeoutError::Disconnected),
    }
}
