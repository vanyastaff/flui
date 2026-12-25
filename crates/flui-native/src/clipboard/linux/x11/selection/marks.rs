//! The answers decided in one step and written in a later one, each under a
//! mark.
//!
//! The server may hand a gone client's ids to the next client that connects,
//! and a gone window's id to that client's window, which did not ask. So
//! whatever outlives the step that heard a request (one waiting on the owner
//! thread, an `INCR` transfer) hears the requestor's window from then on,
//! and the window's end drops it (the `transfer` module). An answer decided
//! later is written once a mark sent after it comes back: a zero-length
//! replace of a property of the thread's own window, whose `PropertyNotify`
//! arrives in order with every other event, so every event before it is
//! handled by then, and the answers follow with no round trip among them.
//! Only the server's report of that mark's new value counts, and one that
//! has not come back by [`REPLY_TIMEOUT`] when nothing is left to handle
//! gives way to a bounded round trip. A window that ended before the mark
//! reached the server is therefore never answered, nor refused. A step
//! handles at most
//! [`MAX_EVENTS_PER_STEP`](super::MAX_EVENTS_PER_STEP) events, so a flood
//! delays a decided answer only by the events ahead of its mark.
//!
//! **Known limits.** X cannot tell apart a window that ends, and whose id a
//! new window takes, after the thread last met the server (the request
//! itself, for an answer in the step that heard it; the mark, for one
//! decided later) and before the server carries out the write: only a server
//! grab would close that. Nor can it tell the thread's mark from another
//! client changing that property of the thread's window itself, which can
//! make a mark come back early.

use std::collections::VecDeque;

use web_time::Instant;
use x11rb::connection::SequenceNumber;
use x11rb::errors::ReplyOrIdError;
use x11rb::protocol::xproto::{self, AtomEnum, ConnectionExt as _, PropMode, Property};
use x11rb::wrapper::ConnectionExt as _;

use super::super::connection::{REPLY_TIMEOUT, serving_reply_within};
use super::Selections;
use super::report::Diagnostic;
use super::request::Request;

/// The bit an event's code carries when another client sent it
/// (`SendEvent`) rather than the server reporting it.
pub(super) const SENT_EVENT: u8 = 0x80;

/// The decided answers not written yet. A mark is a zero-length replace of
/// a property of the thread's own window, whose `PropertyNotify` comes back
/// in order with every other event: once it is read back, every event before
/// it is handled, a requestor whose window ended before it dropped
/// ([`Selections::gone`]), so the answers decided before it was sent go to
/// no window that took a gone one's id. At most one mark is in flight; marks
/// take turns between two properties, so one that comes back after its
/// deadline ([`Selections::mark_overdue`]) is not taken for the next.
#[derive(Default)]
pub(super) struct Pending {
    /// Decided before the mark in flight, written as it comes back.
    pub(super) marked: VecDeque<Request>,
    /// Decided since; the next mark covers them.
    pub(super) unmarked: VecDeque<Request>,
    /// Whether a mark is in flight.
    pub(super) in_flight: bool,
    /// Which of the window's two mark properties the mark in flight, or the
    /// last, replaced.
    pub(super) mark: usize,
    /// When the mark in flight is overdue.
    pub(super) deadline: Option<Instant>,
    /// The sequence of a round trip that stands in for an overdue mark: once
    /// every event the server sent before its reply is handled, the mark
    /// counts as back.
    pub(super) stand_in: Option<SequenceNumber>,
}

impl Pending {
    pub(super) fn len(&self) -> usize {
        self.marked.len() + self.unmarked.len()
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &Request> {
        self.marked.iter().chain(&self.unmarked)
    }

    pub(super) fn retain(&mut self, keep: impl Fn(&Request) -> bool) {
        self.marked.retain(&keep);
        self.unmarked.retain(&keep);
    }
}

impl Selections {
    /// Send a mark for the answers decided since the last one, unless one
    /// is in flight: they are written as it comes back.
    pub(super) fn mark_decided(&mut self) -> Result<(), ReplyOrIdError> {
        if self.pending.in_flight || self.pending.unmarked.is_empty() {
            return Ok(());
        }
        self.send_mark()
    }

    /// Send a mark covering every answer decided so far, on the other mark
    /// property than the last, overdue at [`REPLY_TIMEOUT`].
    pub(super) fn send_mark(&mut self) -> Result<(), ReplyOrIdError> {
        let unmarked = std::mem::take(&mut self.pending.unmarked);
        self.pending.marked.extend(unmarked);
        self.pending.in_flight = true;
        self.pending.stand_in = None;
        self.pending.mark = (self.pending.mark + 1) % self.atoms.marks.len();
        self.pending.deadline = Some(Instant::now() + REPLY_TIMEOUT);
        // A replace never fails on the type or format another client left
        // in the property, as an append would; the server stamps the
        // change, which the window hears.
        self.connection.change_property8(
            PropMode::REPLACE,
            self.window,
            self.atoms.marks[self.pending.mark],
            AtomEnum::INTEGER,
            &[],
        )?;
        Ok(())
    }

    /// A property of the thread's window that marks replace changed: the
    /// mark in flight comes back as the server's report of a new value of
    /// its own property. A deletion does not count, nor the other property
    /// (a mark that came back after its deadline), nor an event another
    /// client sent (`SendEvent`, its high bit set). What X cannot tell from
    /// the mark is another client changing that property itself, which can
    /// make a mark come back early (the module's known limits).
    pub(super) fn mark_changed(
        &mut self,
        event: &xproto::PropertyNotifyEvent,
    ) -> Result<(), ReplyOrIdError> {
        let sent_by_a_client = event.response_type & SENT_EVENT != 0;
        let ours = self.pending.in_flight
            && !sent_by_a_client
            && event.atom == self.atoms.marks[self.pending.mark]
            && event.state == Property::NEW_VALUE;
        if ours { self.mark_read() } else { Ok(()) }
    }

    /// The mark in flight is overdue at `now` and nothing is left to
    /// handle ([`Self::mark_overdue`]). Behind events still to be read, a
    /// mark is not lost, only behind them: a round trip, which waits, would
    /// only fall further behind a flood.
    pub(super) fn check_mark(&mut self, now: Instant) -> Result<(), ReplyOrIdError> {
        if self.pending.in_flight && self.pending.deadline.is_some_and(|due| due <= now) {
            self.mark_overdue()?;
        }
        Ok(())
    }

    /// The mark in flight did not come back by its deadline (the server is
    /// held, or lost it): one bounded round trip stands in for it. The
    /// answers the mark covers go out once every event the server sent before
    /// the reply is handled ([`Self::handle_events`]), on the same terms, a
    /// step's bound kept; a server that does not answer in time leaves them
    /// for the next deadline.
    fn mark_overdue(&mut self) -> Result<(), ReplyOrIdError> {
        let sync = self.connection.get_input_focus()?;
        let after = sync.sequence_number();
        if serving_reply_within(&self.connection, sync)?.is_some() {
            self.pending.stand_in = Some(after);
        } else {
            self.diagnostics.push(Diagnostic::ServerLate);
            self.pending.deadline = Some(Instant::now() + REPLY_TIMEOUT);
        }
        Ok(())
    }

    /// The events read so far reached `sequence` (`None`: every one read is
    /// handled): a round trip standing in for the mark in flight counts as
    /// the mark back once they passed its reply.
    pub(super) fn stood_in(
        &mut self,
        sequence: Option<SequenceNumber>,
    ) -> Result<(), ReplyOrIdError> {
        let passed = self
            .pending
            .stand_in
            .is_some_and(|after| sequence.is_none_or(|sequence| sequence >= after));
        if passed && self.pending.in_flight {
            self.mark_read()?;
        }
        Ok(())
    }

    /// The mark in flight came back: every event before it is handled, so
    /// the answers it covers are written, with no round trip among them.
    /// Each requestor stays heard until its answer is sent; a refused
    /// transfer is reported once the state is committed.
    fn mark_read(&mut self) -> Result<(), ReplyOrIdError> {
        self.pending.in_flight = false;
        self.pending.deadline = None;
        self.pending.stand_in = None;
        while let Some(requestor) = self
            .pending
            .marked
            .front()
            .map(|request| request.event.requestor)
        {
            let before = self.needs(requestor);
            let Some(request) = self.pending.marked.pop_front() else {
                break;
            };
            self.answer(request)?;
            self.release(requestor, before)?;
        }
        Ok(())
    }

    /// Handle events until the mark in flight comes back; `false` when
    /// `deadline` passes first, a flood of events included. The deadline is
    /// checked before each flush, so a close past it sends nothing more here.
    pub(super) fn read_marks(&mut self, deadline: Instant) -> Result<bool, ReplyOrIdError> {
        self.handle_until(|_| deadline, |thread| !thread.pending.in_flight)
    }
}
