//! The thread that makes the calls, one after another: while one waits for the app, the server
//! goes on answering its client.

use std::io;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::budget::Budget;
use super::process::{Handles, Read};
use super::session::{Called, Lost, Session};
use super::{Event, Host, result};
use crate::rows::Row;

/// A tool's call, checked.
#[derive(Debug)]
pub(super) struct Call {
    pub(super) row: &'static Row,
    pub(super) arguments: Value,
    pub(super) budget: Budget,
    /// The handles the arguments name, by what the client had been sent when it asked.
    pub(super) handles: Handles,
}

/// What a call came to.
#[derive(Debug)]
pub(super) struct Made {
    /// The tool's result.
    pub(super) result: Value,
    /// The handles in it.
    pub(super) read: Read,
    /// What went with a connection since the last call.
    pub(super) lost: Option<Lost>,
}

/// The thread, and the way to it.
pub(super) struct Calls {
    /// `None` once no call is to come.
    calls: Option<SyncSender<Call>>,
    thread: JoinHandle<()>,
}

impl Calls {
    /// Starts the thread, which tells `events` what each call came to and closes a connection
    /// after `idle_timeout` with none.
    pub(super) fn start(
        host: impl Host + Send + 'static,
        idle_timeout: Option<Duration>,
        events: SyncSender<Event>,
    ) -> io::Result<Self> {
        let (calls, asked) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("flui-mcp-calls".to_owned())
            .spawn(move || {
                let events = Ending(events);
                make(&asked, &events, Session::new(host), idle_timeout);
            })?;
        let calls = Some(calls);
        Ok(Self { calls, thread })
    }

    /// Makes `call`, whose answer is an [`Event::Made`]. The one before it was answered.
    pub(super) fn make(&self, call: Call) {
        if let Some(calls) = &self.calls {
            // A thread that ended says so by an event of its own, which ends the server.
            let _ = calls.send(call);
        }
    }

    /// Tells the thread that no call is to come. It closes the connections and ends, which is an
    /// [`Event::CallsEnded`], once it is done with what it does.
    pub(super) fn close(&mut self) {
        self.calls = None;
    }

    /// Waits for the thread, which said that it ended.
    ///
    /// # Panics
    ///
    /// With what the thread panicked with.
    pub(super) fn end(self) {
        if let Err(payload) = self.thread.join() {
            std::panic::resume_unwind(payload);
        }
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

fn make<H: Host>(
    asked: &Receiver<Call>,
    events: &Ending,
    mut session: Session<H>,
    idle_timeout: Option<Duration>,
) {
    loop {
        let idle_at = idle_timeout.and_then(|timeout| session.idle_at(timeout));
        match receive(asked, idle_at) {
            Ok(call) => {
                let Called {
                    answer,
                    mut read,
                    lost,
                } = session.call(call.row, call.arguments, &call.handles);
                let result = result::of(call.row, answer, call.budget);
                read.keep_shown(result::text_of(&result));
                if events
                    .0
                    .send(Event::Made(Made { result, read, lost }))
                    .is_err()
                {
                    return;
                }
            }
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {
                if let Some(timeout) = idle_timeout {
                    session.close_idle(timeout);
                }
            }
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
