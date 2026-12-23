//! The thread that makes the calls, one after another: while one waits for the app, the server
//! goes on answering its client.

use std::io;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use serde_json::Value;

use super::budget::Budget;
use super::session::{News, Session};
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
}

/// What a call came to.
#[derive(Debug)]
pub(super) struct Made {
    /// The tool's result.
    pub(super) result: Value,
    /// What happened to the connections since the last call.
    pub(super) news: News,
}

/// The thread, and the way to it.
pub(super) struct Calls {
    /// `None` once no call is to come.
    to_make: Option<SyncSender<Call>>,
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
                make(&asked, &events, &mut session);
                session.end();
            })?;
        Ok(Self {
            to_make: Some(to_make),
            left,
            thread: Some(thread),
        })
    }

    /// Makes `call`, whose answer is an [`Event::Made`]. The one before it was answered.
    pub(super) fn make(&self, call: Call) {
        if let Some(to_make) = &self.to_make {
            // A thread that ended says so by an event of its own, which ends the server.
            let _ = to_make.send(call);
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

fn make<H: Host>(asked: &Receiver<Call>, events: &Ending, session: &mut Session<H>) {
    loop {
        match receive(asked, session.to_be_tended_at()) {
            Ok(call) => {
                let (answer, news) = session.call(call.row, &call.arguments, call.interrupt);
                let result = result::of(call.row, answer, call.budget);
                let made = Made { result, news };
                if events.0.send(Event::Made(made)).is_err() {
                    return;
                }
            }
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => session.tend(),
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
