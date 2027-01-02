//! Reading a selection.
//!
//! While the application owns the clipboard a read answers what it wrote at
//! once; a read sent after a write waits for the write to own it. Otherwise
//! the thread takes a server timestamp, as a write does, and asks the owner
//! to convert the selection at that time into one of its window's
//! properties, one [`Step`] after another until one is answered: which targets
//! the owner has, then the first format of the read's among them, text as the
//! first of [`READ_ORDER`] there (each in turn where the owner does not say).
//! An owner that answers whatever it is asked with the one thing it has, as
//! `xclip` holding a picture does, is so never asked for text. It reads the
//! property, deleting it, which for `INCR` asks for the next chunk. An answer
//! counts only if it names the read's time, target and property, and a read
//! that times out retires its property, so an owner that answers late never
//! answers a later read.
//!
//! Reads that arrive meanwhile and want the same join the one under way; one
//! that wants something else waits for its end, in the order they came. A
//! read gets [`TRANSFER_TIMEOUT`] from when the thread asks for it, and one
//! that passes it ends those waiting behind it too, since the owner that kept
//! it silent would keep each of them as long; behind one that answers late
//! but in time each has its own. It takes at most [`MAX_TEXT`] bytes of text, and of any
//! other format what its ask allows. The primary selection is read so too
//! when the application's offer is not the selection; while it is, the owner
//! thread asks its closure itself and sends no read.

use std::collections::VecDeque;
use std::sync::Arc;

use flui_foundation::panic::FirstPanic;
use flui_platform::transfer::{Mime, TransferLimits, TransferPayload};
use flui_platform::{ClipboardError, ClipboardFormat};
use web_time::Instant;
use x11rb::errors::ReplyOrIdError;
use x11rb::protocol::xproto::{
    self, AtomEnum, ConnectionExt as _, GetPropertyReply, PropMode, SelectionNotifyEvent,
};
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{CURRENT_TIME, NONE};

use super::super::command::{Found, Reader, SelectionReply, Want};
use super::super::connection::{Connection, ReplyOutcome, reply_within};
use super::Selection;
use super::atoms::{Atoms, MAX_NAME, Names};
use super::own::Content;
use crate::clipboard::linux::rich::{HTML, read_owned_payload};
use crate::clipboard::text::{TextForm, decode_html};
use crate::host::{MAX_TEXT, TRANSFER_TIMEOUT, admit_payload_bytes, admit_text, owned_text};

/// How many properties a read is converted into in turn.
pub(super) const DESTINATIONS: usize = 4;

/// The forms a read asks for, in order: UTF-8 under X11's name first, which
/// every toolkit answers, then its MIME names, then ISO 8859-1.
const READ_ORDER: [TextForm; 4] = [
    TextForm::Utf8String,
    TextForm::PlainUtf8,
    TextForm::Plain,
    TextForm::Latin1,
];

/// The most bytes of an owner's list of targets a read looks at: a thousand
/// of them, where a toolkit lists some twenty.
const MAX_TARGETS: usize = 4096;

/// The read under way: what is asked for now and what came so far.
pub(super) struct Reading {
    want: Want,
    /// The conversions left to ask for, the one under way first.
    steps: VecDeque<Step>,
    /// The server's time the read asks at; `None` until it arrives.
    pub(super) time: Option<xproto::Timestamp>,
    /// The bytes of an `INCR` read, once the owner announced one.
    incremental: Option<Vec<u8>>,
    pub(super) deadline: Instant,
}

impl Reading {
    /// The limit the read is held to.
    fn limits(&self) -> TransferLimits {
        match &self.want {
            Want::Text => TransferLimits::default().with_max_bytes(MAX_TEXT as u64),
            Want::Formats(ask) => ask.limits(),
        }
    }

    /// The most bytes read of `takes`.
    fn limit(&self, takes: &Takes) -> usize {
        match takes {
            Takes::Targets => MAX_TARGETS,
            Takes::Text(_) => self.allowed().min(MAX_TEXT),
            Takes::Html | Takes::Media(_) => self.allowed(),
        }
    }

    fn allowed(&self) -> usize {
        usize::try_from(self.limits().max_bytes).unwrap_or(usize::MAX)
    }
}

/// One conversion a read asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Step {
    target: xproto::Atom,
    takes: Takes,
}

/// What the answer to a conversion is read as.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Takes {
    /// The targets the owner converts to, which the steps after it are cut to.
    Targets,
    /// The selection's text in a form.
    Text(TextForm),
    /// Markup.
    Html,
    /// The bytes of a media type.
    Media(Mime),
}

impl Takes {
    /// The type an owner gives the property it answers `target` in.
    fn kind(&self, target: xproto::Atom) -> xproto::Atom {
        match self {
            Self::Targets => AtomEnum::ATOM.into(),
            Self::Text(_) | Self::Html | Self::Media(_) => target,
        }
    }

    /// What `bytes` say, all of them come.
    fn decode(self, bytes: Vec<u8>, limits: TransferLimits) -> Found {
        let payload = match self {
            Self::Targets => return Ok(None),
            Self::Text(form) => return Ok(form.answer(bytes)?.map(SelectionReply::Text)),
            Self::Html => TransferPayload::Html(decode_html(bytes)?),
            Self::Media(mime) => TransferPayload::Custom {
                mime,
                bytes: Arc::from(bytes),
            },
        };
        admit_payload_bytes(payload.byte_len(), limits)?;
        Ok(Some(SelectionReply::Payload(payload)))
    }
}

/// The names a read of `want` needs beside the thread's own: its formats'
/// types. One longer than an atom's name can be is on no X11 selection.
fn names_of(want: &Want) -> impl Iterator<Item = &str> {
    let formats = match want {
        Want::Text => &[],
        Want::Formats(ask) => ask.formats(),
    };
    formats
        .iter()
        .filter_map(|format| named(format).filter(|name| name.len() <= MAX_NAME))
}

/// The type `format` is on a selection as; `None` for text, which has several.
fn named(format: &ClipboardFormat) -> Option<&str> {
    match format {
        ClipboardFormat::Html => Some(HTML),
        ClipboardFormat::Media(mime) => Some(mime.as_str()),
        _ => None,
    }
}

/// The conversions a read of `want` asks for, `named` holding the atoms of
/// [`names_of`] it.
fn steps_of(want: &Want, atoms: &Atoms, named_atoms: Vec<xproto::Atom>) -> VecDeque<Step> {
    let text = READ_ORDER.map(|form| Step {
        target: atoms.form(form),
        takes: Takes::Text(form),
    });
    let mut steps = VecDeque::from([Step {
        target: atoms.targets,
        takes: Takes::Targets,
    }]);
    let Want::Formats(ask) = want else {
        steps.extend(text);
        return steps;
    };
    let mut named_atoms = named_atoms.into_iter();
    for format in ask.formats() {
        let takes = match format {
            ClipboardFormat::Text => {
                steps.extend(text.iter().cloned());
                continue;
            }
            ClipboardFormat::Html => Takes::Html,
            ClipboardFormat::Media(mime) => Takes::Media(mime.clone()),
            _ => continue,
        };
        if named(format).is_some_and(|name| name.len() > MAX_NAME) {
            continue;
        }
        let target = named_atoms
            .next()
            .expect("BUG: a name is asked for each format that has one");
        steps.push_back(Step { target, takes });
    }
    if steps.len() == 1 {
        // Nothing X11 has a name for was asked for: the owner's list would
        // change nothing, and an owner that answers no request need not be
        // waited for.
        steps.clear();
    }
    steps
}

impl Selection {
    /// Answer the waiting reads: with what the application wrote while it
    /// owns the clipboard, otherwise through the read under way or a new one
    /// for the reader that came first.
    pub(super) fn serve(
        &mut self,
        connection: &Connection,
        window: xproto::Window,
    ) -> Result<(), ReplyOrIdError> {
        if self.ownership.is_some() {
            if self.readers.is_empty() {
                return Ok(());
            }
            if self.reading.is_some() {
                self.retire_destination();
            }
            self.answer_owned();
            return Ok(());
        }
        if self.reading.is_none()
            && let Some(first) = self.readers.first()
        {
            let want = first.want();
            let names = Names::ask(connection, names_of(&want))?;
            std::mem::replace(&mut self.read_names, names).discard(connection);
            self.read_clocks += 1;
            self.reading = Some(Reading {
                want,
                steps: VecDeque::new(),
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

    /// Answer every waiting read with what the application owns the selection
    /// with. The owner thread reads its own offer itself: a read that reaches
    /// the thread found the offer gone, and the application holds no text.
    fn answer_owned(&mut self) {
        let readers = std::mem::take(&mut self.readers);
        let mut failure = FirstPanic::new();
        let content = self.ownership.as_ref().map(|owned| &owned.content);
        for reader in readers {
            // A read past its limit is told through `tracing`, which runs the
            // application's code: a panic there leaves the others answered.
            failure.contain(|| {
                let found = match (content, reader.want()) {
                    (Some(Content::Text(encodings)), Want::Text) => {
                        owned_text(&encodings.text).map(|text| text.map(SelectionReply::Text))
                    }
                    (Some(Content::Text(encodings)), Want::Formats(ask)) => {
                        read_owned_payload(&encodings.text, &encodings.extra, &ask)
                            .map(|payload| payload.map(SelectionReply::Payload))
                    }
                    (Some(Content::Offered(_)) | None, _) => Ok(None),
                };
                reader.settle(found);
            });
        }
        failure.resume();
    }

    /// The read's timestamp arrived, and with it the names of its formats:
    /// ask for the first conversion at it.
    pub(super) fn stamped(
        &mut self,
        connection: &Connection,
        window: xproto::Window,
        atoms: &Atoms,
        time: xproto::Timestamp,
    ) -> Result<(), ReplyOrIdError> {
        // A stamp of a read that timed out: the one under way takes the stamp
        // of its own append, which follows, and its names with it.
        self.read_clocks = self.read_clocks.saturating_sub(1);
        if self.read_clocks > 0 {
            return Ok(());
        }
        if let Some(reading) = &mut self.reading
            && reading.time.is_none()
        {
            reading.time = Some(time);
            let Some(named_atoms) = std::mem::take(&mut self.read_names).answered(connection)?
            else {
                self.retire_destination();
                self.answer_all(ClipboardError::Timeout);
                return Ok(());
            };
            reading.steps = steps_of(&reading.want, atoms, named_atoms);
            self.convert(connection, window)?;
        }
        Ok(())
    }

    /// Ask the owner for the read's first step left, at the read's time; with
    /// none left the selection holds nothing asked for.
    fn convert(
        &mut self,
        connection: &Connection,
        window: xproto::Window,
    ) -> Result<(), ReplyOrIdError> {
        let Some(Reading {
            steps,
            time: Some(time),
            ..
        }) = &self.reading
        else {
            return Ok(());
        };
        let Some(step) = steps.front() else {
            self.answer(Ok(None));
            return Ok(());
        };
        connection.convert_selection(window, self.atom, step.target, self.destination(), *time)?;
        Ok(())
    }

    /// The owner answered a conversion: read its property, or ask for the
    /// next step if it refused.
    pub(super) fn converted(
        &mut self,
        connection: &Connection,
        window: xproto::Window,
        atoms: &Atoms,
        event: &SelectionNotifyEvent,
    ) -> Result<(), ReplyOrIdError> {
        let destination = self.destination();
        let Some(reading) = &self.reading else {
            return Ok(());
        };
        let Some(step) = reading.steps.front() else {
            return Ok(());
        };
        // An answer to this read names its target, its time (an owner that
        // ignores the time sends the server's current one) and its property.
        // Once its transfer is announced the property is its chunks'.
        let ours = reading.incremental.is_none()
            && reading
                .time
                .is_some_and(|time| event.time == time || event.time == CURRENT_TIME)
            && event.target == step.target
            && (event.property == NONE || event.property == destination);
        if !ours {
            return Ok(());
        }
        if event.property == NONE {
            return self.next_step(connection, window);
        }
        let (kind, limit) = (step.takes.kind(step.target), reading.limit(&step.takes));
        let Some(reply) = self.take_property(connection, window, limit)? else {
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
            if announced > limit {
                // Deleting the property asked for the first chunk: it lands
                // where no read looks.
                self.move_destination();
                return self.past_limit(connection, window, announced);
            }
            // Deleting the property asked for the first chunk. Past the most
            // text there is, the room grows as the chunks come.
            if let Some(reading) = &mut self.reading {
                reading.incremental = Some(Vec::with_capacity(announced.min(MAX_TEXT)));
            }
            return Ok(());
        }
        let Some(reading) = &mut self.reading else {
            return Ok(());
        };
        let Some(Step { takes, .. }) = reading.steps.front() else {
            return Ok(());
        };
        if *takes == Takes::Targets {
            if reply.type_ == kind
                && reply.bytes_after == 0
                && let Some(offered) = reply.value32()
            {
                let offered: Vec<xproto::Atom> = offered.collect();
                reading
                    .steps
                    .retain(|step| step.takes == Takes::Targets || offered.contains(&step.target));
            }
            return self.next_step(connection, window);
        }
        if !holds(&reply, kind) {
            // The owner answered, but not with what was asked for: bytes of
            // another type or width are not that, whatever they decode to.
            return self.next_step(connection, window);
        }
        // The request rounds the limit up to whole 32-bit units: a value a
        // few bytes past it comes with nothing after it.
        let len = whole_len(&reply);
        if len > limit {
            return self.past_limit(connection, window, len);
        }
        self.finish(reply.value);
        Ok(())
    }

    /// The owner did not give what the step under way asks for (it refused,
    /// or answered with something else): ask for the next, or answer that the
    /// selection holds none of it once each was asked.
    fn next_step(
        &mut self,
        connection: &Connection,
        window: xproto::Window,
    ) -> Result<(), ReplyOrIdError> {
        let Some(reading) = &mut self.reading else {
            return Ok(());
        };
        reading.steps.pop_front();
        reading.incremental = None;
        self.convert(connection, window)
    }

    /// The step under way holds at least `len` bytes, more than it may: the
    /// read is refused. A list of targets that long is only not looked at.
    fn past_limit(
        &mut self,
        connection: &Connection,
        window: xproto::Window,
        len: usize,
    ) -> Result<(), ReplyOrIdError> {
        let Some(reading) = &self.reading else {
            return Ok(());
        };
        if matches!(
            reading.steps.front().map(|step| &step.takes),
            Some(Takes::Targets) | None
        ) {
            return self.next_step(connection, window);
        }
        let admitted = match &reading.want {
            Want::Text => admit_text(len),
            Want::Formats(ask) => admit_payload_bytes(len as u64, ask.limits()),
        };
        self.answer(Err(admitted.err().unwrap_or(ClipboardError::TooLarge)));
        Ok(())
    }

    /// Every byte of the step under way came: answer with what they say.
    fn finish(&mut self, bytes: Vec<u8>) {
        let Some(reading) = &mut self.reading else {
            return;
        };
        let Some(Step { takes, .. }) = reading.steps.pop_front() else {
            return;
        };
        let found = takes.decode(bytes, reading.limits());
        self.answer(found);
    }

    /// The owner wrote an `INCR` chunk: read at most what the read has left
    /// of its limit, the first chunk kept as it came.
    pub(super) fn read_chunk(
        &mut self,
        connection: &Connection,
        window: xproto::Window,
    ) -> Result<(), ReplyOrIdError> {
        let Some(reading) = &self.reading else {
            return Ok(());
        };
        let (Some(received), Some(step)) = (
            reading.incremental.as_ref().map(Vec::len),
            reading.steps.front(),
        ) else {
            return Ok(());
        };
        let (kind, limit) = (step.takes.kind(step.target), reading.limit(&step.takes));
        let targets = step.takes == Takes::Targets;
        let Some(reply) = self.take_property(connection, window, limit.saturating_sub(received))?
        else {
            return Ok(());
        };
        if !reply.value.is_empty() && !holds(&reply, kind) {
            // A chunk that is not what was asked for: the owner's transfer
            // goes on where no read looks, and the next step is asked.
            self.move_destination();
            return self.next_step(connection, window);
        }
        // A chunk past what the read has left reads as empty with bytes after
        // it, which is not the end of the transfer.
        let len = received.saturating_add(whole_len(&reply));
        if len > limit {
            // The owner's transfer goes on: its chunks land where no read looks.
            self.move_destination();
            return self.past_limit(connection, window, len);
        }
        let Some(bytes) = self
            .reading
            .as_mut()
            .and_then(|reading| reading.incremental.as_mut())
        else {
            return Ok(());
        };
        if reply.value.is_empty() {
            let bytes = std::mem::take(bytes);
            if targets {
                // A list of targets comes whole: one that does not says nothing.
                return self.next_step(connection, window);
            }
            self.finish(bytes);
        } else if bytes.capacity() == 0 {
            // Nothing announced: the first chunk is kept as it came.
            *bytes = reply.value;
        } else {
            append(bytes, &reply.value, limit);
        }
        Ok(())
    }

    /// Read and delete the window's destination property, at most `limit`
    /// bytes of it, rounded up to whole 32-bit units; a longer value says
    /// so in `bytes_after`. A server that does not answer in time ends every
    /// read waiting with [`ClipboardError::Timeout`], a thread that stops
    /// with [`ClipboardError::Gone`]: `None`.
    fn take_property(
        &mut self,
        connection: &Connection,
        window: xproto::Window,
        limit: usize,
    ) -> Result<Option<GetPropertyReply>, ReplyOrIdError> {
        // The server counts the bytes in 32 bits, and one that reads none of a
        // property leaves it there, never asking for the next chunk. What the
        // request leaves out is `bytes_after`.
        let longs = u32::try_from(limit.div_ceil(4))
            .unwrap_or(u32::MAX)
            .clamp(1, u32::MAX / 4);
        let cookie =
            connection.get_property(true, window, self.destination(), AtomEnum::ANY, 0, longs)?;
        let failed = match reply_within(connection, cookie)? {
            ReplyOutcome::Reply(reply) => return Ok(Some(reply)),
            ReplyOutcome::Late => ClipboardError::Timeout,
            ReplyOutcome::Stopping => ClipboardError::Gone,
        };
        // Its answer, should it come, lands where no read looks.
        self.retire_destination();
        self.answer_all(failed);
        Ok(None)
    }

    /// End the read under way, answering every reader that wants the same
    /// with `found`, one shared copy of its text. A delivery that panics (the
    /// owner's wake hook) leaves the others answered, and the first failure
    /// goes on.
    fn answer(&mut self, found: Found) {
        let Some(reading) = self.reading.take() else {
            return;
        };
        let (answered, waiting): (Vec<Reader>, Vec<Reader>) = std::mem::take(&mut self.readers)
            .into_iter()
            .partition(|reader| reader.want() == reading.want);
        self.readers = waiting;
        settle_each(answered, &found);
    }

    /// Answer every reader waiting, whatever it wants, with `error`.
    fn answer_all(&mut self, error: ClipboardError) {
        settle_each(std::mem::take(&mut self.readers), &Err(error));
    }

    /// The property reads are converted into now.
    pub(super) fn destination(&self) -> xproto::Atom {
        self.destinations[self.destination]
    }

    /// Convert into another property from now on: what the owner still writes
    /// to this one lands where no read looks.
    fn move_destination(&mut self) {
        self.destination = (self.destination + 1) % DESTINATIONS;
    }

    /// Leave the read under way unanswered by the owner: the next read is
    /// converted into another property, so an answer to this one written
    /// late lands where no read looks.
    fn retire_destination(&mut self) {
        self.reading = None;
        self.move_destination();
    }

    /// End the read under way, and those waiting behind it, if it waited past
    /// `now`: `true` when it did, which the thread reports once the step is
    /// committed.
    pub(super) fn expire(&mut self, now: Instant) -> bool {
        let expired = self
            .reading
            .as_ref()
            .is_some_and(|reading| reading.deadline <= now);
        if expired {
            self.retire_destination();
            self.answer_all(ClipboardError::Timeout);
        }
        expired
    }
}

/// Answer each of `readers` with `found`, every delivery contained, the first
/// failure going on after the last.
fn settle_each(readers: Vec<Reader>, found: &Found) {
    let mut failure = FirstPanic::new();
    for reader in readers {
        failure.contain(|| reader.settle(found.clone()));
    }
    failure.resume();
}

/// Whether `reply` holds bytes of type `kind`, as an owner writes its answer
/// to a conversion (ICCCM §2.6.2). A property of another type or width (a
/// list of atoms, an image where text was asked for) is not an answer, though
/// its bytes would decode as some.
fn holds(reply: &GetPropertyReply, kind: xproto::Atom) -> bool {
    reply.format == 8 && reply.type_ == kind
}

/// How many bytes the property `reply` reads holds, those past the request
/// included.
fn whole_len(reply: &GetPropertyReply) -> usize {
    let after = usize::try_from(reply.bytes_after).unwrap_or(usize::MAX);
    reply.value.len().saturating_add(after)
}

/// Append `chunk` to an `INCR` read's `bytes`, which stay within `limit`
/// with it: past the room taken, the buffer grows exactly, at most doubling
/// and never past the limit, so a read holds less than twice `limit` even
/// while it grows.
pub(super) fn append(bytes: &mut Vec<u8>, chunk: &[u8], limit: usize) {
    let needed = bytes.len() + chunk.len();
    if needed > bytes.capacity() {
        let grown = bytes
            .capacity()
            .saturating_mul(2)
            .clamp(needed, limit.max(needed));
        bytes.reserve_exact(grown - bytes.len());
    }
    bytes.extend_from_slice(chunk);
}
