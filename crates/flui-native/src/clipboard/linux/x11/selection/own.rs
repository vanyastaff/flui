//! Owning a selection: what the application holds it with, how a write or
//! an offer takes it, and what ends the ownership.
//!
//! - **Taking.** A write takes a timestamp from the server first (a
//!   zero-length append to one of the window's own properties, whose
//!   `PropertyNotify` carries the time), then sets the window as the
//!   selection's owner at that time and checks that it took. The selection
//!   is held until another client takes it (`SelectionClear`).
//! - **The primary selection is lazy.** The application offers it with a
//!   closure the owner thread alone may call, so the thread holds only the
//!   offer's [`Generation`].
//! - **Clearing an expiring entry.** A clear waits for the write asked
//!   before it, then gives the clipboard up at the time the window took it,
//!   if the clipboard still holds the entry it names (ADR-0363): the server
//!   ignores the release once another client took the selection later, so
//!   no copy made since is lost.

use std::cell::OnceCell;
use std::sync::Arc;

use flui_foundation::panic::FirstPanic;
use flui_platform::{ClipboardEntryId, ClipboardError, ClipboardWrite, ClipboardWritten};
use x11rb::NONE;
use x11rb::connection::Connection as _;
use x11rb::errors::ReplyOrIdError;
use x11rb::protocol::xproto::{self, AtomEnum, ConnectionExt as _, PropMode, SelectionClearEvent};
use x11rb::wrapper::ConnectionExt as _;

use super::super::command::{Generation, Name};
use super::super::connection::{Replied, reply_within};
use super::report::Diagnostic;
use super::{Phase, Selection, Selections};
use crate::clipboard::text::TextForm;
use crate::host::{ExpiredClear, ExpiredEntry};

/// What the application owns a selection with.
pub(super) enum Content {
    /// The clipboard's text.
    Text(Encodings),
    /// The primary selection's offer, whose text the owner thread answers.
    Offered(Generation),
}

/// Text for every transfer to share: each encodes its own form a chunk at a
/// time, so no form of it is ever held whole besides the text.
pub(super) struct Encodings {
    pub(super) text: Arc<str>,
    /// Whether the write was concealed: the hint is offered too.
    pub(super) concealed: bool,
    /// The entry an expiring write makes, which a conditional clear names.
    pub(super) entry: Option<ClipboardEntryId>,
    /// The text's length in ISO 8859-1, counted once: each request for the
    /// form would otherwise scan the whole text again.
    pub(super) latin1_len: OnceCell<usize>,
}

impl Encodings {
    pub(super) fn new(write: ClipboardWrite) -> Self {
        Self {
            concealed: write.is_concealed(),
            entry: write.entry(),
            text: Arc::<str>::from(write.into_text()),
            latin1_len: OnceCell::new(),
        }
    }

    /// How many bytes the text takes in `form`.
    pub(super) fn len_in(&self, form: TextForm) -> usize {
        match form {
            TextForm::Latin1 => *self.latin1_len.get_or_init(|| form.encoded_len(&self.text)),
            TextForm::PlainUtf8 | TextForm::Utf8String | TextForm::Plain => {
                form.encoded_len(&self.text)
            }
        }
    }
}

/// What the application owns a selection with, and since when.
pub(super) struct Owned {
    pub(super) content: Content,
    pub(super) time: xproto::Timestamp,
}

impl Owned {
    /// The clipboard's text and its length in `form`; `None` for an offer,
    /// whose text the owner thread answers.
    pub(super) fn text_in(&self, form: TextForm) -> Option<(Arc<str>, usize)> {
        match &self.content {
            Content::Text(encodings) => Some((Arc::clone(&encodings.text), encodings.len_in(form))),
            Content::Offered(_) => None,
        }
    }
}

impl Selection {
    /// The offer the application owns the selection with, if any.
    pub(super) fn offered(&self) -> Option<Generation> {
        match self.owned {
            Some(Owned {
                content: Content::Offered(offer),
                ..
            }) => Some(offer),
            _ => None,
        }
    }

    /// The pending write owned the selection or lost it: answer every write
    /// waiting for it. A delivery that panics leaves the others answered,
    /// and the first failure goes on.
    fn answer_writes(&mut self, written: ClipboardWritten) {
        let mut failure = FirstPanic::new();
        for answer in std::mem::take(&mut self.written) {
            // A retired owner has nobody left to answer.
            failure.contain(|| answer.resolve(written));
        }
        failure.resume();
    }
}

impl Selections {
    /// Own selection `name` with `content` once the server's time arrives.
    pub(super) fn claim(&mut self, name: Name, content: Content) -> Result<(), ReplyOrIdError> {
        let (connection, window, _, selection) = self.split(name);
        selection.pending = Some(content);
        selection.clocks += 1;
        // The server stamps the property's change with its time.
        connection.change_property8(
            PropMode::APPEND,
            window,
            selection.clock,
            AtomEnum::INTEGER,
            &[],
        )?;
        Ok(())
    }

    /// The server's time arrived: own selection `name` with what waits.
    pub(super) fn own(
        &mut self,
        name: Name,
        time: xproto::Timestamp,
    ) -> Result<(), ReplyOrIdError> {
        let selection = self.split(name).3;
        // A stamp of a write a newer one replaced: the newer write takes the
        // stamp of its own append, which follows.
        selection.clocks = selection.clocks.saturating_sub(1);
        if selection.clocks > 0 {
            return Ok(());
        }
        let Some(content) = selection.pending.take() else {
            return Ok(());
        };
        let atom = selection.atom;
        // A clipboard that is ending takes no selection: its connection
        // closes a moment later, and the selection with it. As its text goes
        // to the clipboard manager it still takes the clipboard, for the
        // copy made last.
        let ending = match self.phase {
            Phase::Serving => false,
            Phase::HandingOver(_) => name != Name::Clipboard,
            Phase::Closing => true,
        };
        let written = if ending {
            Err(ClipboardError::Gone)
        } else {
            self.connection
                .set_selection_owner(self.window, atom, time)?;
            let cookie = self.connection.get_selection_owner(atom)?;
            let replied = reply_within(&self.connection, cookie)?;
            if matches!(replied, Replied::Late | Replied::Stopping) {
                // Whether it took is unknown: it is given back at the same
                // time, which the server carries out in order.
                self.connection.set_selection_owner(NONE, atom, time)?;
            }
            match replied {
                Replied::Reply(reply) if reply.owner == self.window => Ok(()),
                Replied::Reply(_) => {
                    // A client took it at a later time than ours.
                    self.diagnostics.push(Diagnostic::TakenBeforeOwned);
                    Err(ClipboardError::Unavailable)
                }
                Replied::Late => {
                    self.diagnostics.push(Diagnostic::ServerLate);
                    Err(ClipboardError::Timeout)
                }
                Replied::Stopping => Err(ClipboardError::Gone),
            }
        };
        let selection = self.split(name).3;
        if written.is_ok() {
            selection.owned = Some(Owned { content, time });
        } else {
            selection.owned = None;
            if let Content::Offered(offer) = content {
                self.notice.lose(offer);
            }
        }
        // The reads that waited for the write.
        let (connection, window, _, selection) = self.split(name);
        selection.readers.append(&mut selection.after_write);
        let served = selection.serve(connection, window);
        self.settle_asks();
        // The writes' answers go last: a delivery that panics leaves the
        // reads above served and the connection's state settled.
        self.split(name).3.answer_writes(written);
        served?;
        // The clears asked after the write are checked against what it left.
        if name == Name::Clipboard {
            self.serve_clears()?;
        }
        Ok(())
    }

    /// The owner thread withdrew `offer`: let go of the primary selection
    /// if `offer` holds it, or never take it if `offer` waits to.
    pub(super) fn withdraw(&mut self, offer: Generation) -> Result<(), ReplyOrIdError> {
        let (connection, window, _, primary) = self.split(Name::Primary);
        if matches!(primary.pending, Some(Content::Offered(pending)) if pending == offer) {
            primary.pending = None;
        }
        // An older offer the withdrawn one replaced is no longer the
        // application's either, even when its replacement never owned.
        if primary.offered().is_some_and(|owned| owned <= offer)
            && let Some(owned) = primary.owned.take()
        {
            connection.set_selection_owner(NONE, primary.atom, owned.time)?;
        }
        if primary.pending.is_none() {
            // The reads that waited for the withdrawn offer.
            primary.readers.append(&mut primary.after_write);
            primary.serve(connection, window)?;
        }
        self.settle_asks();
        Ok(())
    }

    /// Another client took a selection the window owned, unless the window
    /// owns it again: a clear queued behind the write that took it back is
    /// stale.
    pub(super) fn cleared(&mut self, event: &SelectionClearEvent) -> Result<(), ReplyOrIdError> {
        if event.owner != self.window {
            return Ok(());
        }
        let Some(name) = self.named(event.selection) else {
            return Ok(());
        };
        // The server took it away, as far as anyone can tell.
        if !matches!(self.still_owned(name)?, Replied::Reply(true)) {
            self.lost(name);
        }
        Ok(())
    }

    /// Whether the window owns selection `name` as far as the server says,
    /// or owns nothing to lose; a server that did not say in time is
    /// reported.
    pub(super) fn still_owned(&mut self, name: Name) -> Result<Replied<bool>, ReplyOrIdError> {
        let (connection, window, _, selection) = self.split(name);
        if selection.owned.is_none() {
            return Ok(Replied::Reply(true));
        }
        let cookie = connection.get_selection_owner(selection.atom)?;
        Ok(match reply_within(connection, cookie)? {
            Replied::Reply(reply) => Replied::Reply(reply.owner == window),
            Replied::Late => {
                self.diagnostics.push(Diagnostic::ServerLate);
                Replied::Late
            }
            Replied::Stopping => Replied::Stopping,
        })
    }

    /// Another client took selection `name`: the ownership ends, and an
    /// offer that held it is lost.
    pub(super) fn lost(&mut self, name: Name) {
        if let Some(Owned {
            content: Content::Offered(offer),
            ..
        }) = self.split(name).3.owned.take()
        {
            self.notice.lose(offer);
        }
        self.settle_asks();
    }

    /// Let go of the clipboard if it still holds the expiring entry `entry`
    /// names. The window gives up the selection at the time it took it:
    /// the server ignores a `SetSelectionOwner` at a time earlier than the
    /// selection's last change, so a client that took the clipboard since,
    /// even one whose `SelectionClear` has not reached the thread, keeps it.
    /// The check and the release are one step of the server.
    pub(super) fn clear_expired(
        &mut self,
        entry: ExpiredEntry,
    ) -> Result<ExpiredClear, ReplyOrIdError> {
        let held = match &self.clipboard.owned {
            Some(Owned {
                content: Content::Text(encodings),
                time,
            }) => encodings.entry.map(|held| (held, *time)),
            _ => None,
        };
        let Some((_, time)) = held.filter(|(held, _)| entry.names(*held)) else {
            return Ok(ExpiredClear::NotHeld);
        };
        let owned = self.still_owned(Name::Clipboard)?;
        if matches!(owned, Replied::Reply(false)) {
            self.lost(Name::Clipboard);
            return Ok(ExpiredClear::NotHeld);
        }
        // The release is safe either way, being ignored once another client
        // took the clipboard later; unconfirmed, it is not reported done.
        let (connection, _, _, clipboard) = self.split(Name::Clipboard);
        clipboard.owned = None;
        connection.set_selection_owner(NONE, clipboard.atom, time)?;
        connection.flush()?;
        Ok(match owned {
            Replied::Reply(_) => ExpiredClear::Cleared,
            Replied::Late => ExpiredClear::Failed(ClipboardError::Timeout),
            Replied::Stopping => ExpiredClear::Failed(ClipboardError::Gone),
        })
    }

    /// The clipboard write a clear waited for owned or failed: serve the
    /// clears asked meanwhile, in order.
    fn serve_clears(&mut self) -> Result<(), ReplyOrIdError> {
        for (entry, answer) in std::mem::take(&mut self.clears) {
            let cleared = self.clear_expired(entry)?;
            answer.settle(cleared);
        }
        Ok(())
    }
}
