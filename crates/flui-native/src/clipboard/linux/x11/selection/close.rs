//! The end of the clipboard thread: what it still owes as its loop ends (at
//! `Stop`, as the connection fails, or by a panic, which is carried past
//! this).
//!
//! The requests still waiting on the owner thread are refused, no transfer
//! starts and no write takes a selection, and the answers owed are written
//! under a mark. The close, a step of its own, waits on the server, marks,
//! replies and writes alike, at most [`CLOSE_TIMEOUT`], with a last mark to
//! see the server carry them out, and reports the answers it had to drop.

use std::time::Duration;

use flui_foundation::panic::FirstPanic;
use flui_platform::ClipboardError;
use web_time::Instant;
use x11rb::connection::Connection as _;
use x11rb::errors::ReplyOrIdError;

use super::report::Diagnostic;
use super::{Phase, Selection, Selections};

/// How long the thread, as it ends, waits on the server: for its marks to
/// come back (the answers still owed are written once the first does, and
/// the last shows the server carried them out before the connection closes)
/// and for any reply or write a handler waits on meanwhile, the close being
/// a step of its own; past it, a write the socket takes at once still goes
/// out. A server another client holds, or a link that died, holds up the
/// application's exit no longer than this once the thread reads its `Stop`,
/// and twice as long when the clipboard holds a text, since whether a
/// clipboard manager runs is asked first; a manager that runs has its own
/// time before this (the `hand_over` module). The batch
/// that holds `Stop` waits on no reply. What the thread waited on when it
/// came ends first: a reply at
/// [`REPLY_TIMEOUT`](super::super::connection::REPLY_TIMEOUT), a write once
/// it sends nothing for as long, and at the latest that and its size at
/// [`MIN_WRITE_RATE`](super::super::connection::MIN_WRITE_RATE) from its
/// first call to the socket.
pub(super) const CLOSE_TIMEOUT: Duration = Duration::from_millis(300);

impl Selection {
    /// The thread ends: every read and write still waiting is answered
    /// [`ClipboardError::Gone`], each delivery contained, so one that panics
    /// leaves the others answered too, and the first failure goes on.
    pub(super) fn abandon(&mut self) {
        let mut failure = FirstPanic::new();
        let waiting = std::mem::take(&mut self.readers);
        for reader in waiting
            .into_iter()
            .chain(std::mem::take(&mut self.after_write))
        {
            // A retired owner has nobody left to answer.
            failure.contain(|| {
                reader.settle(Err(ClipboardError::Gone));
            });
        }
        for answer in std::mem::take(&mut self.written) {
            failure.contain(|| {
                let _ = answer.resolve(Err(ClipboardError::Gone));
            });
        }
        failure.resume();
    }
}

impl Selections {
    /// The loop ended (at `Stop`, as a reply failed, or by a panic): the
    /// answers owed go out while the connection works, within
    /// [`CLOSE_TIMEOUT`]. The requests waiting on the owner thread are
    /// refused, since the owner is going, and so is every request read
    /// meanwhile that would wait, and text that would start a transfer the
    /// connection would not outlive. A mark covers them, and they are written
    /// as it comes back; a last mark shows the server carried them out
    /// before the connection closes. A server that does not read the marks
    /// back in time is left, the answers dropped reported. The close is a
    /// step of its own, whatever the last step found of the server: a reply
    /// a handler needs meanwhile is waited for, and every wait ends at the
    /// same deadline. The reports come last, each contained, so one that
    /// fails costs no answer and no mark.
    pub(super) fn close(&mut self) -> Result<(), ReplyOrIdError> {
        let deadline = Instant::now() + CLOSE_TIMEOUT;
        let stream = self.connection.stream();
        stream.end_by(deadline);
        stream.begin_step();
        let delivered = self.deliver_owed(deadline);
        self.report();
        delivered
    }

    /// The close's answers, under marks read back by `deadline`.
    pub(super) fn deliver_owed(&mut self, deadline: Instant) -> Result<(), ReplyOrIdError> {
        self.phase = Phase::Closing;
        // Answers a panic left behind a mark that already came back are
        // owed first, under the next mark.
        if !self.pending.in_flight {
            let marked = std::mem::take(&mut self.pending.marked);
            let unmarked = std::mem::replace(&mut self.pending.unmarked, marked);
            self.pending.unmarked.extend(unmarked);
        }
        self.refuse_asks(|_| true);
        while self.pending.in_flight || !self.pending.unmarked.is_empty() {
            self.mark_decided()?;
            if !self.read_marks(deadline)? {
                self.diagnostics
                    .push(Diagnostic::Dropped(self.pending.len()));
                // The answers already written go out if the socket takes
                // them at once.
                self.connection.flush()?;
                return Ok(());
            }
        }
        // Nothing is owed: the answers written go out, and while time is
        // left a last mark shows the server carried them out.
        self.connection.flush()?;
        if Instant::now() < deadline {
            self.send_mark()?;
            self.read_marks(deadline)?;
        }
        Ok(())
    }

    /// The thread ends: abandon the reads still waiting on either
    /// selection, each drop contained, the first failure going on after
    /// both.
    pub(super) fn abandon(&mut self) {
        let mut failure = FirstPanic::new();
        failure.contain(|| self.clipboard.abandon());
        failure.contain(|| self.primary.abandon());
        // A clear still waiting answers `Gone` as it drops.
        failure.contain(|| drop(std::mem::take(&mut self.clears)));
        failure.resume();
    }
}
