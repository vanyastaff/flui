//! Reading a selection.
//!
//! While the application owns the clipboard a read answers its text at
//! once; a read sent after a write waits for the write to own it. Otherwise
//! the thread takes a server timestamp, as a write does, and asks the owner
//! to convert the selection at that time into one of its window's
//! properties, in each of [`READ_ORDER`] until one is answered. It reads the
//! property, deleting it, which for `INCR` asks for the next chunk. An
//! answer counts only if it names the read's time, form and property, and a
//! read that times out retires its property, so an owner that answers late
//! never answers a later read. Reads that arrive meanwhile join the one
//! under way. A read gets [`TRANSFER_TIMEOUT`] in all and at most
//! [`MAX_TEXT`] bytes. The primary selection is read so too when the
//! application's offer is not the selection; while it is, the owner thread
//! asks its closure itself and sends no read.

use flui_foundation::panic::FirstPanic;
use flui_platform::{ClipboardError, ClipboardRead};
use web_time::Instant;
use x11rb::errors::ReplyOrIdError;
use x11rb::protocol::xproto::{
    self, AtomEnum, ConnectionExt as _, GetPropertyReply, PropMode, SelectionNotifyEvent,
};
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{CURRENT_TIME, NONE};

use super::super::connection::{Connection, Replied, reply_within};
use super::Selection;
use super::atoms::Atoms;
use super::own::Content;
use crate::clipboard::text::TextForm;
use crate::host::{MAX_TEXT, TRANSFER_TIMEOUT, admit_text, owned_text};

/// How many properties a read is converted into in turn.
pub(super) const DESTINATIONS: usize = 4;

/// The forms a read asks for, in order: UTF-8 under X11's name first, which
/// every toolkit answers, then the MIME name, then ISO 8859-1.
const READ_ORDER: [TextForm; 3] = [TextForm::Utf8String, TextForm::PlainUtf8, TextForm::Latin1];

/// The read under way: the form asked for and what came so far.
pub(super) struct Reading {
    pub(super) form: TextForm,
    /// The server's time the read asks at; `None` until it arrives.
    pub(super) time: Option<xproto::Timestamp>,
    /// The bytes of an `INCR` read, once the owner announced one.
    pub(super) incremental: Option<Vec<u8>>,
    pub(super) deadline: Instant,
}

impl Selection {
    /// Answer the waiting reads: with the application's text while it owns
    /// the clipboard, otherwise through the read under way or a new one.
    pub(super) fn serve(
        &mut self,
        connection: &Connection,
        window: xproto::Window,
    ) -> Result<(), ReplyOrIdError> {
        if self.readers.is_empty() {
            return Ok(());
        }
        if let Some(owned) = &self.owned {
            // The owner thread reads its own offer itself: a read that
            // reaches the thread found the offer gone, and the application
            // holds no text.
            let text = match &owned.content {
                Content::Text(encodings) => owned_text(&encodings.text),
                Content::Offered(_) => Ok(None),
            };
            if self.reading.is_some() {
                self.retire_destination();
            }
            self.answer(text);
            return Ok(());
        }
        if self.reading.is_none() {
            self.reading = Some(Reading {
                form: READ_ORDER[0],
                time: None,
                incremental: None,
                deadline: Instant::now() + TRANSFER_TIMEOUT,
            });
            // The server stamps the property's change with its time.
            connection.change_property8(
                PropMode::APPEND,
                window,
                self.read_clock,
                AtomEnum::INTEGER,
                &[],
            )?;
        }
        Ok(())
    }

    /// The read's timestamp arrived: ask for the conversion at it.
    pub(super) fn stamped(
        &mut self,
        connection: &Connection,
        window: xproto::Window,
        atoms: &Atoms,
        time: xproto::Timestamp,
    ) -> Result<(), ReplyOrIdError> {
        if let Some(reading) = &mut self.reading
            && reading.time.is_none()
        {
            reading.time = Some(time);
            self.convert(connection, window, atoms)?;
        }
        Ok(())
    }

    /// Ask the owner for the selection as the read's form, at the read's
    /// time.
    pub(super) fn convert(
        &self,
        connection: &Connection,
        window: xproto::Window,
        atoms: &Atoms,
    ) -> Result<(), ReplyOrIdError> {
        let Some(Reading {
            form,
            time: Some(time),
            ..
        }) = self.reading
        else {
            return Ok(());
        };
        connection.convert_selection(
            window,
            self.atom,
            atoms.form(form),
            self.destination(),
            time,
        )?;
        Ok(())
    }

    /// The owner answered a conversion: read its property, or ask for the
    /// next form if it refused.
    pub(super) fn converted(
        &mut self,
        connection: &Connection,
        window: xproto::Window,
        atoms: &Atoms,
        event: &SelectionNotifyEvent,
    ) -> Result<(), ReplyOrIdError> {
        let destination = self.destination();
        let Some(reading) = &mut self.reading else {
            return Ok(());
        };
        // An answer to this read names its form, its time (an owner that
        // ignores the time sends the server's current one) and its property.
        let ours = reading
            .time
            .is_some_and(|time| event.time == time || event.time == CURRENT_TIME)
            && event.target == atoms.form(reading.form)
            && (event.property == NONE || event.property == destination);
        if !ours {
            return Ok(());
        }
        if event.property == NONE {
            return self.ask_next_form(connection, window, atoms);
        }
        let form = reading.form;
        let Some(reply) = self.take_property(connection, window, MAX_TEXT)? else {
            return Ok(());
        };
        if reply.type_ == atoms.incr {
            // The owner says how much is coming, at least: room for that is
            // taken once, so honest chunks land without growing the buffer.
            let announced = reply
                .value32()
                .and_then(|mut value| value.next())
                .and_then(|size| usize::try_from(size).ok())
                .unwrap_or(0);
            // The header is let go before the room is taken: an owner may pad
            // it to the read's limit.
            drop(reply);
            if let Err(refused) = admit_text(announced) {
                // Deleting the property asked for the first chunk: it lands
                // where no read looks.
                self.retire_destination();
                self.answer(Err(refused));
                return Ok(());
            }
            // Deleting the property asked for the first chunk.
            if let Some(reading) = &mut self.reading {
                reading.incremental = Some(Vec::with_capacity(announced));
            }
            return Ok(());
        }
        if !is_form(&reply, atoms.form(form)) {
            // The owner answered, but not with the text asked for: bytes of
            // another type or width are not that text, whatever they decode
            // to.
            return self.ask_next_form(connection, window, atoms);
        }
        let text = if reply.bytes_after == 0 {
            form.answer(reply.value)
        } else {
            Err(ClipboardError::TooLarge)
        };
        self.answer(text);
        Ok(())
    }

    /// The owner did not give the form asked for (it refused, or answered
    /// with something else): ask for the next of [`READ_ORDER`], or answer
    /// that the selection holds no text once each was asked.
    fn ask_next_form(
        &mut self,
        connection: &Connection,
        window: xproto::Window,
        atoms: &Atoms,
    ) -> Result<(), ReplyOrIdError> {
        let Some(reading) = &mut self.reading else {
            return Ok(());
        };
        let next = READ_ORDER
            .iter()
            .skip_while(|form| **form != reading.form)
            .nth(1);
        let Some(&form) = next else {
            self.answer(Ok(None));
            return Ok(());
        };
        reading.form = form;
        reading.incremental = None;
        self.convert(connection, window, atoms)
    }

    /// The owner wrote an `INCR` chunk: read at most what the read has left
    /// of [`MAX_TEXT`], the first chunk kept as it came.
    pub(super) fn read_chunk(
        &mut self,
        connection: &Connection,
        window: xproto::Window,
        atoms: &Atoms,
    ) -> Result<(), ReplyOrIdError> {
        let Some(received) = self
            .reading
            .as_ref()
            .and_then(|reading| reading.incremental.as_ref())
            .map(Vec::len)
        else {
            return Ok(());
        };
        let Some(reply) =
            self.take_property(connection, window, MAX_TEXT.saturating_sub(received))?
        else {
            return Ok(());
        };
        let Some(reading) = &mut self.reading else {
            return Ok(());
        };
        let Some(bytes) = &mut reading.incremental else {
            return Ok(());
        };
        if !reply.value.is_empty() && !is_form(&reply, atoms.form(reading.form)) {
            // A chunk that is not the text asked for: the owner's transfer
            // goes on where no read looks, and the next form is asked.
            self.destination = (self.destination + 1) % DESTINATIONS;
            return self.ask_next_form(connection, window, atoms);
        }
        // A chunk past what the read has left reads as empty with bytes after
        // it, which is not the end of the transfer.
        let admitted = admit_text(bytes.len() + reply.value.len());
        if admitted.is_err() || reply.bytes_after != 0 {
            // The owner's transfer goes on: its chunks land where no read looks.
            self.retire_destination();
            self.answer(Err(ClipboardError::TooLarge));
        } else if reply.value.is_empty() {
            let form = reading.form;
            let bytes = std::mem::take(bytes);
            self.answer(form.answer(bytes));
        } else if bytes.capacity() == 0 {
            // Nothing announced: the first chunk is kept as it came.
            *bytes = reply.value;
        } else {
            append(bytes, &reply.value);
        }
        Ok(())
    }

    /// Read and delete the window's destination property, at most `limit`
    /// bytes of it, rounded up to whole 32-bit units; a longer value says
    /// so in `bytes_after`. A server that does not answer in time ends the
    /// read with [`ClipboardError::Timeout`], a thread that stops with
    /// [`ClipboardError::Gone`]: `None`.
    fn take_property(
        &mut self,
        connection: &Connection,
        window: xproto::Window,
        limit: usize,
    ) -> Result<Option<GetPropertyReply>, ReplyOrIdError> {
        let longs = u32::try_from(limit.div_ceil(4)).expect("BUG: the text limit fits a request");
        let cookie =
            connection.get_property(true, window, self.destination(), AtomEnum::ANY, 0, longs)?;
        let failed = match reply_within(connection, cookie)? {
            Replied::Reply(reply) => return Ok(Some(reply)),
            Replied::Late => ClipboardError::Timeout,
            Replied::Stopping => ClipboardError::Gone,
        };
        // Its answer, should it come, lands where no read looks.
        self.retire_destination();
        self.answer(Err(failed));
        Ok(None)
    }

    /// End the read under way, answering every reader with `text`, one
    /// shared copy of it. A delivery that panics (the owner's wake hook)
    /// leaves the others answered, and the first failure goes on.
    pub(super) fn answer(&mut self, text: ClipboardRead) {
        self.reading = None;
        let mut failure = FirstPanic::new();
        for reader in std::mem::take(&mut self.readers) {
            failure.contain(|| reader.settle(text.clone()));
        }
        failure.resume();
    }

    /// The property reads are converted into now.
    pub(super) fn destination(&self) -> xproto::Atom {
        self.destinations[self.destination]
    }

    /// Leave the read under way unanswered by the owner: the next read is
    /// converted into another property, so an answer to this one written
    /// late lands where no read looks.
    fn retire_destination(&mut self) {
        self.reading = None;
        self.destination = (self.destination + 1) % DESTINATIONS;
    }

    /// End the read under way if it waited past `now`: `true` when it did,
    /// which the thread reports once the step is committed.
    pub(super) fn expire(&mut self, now: Instant) -> bool {
        let expired = self
            .reading
            .as_ref()
            .is_some_and(|reading| reading.deadline <= now);
        if expired {
            self.retire_destination();
            self.answer(Err(ClipboardError::Timeout));
        }
        expired
    }
}

/// Whether `reply` holds text in the form whose target is `form`: bytes,
/// typed as that form, as an owner writes its answer to a conversion (ICCCM
/// §2.6.2). A property of another type or width (a list of atoms, an image)
/// is not text in that form, though its bytes would decode as some.
fn is_form(reply: &GetPropertyReply, form: xproto::Atom) -> bool {
    reply.format == 8 && reply.type_ == form
}

/// Append `chunk` to an `INCR` read's `bytes`, which stay within
/// [`MAX_TEXT`] with it: past the room taken, the buffer grows exactly,
/// at most doubling and never past the limit, so a read holds less than
/// twice [`MAX_TEXT`] even while it grows.
pub(super) fn append(bytes: &mut Vec<u8>, chunk: &[u8]) {
    let needed = bytes.len() + chunk.len();
    if needed > bytes.capacity() {
        let grown = bytes
            .capacity()
            .saturating_mul(2)
            .clamp(needed, MAX_TEXT.max(needed));
        bytes.reserve_exact(grown - bytes.len());
    }
    bytes.extend_from_slice(chunk);
}
