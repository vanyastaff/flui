//! The clipboard thread: the `CLIPBOARD` and `PRIMARY` selections as ICCCM
//! §2 has an owner and a requestor exchange them.
//!
//! [`Selections`] is the thread's state over its connection and [`run`] its
//! body, which carries out the handle's commands and the server's events a
//! step at a time. Each part of the exchange is a module of its own:
//!
//! - `own`: what takes a selection, what it is held with, and what ends it;
//! - `read`: what another client owns, asked for and read;
//! - `request`: what another client's request asks for, one target or many;
//! - `answer`: another client's request, answered now or later;
//! - `marks`: an answer decided later, written only once every event before
//!   it is handled;
//! - `representation`: the bytes one target is answered with;
//! - `transfer`: what is longer than one request, and the windows that wait;
//! - `hand_over`: the copy left to the clipboard manager as the thread ends;
//! - `close`: what is still owed then;
//! - `report`: what the thread says through `tracing`.
//!
//! No wait for the server is unbounded (the [`connection`](super::connection)
//! module): a reply that is late counts its request as failed (an ownership
//! unconfirmed is given back, a read ends
//! [`ClipboardError::Timeout`], a requestor that cannot be checked is
//! refused, a selection the server may still carry out is followed by the
//! one its window needs), and a connection broken or lost ends the clipboard
//! for the rest of the process, its handles answering
//! [`ClipboardError::Gone`]. A batch of commands holding `Stop` waits on no
//! reply: what needed one answers as the thread's end does, with no report
//! of a late server.

mod answer;
mod atoms;
mod close;
mod hand_over;
mod marks;
mod own;
mod read;
mod report;
mod representation;
mod request;
mod transfer;

use std::os::fd::{AsFd as _, OwnedFd};
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use flui_foundation::panic::FirstPanic;
use flui_platform::{ClipboardError, ClipboardWritten, capability::Resolver};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use web_time::Instant;
use x11rb::connection::{Connection as _, RequestConnection as _};
use x11rb::errors::ReplyOrIdError;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    self, AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, Property, WindowClass,
};
use x11rb::{COPY_DEPTH_FROM_PARENT, COPY_FROM_PARENT, NONE};

use self::answer::Ask;
use self::atoms::{Atoms, Names, intern};
use self::close::CLOSE_TIMEOUT;
use self::hand_over::HandOver;
use self::marks::{Pending, SENT_EVENT};
use self::own::{Content, Encodings, Owned};
use self::read::{DESTINATIONS, Reading};
use self::report::{Diagnostic, contained, report};
use self::transfer::{Transfer, transfer_events};
use super::command::{Command, Name, Notice, OwedClear, Reader};
use super::connection::{Connection, Replied};
use crate::clipboard::linux::MAX_READERS;
use crate::host::{ExpiredEntry, MAX_CHUNK, TRANSFER_TIMEOUT};

/// The most events one step of the thread handles before it carries on with
/// its deadlines and marks: a client that floods it with requests delays
/// the answers decided before the flood by the events ahead of their mark,
/// never by the flood that follows.
const MAX_EVENTS_PER_STEP: usize = 64;

/// One selection: what the application owns it with, and the reads of it.
struct Selection {
    atom: xproto::Atom,
    /// The window's property a write appends to for a timestamp.
    clock: xproto::Atom,
    /// The window's property a read appends to for a timestamp, which tells
    /// its answers from a late answer to an earlier read.
    read_clock: xproto::Atom,
    /// The window's properties a read is converted into, one at a time: a
    /// read that timed out retires its property, so an owner that answers
    /// it late writes where no read looks.
    destinations: [xproto::Atom; DESTINATIONS],
    owned: Option<Owned>,
    /// A write waiting for its timestamp; a newer write replaces it.
    pending: Option<Content>,
    /// The names of the types the pending write carries beside its text.
    names: Names,
    /// The answers owed to the clipboard writes waiting for their timestamp:
    /// the pending one's, and those of the writes it replaced, which the
    /// selection then holds the application's newer text for.
    written: Vec<Resolver<ClipboardWritten>>,
    /// The writes' clock appends the server has not stamped yet: only the
    /// last one's time is the pending write's.
    clocks: usize,
    /// The reads waiting for the read under way, or for one to start.
    readers: Vec<Reader>,
    /// The reads sent after a pending write: they answer what the write
    /// leaves, so they join no read that began before it.
    after_write: Vec<Reader>,
    reading: Option<Reading>,
    /// The names of the formats the read under way asks for.
    read_names: Names,
    /// The reads' clock appends the server has not stamped yet: only the
    /// last one's time is the read's under way.
    read_clocks: usize,
    /// Which of [`Self::destinations`] the reads are converted into now.
    destination: usize,
}

impl Selection {
    /// Selection `atom`, whose properties on the window are named after
    /// `prefix`.
    fn try_new(
        connection: &Connection,
        atom: xproto::Atom,
        prefix: &str,
    ) -> Result<Self, ReplyOrIdError> {
        let names = ["CLOCK", "READ_CLOCK", "0", "1", "2", "3"]
            .map(|suffix| format!("FLUI_{prefix}_{suffix}"));
        let [clock, read_clock, first, second, third, fourth] =
            intern(connection, names.each_ref().map(String::as_bytes))?;
        Ok(Self {
            atom,
            clock,
            read_clock,
            destinations: [first, second, third, fourth],
            owned: None,
            pending: None,
            names: Names::default(),
            written: Vec::new(),
            clocks: 0,
            readers: Vec::new(),
            after_write: Vec::new(),
            reading: None,
            read_names: Names::default(),
            read_clocks: 0,
            destination: 0,
        })
    }
}

/// Whether the thread still serves, or ends: as it ends no request may wait
/// on an owner that is going, and no transfer starts that the connection
/// would not outlive ([`Selections::transfers_to`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Serving,
    /// The clipboard's text goes to the clipboard manager.
    HandingOver(HandOver),
    Closing,
}

/// The clipboard thread's state over its connection.
pub(super) struct Selections {
    connection: Connection,
    window: xproto::Window,
    atoms: Atoms,
    clipboard: Selection,
    primary: Selection,
    /// What the owner thread hears of the primary selection.
    notice: Arc<Notice>,
    /// The requests waiting on the owner thread for the primary
    /// selection's text.
    asks: Vec<Ask>,
    /// The decided answers, written as their mark comes back.
    pending: Pending,
    /// The conditional clears asked while a clipboard write waits for its
    /// timestamp: served once it owned or failed, in order.
    clears: Vec<(ExpiredEntry, OwedClear)>,
    transfers: Vec<Transfer>,
    chunk: usize,
    phase: Phase,
    /// The reports owed for this step's changes, made once they are
    /// committed ([`Self::report`]).
    diagnostics: Vec<Diagnostic>,
}

impl Selections {
    /// Make the selection window on the root of `screen`, which hears its
    /// own properties change.
    pub(super) fn try_new(
        connection: Connection,
        screen: usize,
        notice: Arc<Notice>,
    ) -> Result<Self, ReplyOrIdError> {
        let root = connection
            .setup()
            .roots
            .get(screen)
            .map_or(NONE, |screen| screen.root);
        let window = connection.generate_id()?;
        connection.create_window(
            COPY_DEPTH_FROM_PARENT,
            window,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            COPY_FROM_PARENT,
            &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        )?;
        let atoms = Atoms::intern(&connection)?;
        let [clipboard] = intern(&connection, [b"CLIPBOARD"])?;
        let clipboard = Selection::try_new(&connection, clipboard, "CLIPBOARD")?;
        let primary = Selection::try_new(
            &connection,
            xproto::Atom::from(AtomEnum::PRIMARY),
            "PRIMARY",
        )?;
        let chunk = connection
            .maximum_request_bytes()
            .saturating_sub(64)
            .clamp(1, MAX_CHUNK);
        connection.flush()?;
        Ok(Self {
            connection,
            window,
            atoms,
            clipboard,
            primary,
            notice,
            asks: Vec::new(),
            pending: Pending::default(),
            clears: Vec::new(),
            transfers: Vec::new(),
            chunk,
            phase: Phase::Serving,
            diagnostics: Vec::new(),
        })
    }

    fn selection(&self, name: Name) -> &Selection {
        match name {
            Name::Clipboard => &self.clipboard,
            Name::Primary => &self.primary,
        }
    }

    /// The connection, the window and the atoms beside selection `name`,
    /// for a step of the selection's own.
    fn split(&mut self, name: Name) -> (&Connection, xproto::Window, &Atoms, &mut Selection) {
        let selection = match name {
            Name::Clipboard => &mut self.clipboard,
            Name::Primary => &mut self.primary,
        };
        (&self.connection, self.window, &self.atoms, selection)
    }

    /// The selection `atom` names, if it is one the thread speaks.
    fn named(&self, atom: xproto::Atom) -> Option<Name> {
        if atom == self.clipboard.atom {
            Some(Name::Clipboard)
        } else if atom == self.primary.atom {
            Some(Name::Primary)
        } else {
            None
        }
    }

    /// Carry out `command`; `false` once it asks the thread to end.
    fn command(&mut self, command: Command) -> Result<bool, ReplyOrIdError> {
        match command {
            Command::Write(write, answer) => {
                self.clipboard.written.push(answer.take());
                self.claim(Name::Clipboard, Content::Text(Encodings::new(write)))?;
            }
            Command::Offer(offer) => self.claim(Name::Primary, Content::Offered(offer))?,
            Command::Withdraw(offer) => self.withdraw(offer)?,
            Command::Answer(offer, text) => self.answered(offer, text)?,
            Command::Read(name, reader) => {
                // Past a few handles' reads waiting, a read is refused rather
                // than queue behind them.
                let selection = self.split(name).3;
                if selection.readers.len() + selection.after_write.len() >= MAX_READERS {
                    reader.settle(Err(ClipboardError::Unavailable));
                    self.diagnostics.push(Diagnostic::ReadPastReaders);
                    return Ok(true);
                }
                // A read after a write answers what the write left: it waits
                // for the write to own the selection or fail to.
                if self.split(name).3.pending.is_some() {
                    self.split(name).3.after_write.push(reader);
                } else {
                    // A clear queued behind this read would answer it from
                    // what the window no longer owns. A server that does not
                    // say leaves the ownership as the thread knows it.
                    if matches!(self.still_owned(name)?, Replied::Reply(false)) {
                        self.lost(name);
                    }
                    let (connection, window, _, selection) = self.split(name);
                    selection.readers.push(reader);
                    selection.serve(connection, window)?;
                }
            }
            Command::ClearExpired(entry, answer) => {
                if self.clipboard.pending.is_some() {
                    self.clears.push((entry, answer));
                } else {
                    let cleared = self.clear_expired(entry)?;
                    answer.settle(cleared);
                }
            }
            Command::Stop => return Ok(false),
        }
        Ok(true)
    }

    fn event(&mut self, event: Event) -> Result<(), ReplyOrIdError> {
        match event {
            Event::PropertyNotify(event) => {
                if event.window == self.window {
                    if self.atoms.marks.contains(&event.atom) {
                        return self.mark_changed(&event);
                    }
                    // One another client sent carries no time of the server's.
                    let sent = event.response_type & SENT_EVENT != 0;
                    for name in [Name::Clipboard, Name::Primary] {
                        let (connection, window, atoms, selection) = self.split(name);
                        if sent {
                            continue;
                        }
                        if event.atom == selection.clock {
                            return self.own(name, event.time);
                        }
                        if event.atom == selection.read_clock {
                            selection.stamped(connection, window, atoms, event.time)?;
                            return selection.serve(connection, window);
                        }
                        if event.atom == selection.destination()
                            && event.state == Property::NEW_VALUE
                        {
                            selection.read_chunk(connection, window)?;
                            return selection.serve(connection, window);
                        }
                    }
                }
                if event.state == Property::DELETE {
                    self.write_chunk(event.window, event.atom)?;
                }
            }
            Event::SelectionNotify(event) => {
                if event.requestor == self.window && event.selection == self.atoms.clipboard_manager
                {
                    self.manager_answered();
                } else if event.requestor == self.window
                    && let Some(name) = self.named(event.selection)
                {
                    let (connection, window, atoms, selection) = self.split(name);
                    selection.converted(connection, window, atoms, &event)?;
                    selection.serve(connection, window)?;
                }
            }
            Event::SelectionRequest(event) => self.request(&event)?,
            Event::SelectionClear(event) => self.cleared(&event)?,
            Event::DestroyNotify(event) => self.gone(event.window),
            _ => {}
        }
        Ok(())
    }

    /// A requestor's window went (its client crashed, was killed, or let it
    /// go): nothing more is written to it, since the window that takes its
    /// id next did not ask. Its transfers end now, their writers and text
    /// free for the next, and its requests waiting on the owner thread, or
    /// for their mark, are dropped. Nothing is selected on a window that is
    /// not there.
    fn gone(&mut self, requestor: xproto::Window) {
        self.transfers
            .retain(|transfer| transfer.requestor != requestor);
        self.asks
            .retain(|ask| ask.request.event.requestor != requestor);
        self.pending
            .retain(|request| request.event.requestor != requestor);
    }

    /// Handle at most `limit` events; `true` when one was handled. An event
    /// the server sent after the reply standing in for a mark, or a queue
    /// emptied with such a reply read, counts as the mark back; one sent
    /// after a request whose reply was late shows the server answers again
    /// ([`super::connection::ReplyStream::heard`]).
    fn handle_events(&mut self, limit: usize) -> Result<bool, ReplyOrIdError> {
        let mut handled = false;
        for _ in 0..limit {
            let Some((event, sequence)) = self.connection.poll_for_event_with_sequence()? else {
                self.stood_in(None)?;
                return Ok(handled);
            };
            handled = true;
            // Before the event is handled, so what it waits on is waited for
            // once the server shows it answers again.
            self.connection.stream().heard(sequence);
            self.event(event)?;
            self.stood_in(Some(sequence))?;
        }
        Ok(handled)
    }

    /// Handle events until `done`, the answers decided meanwhile written
    /// under their marks as in a step; `false` when `deadline`, which an event
    /// may move, passes first, a flood of events included. The deadline is
    /// checked before each flush, so a close past it sends nothing more here.
    fn handle_until(
        &mut self,
        deadline: impl Fn(&Self) -> Instant,
        done: impl Fn(&Self) -> bool,
    ) -> Result<bool, ReplyOrIdError> {
        while !done(self) {
            if Instant::now() >= deadline(self) {
                return Ok(false);
            }
            self.mark_decided()?;
            self.connection.flush()?;
            if !self.handle_events(1)? && !done(self) {
                // Read after the flush, which may have waited.
                let left = deadline(self).saturating_duration_since(Instant::now());
                wait_for_connection(&self.connection, left)?;
            }
        }
        Ok(true)
    }

    /// End what waited past its deadline: reads, transfers and requests on
    /// the owner thread.
    fn expire(&mut self, now: Instant) -> Result<(), ReplyOrIdError> {
        for name in [Name::Clipboard, Name::Primary] {
            if self.split(name).3.expire(now) {
                self.diagnostics.push(Diagnostic::ReadTimedOut);
            }
        }
        if self.refuse_asks(|ask| ask.deadline <= now) {
            self.diagnostics.push(Diagnostic::OwnerSilent);
        }
        let (expired, kept): (Vec<Transfer>, Vec<Transfer>) = std::mem::take(&mut self.transfers)
            .into_iter()
            .partition(|transfer| transfer.deadline <= now);
        self.transfers = kept;
        for transfer in expired {
            self.diagnostics.push(Diagnostic::TransferTimedOut);
            self.release(transfer.requestor, transfer_events())?;
        }
        Ok(())
    }

    /// The earliest deadline waiting.
    fn deadline(&self) -> Option<Instant> {
        [&self.clipboard, &self.primary]
            .into_iter()
            .filter_map(|selection| selection.reading.as_ref())
            .map(|reading| reading.deadline)
            .chain(self.transfers.iter().map(|transfer| transfer.deadline))
            .chain(self.asks.iter().map(|ask| ask.deadline))
            .chain(self.pending.deadline)
            .min()
    }
}

/// The thread's body: commands and events until `Stop`, or until the
/// connection fails, then the clipboard's text left to the clipboard manager
/// ([`Selections::hand_over`]) and the answers still owed
/// ([`Selections::close`]). A panic in the loop is contained and carried past
/// both, so the answers owed still go out on the connection; then the reads
/// and writes waiting are answered `Gone`, each delivery contained, before
/// the state drops, and so are the commands still queued, whose reads and
/// writes were never taken. The thread's entry is the boundary its first
/// panic reaches: it is reported last, with what ended the loop, so a report
/// that fails cannot skip the rest (ADR-0281).
pub(super) fn run(mut selections: Selections, commands: Receiver<Command>, bell: &OwnedFd) {
    selections.connection.stream().bound_waits();
    let mut failure = FirstPanic::new();
    let stepped = failure.contain(|| steps(&mut selections, &commands, bell));
    failure.contain(|| selections.hand_over());
    // A broken connection fails the close at once; the loop's own failure
    // is the one reported.
    let closed = failure.contain(|| selections.close());
    failure.contain(|| selections.abandon());
    // The connection closes with the thread, and the selections it owned
    // with it: the owner's turn retires the offers.
    failure.contain(|| selections.notice.end());
    // A read or write answers `Gone` as it drops, here or with the queue.
    while let Ok(command) = commands.try_recv() {
        failure.contain(|| drop(command));
    }
    failure.contain(|| drop(commands));
    let failed = match (stepped, closed) {
        (Some(Err(error)), _) | (_, Some(Err(error))) => Some(error),
        _ => None,
    };
    if let Some(error) = failed {
        report(|| tracing::error!(%error, "the X11 clipboard's connection failed"));
    }
    if let Some(payload) = failure.into_payload() {
        contained(payload);
    }
}

fn steps(
    selections: &mut Selections,
    commands: &Receiver<Command>,
    bell: &OwnedFd,
) -> Result<(), ReplyOrIdError> {
    loop {
        // The bell is read before the commands it rang for, so a ring that
        // lands meanwhile leaves it readable for the next wait.
        let mut count = [0_u8; 8];
        let _ = rustix::io::read(bell, &mut count);
        selections.connection.stream().begin_step();
        if !carry_out(selections, commands.try_iter().collect())? {
            // [`run`] closes, answering what this batch decided.
            return Ok(());
        }
        // Whether this step handled an event: then the next follows at
        // once, since a reply read meanwhile may have queued events the
        // wait cannot see, and the bound may have left some.
        let handled = selections.handle_events(MAX_EVENTS_PER_STEP)?;
        selections.expire(Instant::now())?;
        if !handled {
            selections.check_mark(Instant::now())?;
        }
        selections.mark_decided()?;
        selections.connection.flush()?;
        // The step's changes are committed and its requestors told.
        selections.report();
        if handled {
            continue;
        }
        wait(selections, bell)?;
    }
}

/// Carry out a batch of commands; `false` once one asks the thread to end.
/// `Stop` is looked for first: when the batch holds it, the commands ahead
/// of it wait on no reply, so none waits on a held server as the
/// application exits; what needed one answers as the thread's end does
/// (`Gone`, a requestor refused), with no report of a late server. The
/// commands behind it are never carried out: each answers `Gone` as it
/// drops, contained, as do those left when one fails the connection.
fn carry_out(selections: &mut Selections, batch: Vec<Command>) -> Result<bool, ReplyOrIdError> {
    if batch.iter().any(|command| matches!(command, Command::Stop)) {
        selections.connection.stream().stopping();
    }
    let mut batch = batch.into_iter();
    let mut carried = Ok(true);
    for command in batch.by_ref() {
        match selections.command(command) {
            Ok(true) => {}
            outcome => {
                carried = outcome;
                break;
            }
        }
    }
    let mut failure = FirstPanic::new();
    for command in batch {
        failure.contain(|| drop(command));
    }
    failure.resume();
    carried
}

/// Wait at most `timeout` for the connection to have something to read.
fn wait_for_connection(connection: &Connection, timeout: Duration) -> Result<(), ReplyOrIdError> {
    // Rounded up, so a wait never wakes just before its deadline.
    let timeout = Timespec::try_from(timeout + Duration::from_millis(1))
        .unwrap_or_else(|_| Timespec::try_from(CLOSE_TIMEOUT).expect("BUG: it fits"));
    let stream = connection.stream().as_fd();
    let mut fds = [PollFd::new(&stream, PollFlags::IN)];
    match poll(&mut fds, Some(&timeout)) {
        Ok(_) | Err(Errno::INTR) => Ok(()),
        Err(error) => Err(x11rb::errors::ConnectionError::IoError(error.into()).into()),
    }
}

/// Wait for the connection, the bell or the earliest deadline.
fn wait(selections: &Selections, bell: &OwnedFd) -> Result<(), ReplyOrIdError> {
    let timeout = selections.deadline().map(|deadline| {
        let remaining = deadline.saturating_duration_since(Instant::now());
        // Rounded up, so a wait never wakes just before its deadline.
        Timespec::try_from(remaining + Duration::from_millis(1))
            .unwrap_or_else(|_| Timespec::try_from(TRANSFER_TIMEOUT).expect("BUG: it fits"))
    });
    let connection = selections.connection.stream().as_fd();
    let mut fds = [
        PollFd::new(&connection, PollFlags::IN),
        PollFd::new(bell, PollFlags::IN),
    ];
    match poll(&mut fds, timeout.as_ref()) {
        Ok(_) | Err(Errno::INTR) => Ok(()),
        Err(error) => Err(x11rb::errors::ConnectionError::IoError(error.into()).into()),
    }
}

#[cfg(test)]
mod tests;
