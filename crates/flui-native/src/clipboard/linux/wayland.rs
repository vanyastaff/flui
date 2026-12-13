//! The Wayland host's clipboard: the seats' selection through
//! `wl_data_device` (ADR-0151 §10, ADR-0152).
//!
//! The loop's clipboard hook (`owner::linux::wayland::WaylandClipboard`),
//! which the host's table fills. The seats' data devices are the loop's
//! (`transfer::linux::wayland`), shared with drag and drop: the selection a
//! seat holds is the last offer its device was told.
//!
//! - **A read** answers at once while the application owns the selection of
//!   the seat it reads (the last input's, else the first holding one):
//!   the text it wrote is the selection, and asking the compositor for it
//!   would have the owner thread both write and wait on the same pipe. Else
//!   it asks that seat's offer for its text in the form
//!   [`TextForm::preferred`] picks, under the MIME type the owner named,
//!   and a thread of its own reads the pipe, bounded in time and size, and
//!   answers the read's resolver. Reads of one offer share that read and
//!   its answer, and no more than a few wait at once ([`reads`]).
//! - **A write** makes a data source offering the text in every form of
//!   [`TextForm::OFFERED`] and sets it as the selection of the last user
//!   input's seat, under that input's serial: a compositor takes a selection
//!   only from a client the user is working in, and only that seat's earlier
//!   selection is replaced: another seat keeps its own. A write under the
//!   serial the seat's selection was set under changes what that source
//!   answers instead of setting a second one, which Weston up to 14 drops:
//!   the next paste reads the new text, and a clipboard manager that copied
//!   the selection as it was set keeps the copy it took. A write whose
//!   concealment differs offers other types, which only a new source can:
//!   it is set over the current one, which answers the new write too until
//!   a sync tells which of the two the compositor holds (a `cancelled` to
//!   the old one first means the new one). A concealed write never goes
//!   out through a source without the hint: where the compositor keeps
//!   such a source, the write is not put on the clipboard, with a warning. Each `send` is written by a thread of its own, at most
//!   [`MAX_WRITERS`] at once, from the text encoded once per form;
//!   `cancelled` (another client took the selection) ends that seat's
//!   ownership.
//! - **No input in focus.** A write with no user input in focus to set it
//!   under (none yet, or the keyboard left the window it went to) answers
//!   `Unavailable` and keeps nothing (ADR-0337 §1): the window that holds
//!   the keyboard again has a serial, the keyboard's `enter` included.
//!   Keeping the text to offer later could overwrite a copy the user made
//!   in another application meanwhile, since a compositor tells only the
//!   focused client about selections.
//! - **No system clipboard on the seat.** With no data device on the seat,
//!   or no data device manager, the text is kept here and the write answers
//!   `ApplicationOnly`: every read in the application answers it until a
//!   newer write or the first selection that arrives, and it is never
//!   offered later ([`Owners`]).
//! - **After the loop releases the clipboard** every read and write answers
//!   [`ClipboardError::Gone`].

use std::cell::RefCell;
use std::os::fd::{BorrowedFd, OwnedFd};
use std::rc::{self, Rc};
use std::sync::Arc;
use std::time::Duration;

use flui_platform::{
    ClipboardAsk, ClipboardEntryId, ClipboardError, ClipboardFormat, ClipboardPayloadRead,
    ClipboardRead, ClipboardWrite, ClipboardWritten, Concealment, ExpiryClearing,
    capability::Resolver,
    transfer::data::{TransferLimits, TransferPayload},
};
use wayland_client::backend::ObjectId;
use wayland_client::protocol::wl_callback::{self, WlCallback};
use wayland_client::protocol::wl_data_offer::WlDataOffer;
use wayland_client::protocol::wl_data_source::{self, WlDataSource};
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use web_time::Instant;

use self::reads::{Admitted, Reads};
use super::owners::Owners;
use crate::clipboard::text::{CONCEALED_HINT, CONCEALED_HINT_VALUE, TextForm};
use crate::host::{
    ExpiredClear, ExpiredEntry, MAX_TEXT, NativeClipboard, NativePrimarySelection, owned_text,
};
use crate::owner::linux::wayland::{LastInput, SeatInput, WaylandClipboard, WaylandState};
use crate::transfer::linux::wayland::pipe::{self, PipeError};
use crate::transfer::linux::wayland::{DataDevices, DeviceListener, OfferTold};

mod primary;
mod reads;

/// How long a read waits for the selection's owner to write its text, and a
/// write for the reader to take it. An owner that hangs answers nothing.
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(5);
/// The most `send`s the application answers at once. Each holds a thread
/// until its reader has the text or the deadline passes; a client asking
/// faster than it reads is answered with nothing past this.
const MAX_WRITERS: usize = 4;

/// The selection's bytes through `reader`, at most [`MAX_TEXT`], a failure
/// told as the clipboard tells it.
/// Additional non-text MIME representations carried by a Wayland clipboard write.
type ExtraPayloads = Arc<[(String, Arc<[u8]>)]>;

fn extra_from_payloads(payloads: Vec<TransferPayload>) -> ExtraPayloads {
    let mut out: Vec<(String, Arc<[u8]>)> = Vec::with_capacity(payloads.len());
    for payload in payloads {
        let (mime, bytes) = match payload {
            TransferPayload::Text(_) => continue,
            TransferPayload::Html(html) => {
                ("text/html".to_owned(), Arc::<[u8]>::from(html.into_bytes()))
            }
            TransferPayload::Custom { mime, bytes } => (mime.as_str().to_owned(), bytes),
        };
        if let Some((_, existing)) = out.iter_mut().find(|(m, _)| *m == mime) {
            *existing = bytes;
        } else {
            out.push((mime, bytes));
        }
    }
    Arc::from(out)
}

fn read_selection_capped(reader: OwnedFd, limit: usize) -> Result<Vec<u8>, ClipboardError> {
    pipe::read(reader, Instant::now() + TRANSFER_TIMEOUT, limit).map_err(|error| match error {
        PipeError::Timeout => {
            tracing::debug!("a clipboard read timed out");
            ClipboardError::Timeout
        }
        PipeError::TooLarge { .. } => {
            tracing::warn!(limit, "a clipboard read past its byte limit was dropped");
            ClipboardError::TooLarge
        }
        PipeError::Failed => ClipboardError::Unavailable,
    })
}

fn read_selection(reader: OwnedFd) -> Result<Vec<u8>, ClipboardError> {
    read_selection_capped(reader, MAX_TEXT)
}

/// Match the first requested format in `ask` against the MIME types offered by
/// a Wayland data offer.
fn match_ask_offered(
    ask: &ClipboardAsk,
    offer: &OfferTold,
) -> Option<(ClipboardFormat, Option<TextForm>, String)> {
    let offered = offer.types();
    for fmt in ask.formats() {
        match fmt {
            ClipboardFormat::Text => {
                if let Some((form, mime)) = preferred(offer) {
                    return Some((ClipboardFormat::Text, Some(form), mime));
                }
            }
            ClipboardFormat::Html => {
                if let Some(mime) = offered.iter().find(|m| m.eq_ignore_ascii_case("text/html")) {
                    return Some((ClipboardFormat::Html, None, mime.clone()));
                }
            }
            ClipboardFormat::Media(want) => {
                if let Some(mime) = offered
                    .iter()
                    .find(|m| m.eq_ignore_ascii_case(want.as_str()))
                {
                    return Some((ClipboardFormat::Media(want.clone()), None, mime.clone()));
                }
            }
            _ => {}
        }
    }
    None
}

/// Answer a rich read from FLUI's own Wayland clipboard selection.
fn read_owned_payload(
    text: &Arc<str>,
    extra: &ExtraPayloads,
    ask: &ClipboardAsk,
) -> ClipboardPayloadRead {
    for fmt in ask.formats() {
        match fmt {
            ClipboardFormat::Text => {
                crate::host::admit_payload_bytes(text.len() as u64, ask.limits())?;
                return Ok(Some(TransferPayload::Text(text.to_string())));
            }
            ClipboardFormat::Html => {
                if let Some((_, bytes)) = extra.iter().find(|(m, _)| m == "text/html") {
                    crate::host::admit_payload_bytes(bytes.len() as u64, ask.limits())?;
                    let html = std::str::from_utf8(bytes)
                        .map_err(|_| ClipboardError::Malformed)?
                        .to_owned();
                    return Ok(Some(TransferPayload::Html(html)));
                }
            }
            ClipboardFormat::Media(want) => {
                if let Some((_, bytes)) = extra
                    .iter()
                    .find(|(m, _)| m.eq_ignore_ascii_case(want.as_str()))
                {
                    crate::host::admit_payload_bytes(bytes.len() as u64, ask.limits())?;
                    return Ok(Some(TransferPayload::Custom {
                        mime: want.clone(),
                        bytes: Arc::clone(bytes),
                    }));
                }
            }
            _ => {}
        }
    }
    Ok(None)
}

/// Read a Wayland offer pipe up to `limits.max_bytes` and decode into a
/// [`TransferPayload`].
fn read_wayland_payload_pipe(
    reader: OwnedFd,
    fmt: ClipboardFormat,
    form: Option<TextForm>,
    limits: TransferLimits,
) -> ClipboardPayloadRead {
    let cap = usize::try_from(limits.max_bytes).unwrap_or(usize::MAX);
    let bytes = read_selection_capped(reader, cap)?;
    match fmt {
        ClipboardFormat::Text => {
            let text = match form {
                Some(form) => form
                    .answer(bytes)?
                    .map(|s| s.to_string())
                    .unwrap_or_default(),
                None => String::from_utf8(bytes).map_err(|_| ClipboardError::Malformed)?,
            };
            crate::host::admit_payload_bytes(text.len() as u64, limits)?;
            Ok(Some(TransferPayload::Text(text)))
        }
        ClipboardFormat::Html => {
            let html = String::from_utf8(bytes).map_err(|_| ClipboardError::Malformed)?;
            Ok(Some(TransferPayload::Html(html)))
        }
        ClipboardFormat::Media(mime) => Ok(Some(TransferPayload::Custom {
            mime,
            bytes: Arc::from(bytes),
        })),
        _ => Ok(None),
    }
}

/// The seats' clipboard: the loop's clipboard hook. See the module docs.
pub(crate) struct SeatClipboard {
    shared: Rc<Shared>,
    /// The primary selection, beside the clipboard on devices of its own.
    primary: RefCell<primary::Primary>,
    /// The last user input, whose seat and serial a write is set under.
    last_input: LastInput,
    /// The seats' data devices, the loop's.
    devices: DataDevices,
}

// Owner-local (ADR-0327 §1): the clipboard's state never leaves the loop's
// thread, and the dispatch reaches it through the loop's `WaylandState`.
static_assertions::assert_not_impl_any!(SeatClipboard: Send, Sync);

/// The clipboard of the loop `wayland` belongs to: the dispatch of the
/// clipboard's objects reaches it here, since their user data, which
/// `wayland-client` requires to be `Send + Sync`, hold none of its state.
/// `None` only where the loop's clipboard is not a [`SeatClipboard`].
fn clipboard_of(wayland: &WaylandState) -> Option<&SeatClipboard> {
    (&*wayland.clipboard as &dyn std::any::Any).downcast_ref::<SeatClipboard>()
}

/// What the clipboard holds, on the owner thread alone.
struct Shared {
    state: RefCell<State>,
    /// The `send`s being answered now.
    writers: pipe::Writers,
}

#[derive(Default)]
struct State {
    /// The text the application owns each seat's selection with.
    owned: Owners<WlSeat, Owned>,
    /// The reads of other clients' selections under way.
    reads: SelectionReads,
    /// The loop released the clipboard: nothing it is asked can succeed.
    released: bool,
}

/// The reads of one selection under way, each of the offer it asked.
type SelectionReads = Reads<ObjectId, Resolver<ClipboardRead>>;

/// Read `offer`'s text as `form` for `reader`. `admit` admits the read
/// among those under way, on the owner thread: a read of the offer already
/// under way answers this one too, and only the first of an offer starts
/// one, which `receive` asks the offer's owner for and a thread named
/// `thread` reads. Past the most that wait, the read is refused at once.
fn read_offer(
    admitted: Admitted<Resolver<ClipboardRead>>,
    form: TextForm,
    thread: &str,
    receive: impl FnOnce(BorrowedFd<'_>),
) {
    match admitted {
        // A read that joined waits on the one under way.
        Admitted::Joined => {}
        Admitted::Started(end) => reads::start(end, form, thread, receive),
        Admitted::Refused(reader) => {
            // A retired owner has nobody left to answer. The read is settled
            // before the diagnostic, which runs user code.
            let _ = reader.resolve(Err(ClipboardError::Unavailable));
            tracing::debug!(
                "a selection read past {} waiting was refused",
                crate::clipboard::linux::MAX_READERS
            );
        }
    }
}

impl DeviceListener for Shared {
    /// Text kept in this process gives way to the first selection that
    /// arrives (see [`Owners`]).
    fn selection_arrived(&self) {
        let replaced = self.state.borrow_mut().owned.take_kept();
        replaced.into_iter().for_each(Owned::release);
    }
}

impl SeatClipboard {
    /// A source answering with `text`, set as `input.seat`'s selection under
    /// its serial; `None` with no data device manager or no device on the
    /// seat, which leaves every selection as it was.
    fn place(
        &self,
        text: &Arc<str>,
        extra: &ExtraPayloads,
        concealed: bool,
        entry: Option<ClipboardEntryId>,
        input: &SeatInput,
    ) -> Option<HeldSource> {
        let source = self.devices.create_source(SourceData)?;
        for mime in offered(concealed) {
            source.offer(mime.to_owned());
        }
        for (mime, _) in extra.iter() {
            source.offer(mime.clone());
        }
        if self
            .devices
            .set_selection(&input.seat, &source, input.serial)
        {
            Some(HeldSource {
                source,
                content: SourceContent::new(Arc::clone(text), Arc::clone(extra), concealed, entry),
            })
        } else {
            source.destroy();
            None
        }
    }
}

/// One of the application's selections: its text, any extra MIME payloads, and
/// the source the compositor asks for it through, with the serial it was set
/// under; `None` while it is kept in this process alone, under no seat.
struct Owned {
    text: Arc<str>,
    extra: ExtraPayloads,
    /// The entry the write `text` came from makes, when it expires: what a
    /// conditional clear names (ADR-0363).
    entry: Option<ClipboardEntryId>,
    source: Option<HeldSource>,
    serial: Option<u32>,
    /// The sources set before `source` under the same serial, oldest first,
    /// until the compositor says which one it holds: `cancelled` to one of
    /// them means it took a later one, a [`SelectionCheck`] answered while
    /// one is still here means it kept that one.
    superseded: Vec<HeldSource>,
}

/// A data source the application set, with what it answers: the content
/// lives here, beside its source, so it goes when the source is destroyed.
struct HeldSource {
    source: WlDataSource,
    content: SourceContent,
}

impl HeldSource {
    fn destroy(self) {
        self.source.destroy();
    }
}

impl Owned {
    fn release(self) {
        for held in self.source.into_iter().chain(self.superseded) {
            held.destroy();
        }
    }

    /// Whether `source` is one of the sources this selection holds.
    fn holds_source(&self, source: &WlDataSource) -> bool {
        self.source
            .iter()
            .chain(&self.superseded)
            .any(|held| held.source == *source)
    }

    /// Whether `source` is one this selection set another over.
    fn supersedes(&self, source: &WlDataSource) -> bool {
        self.superseded.iter().any(|held| held.source == *source)
    }

    /// Text kept in this process alone, under no seat.
    fn kept(text: Arc<str>, extra: ExtraPayloads, entry: Option<ClipboardEntryId>) -> Self {
        Self {
            text,
            extra,
            entry,
            source: None,
            serial: None,
            superseded: Vec::new(),
        }
    }

    /// Text set as a seat's selection through `source` under `serial`.
    fn seated(
        text: Arc<str>,
        extra: ExtraPayloads,
        entry: Option<ClipboardEntryId>,
        source: HeldSource,
        serial: u32,
    ) -> Self {
        Self {
            text,
            extra,
            entry,
            source: Some(source),
            serial: Some(serial),
            superseded: Vec::new(),
        }
    }

    /// Answer with `text` and `extra` from now on, through every source this
    /// selection holds that can carry it: a concealed write never goes out
    /// through a source that does not offer the hint.
    fn replace(
        &mut self,
        text: Arc<str>,
        extra: ExtraPayloads,
        concealed: bool,
        entry: Option<ClipboardEntryId>,
    ) {
        for held in self.source.iter_mut().chain(&mut self.superseded) {
            if held.content.carries(concealed) {
                held.content
                    .replace(Arc::clone(&text), Arc::clone(&extra), concealed, entry);
            }
        }
        self.text = text;
        self.extra = extra;
        self.entry = entry;
    }

    /// Whether this selection answers the expiring entry `which` names.
    fn holds(&self, which: ExpiredEntry) -> bool {
        self.entry.is_some_and(|held| which.names(held))
    }
}

impl SeatClipboard {
    /// The clipboard of a loop on the calling thread, setting its selection
    /// on `devices` under the inputs `last_input` records.
    pub(crate) fn new(last_input: LastInput, devices: DataDevices) -> Self {
        let shared = Rc::new(Shared {
            state: RefCell::default(),
            writers: pipe::Writers::new(MAX_WRITERS),
        });
        let listener: rc::Weak<Shared> = Rc::downgrade(&shared);
        devices.listen(listener);
        Self {
            shared,
            primary: RefCell::default(),
            last_input,
            devices,
        }
    }
}

impl WaylandClipboard for SeatClipboard {
    fn global(
        &self,
        registry: &WlRegistry,
        name: u32,
        interface: &str,
        _: u32,
        queue: &QueueHandle<WaylandState>,
    ) {
        self.primary
            .borrow_mut()
            .global(registry, name, interface, queue);
    }

    fn global_removed(&self, name: u32) {
        let primary_gone = self.primary.borrow_mut().global_removed(name);
        primary_gone
            .into_iter()
            .for_each(primary::PrimaryDeviceGone::release);
    }

    fn seats(&self, seats: &[WlSeat]) {
        let primary_gone = self.primary.borrow_mut().seats(seats);
        primary_gone
            .into_iter()
            .for_each(primary::PrimaryDeviceGone::release);
    }

    fn release(&self) {
        let released = State {
            released: true,
            ..State::default()
        };
        let State { owned, .. } = std::mem::replace(&mut *self.shared.state.borrow_mut(), released);
        // A read under way ends on its own thread, which holds its readers.
        owned.into_items().into_iter().for_each(Owned::release);
        let primary = self.primary.borrow_mut().take();
        primary.release();
    }

    #[cfg(any(test, feature = "testing"))]
    fn selection_offers_hint(&self) -> Option<bool> {
        let seat = self.last_input.latest()?.seat;
        let offer = self.devices.selection_of(&seat)?;
        // An offer told nothing names no type.
        let named = self.devices.told(&offer, |told| {
            told.types().iter().any(|mime| mime == CONCEALED_HINT)
        });
        Some(named.unwrap_or(false))
    }

    fn has_primary_selection(&self) -> bool {
        self.primary.borrow().has_manager()
    }

    fn deliver(&self) {
        self.deliver_primary();
    }
}

impl NativePrimarySelection for SeatClipboard {
    fn offer(&self, text: Rc<dyn Fn() -> Option<String>>) {
        self.offer_primary(text);
    }

    fn withdraw(&self) {
        self.withdraw_primary();
    }

    fn owns(&self) -> bool {
        self.owns_primary()
    }

    fn read_text(&self, answer: Resolver<ClipboardRead>) {
        self.read_primary(answer);
    }
}

/// What a read does once the state is let go of.
enum Read {
    /// The answer is known now.
    Now(ClipboardRead),
    /// The application owns the selection and wrote this text: admitted once
    /// the state is let go of, since a refusal logs.
    Owned(Arc<str>),
    /// Another client owns the selection: its offer is asked for the text
    /// in this form, under the MIME type its owner offered it under.
    Offer(WlDataOffer, TextForm, String),
}

impl NativeClipboard for SeatClipboard {
    fn read_text(&self, answer: Resolver<ClipboardRead>) {
        let last_seat = self.last_input.latest().map(|input| input.seat);
        // The seat read: the last input's, or else the first holding a
        // selection.
        let selection = self.devices.selection(last_seat.as_ref());
        let read = {
            let state = self.shared.state.borrow();
            if state.released {
                Read::Now(Err(ClipboardError::Gone))
            } else {
                let seat = selection.as_ref().map(|selection| &selection.seat);
                if let Some(owned) = state.owned.read(seat) {
                    Read::Owned(Arc::clone(&owned.text))
                } else {
                    selection
                        .as_ref()
                        .and_then(|selection| selection.offer.as_ref())
                        .and_then(|offer| {
                            let (form, mime) = self.devices.told(offer, preferred)??;
                            Some(Read::Offer(offer.clone(), form, mime))
                        })
                        .unwrap_or(Read::Now(Ok(None)))
                }
            }
        };
        match read {
            // A retired owner has nobody left to answer.
            Read::Now(text) => drop(answer.resolve(text)),
            Read::Owned(text) => drop(answer.resolve(owned_text(&text))),
            Read::Offer(offer, form, mime) => {
                let admitted = self
                    .shared
                    .state
                    .borrow_mut()
                    .reads
                    .admit(offer.id(), answer);
                // The type as the owner offered it: an owner may match what
                // it is asked for exactly.
                read_offer(admitted, form, "flui-wayland-clipboard", |pipe| {
                    offer.receive(mime, pipe);
                });
            }
        }
    }

    fn read(&self, ask: ClipboardAsk, answer: Resolver<ClipboardPayloadRead>) {
        enum RichRead {
            Now(ClipboardPayloadRead),
            Owned(Arc<str>, ExtraPayloads),
            Offer(WlDataOffer, ClipboardFormat, Option<TextForm>, String),
        }
        let last_seat = self.last_input.latest().map(|input| input.seat);
        let selection = self.devices.selection(last_seat.as_ref());
        let read = {
            let state = self.shared.state.borrow();
            if state.released {
                RichRead::Now(Err(ClipboardError::Gone))
            } else {
                let seat = selection.as_ref().map(|selection| &selection.seat);
                if let Some(owned) = state.owned.read(seat) {
                    RichRead::Owned(Arc::clone(&owned.text), Arc::clone(&owned.extra))
                } else {
                    selection
                        .as_ref()
                        .and_then(|selection| selection.offer.as_ref())
                        .and_then(|offer| {
                            let (fmt, form, mime) = self
                                .devices
                                .told(offer, |offered| match_ask_offered(&ask, offered))??;
                            Some(RichRead::Offer(offer.clone(), fmt, form, mime))
                        })
                        .unwrap_or(RichRead::Now(Ok(None)))
                }
            }
        };
        match read {
            RichRead::Now(outcome) => {
                let _ = answer.resolve(outcome);
            }
            RichRead::Owned(text, extra) => {
                let _ = answer.resolve(read_owned_payload(&text, &extra, &ask));
            }
            RichRead::Offer(offer, fmt, form, mime) => {
                use std::os::fd::AsFd as _;
                let (reader, writer) =
                    match rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC) {
                        Ok(ends) => ends,
                        Err(error) => {
                            let _ = answer.resolve(Err(ClipboardError::Unavailable));
                            tracing::warn!(%error, "no pipe for a rich clipboard read");
                            return;
                        }
                    };
                offer.receive(mime, writer.as_fd());
                drop(writer);
                let limits = ask.limits();
                let spawned = std::thread::Builder::new()
                    .name("flui-wayland-rich-clip".to_owned())
                    .spawn(move || {
                        let outcome = read_wayland_payload_pipe(reader, fmt, form, limits);
                        let _ = answer.resolve(outcome);
                    });
                if let Err(error) = spawned {
                    tracing::warn!(%error, "no thread for a rich clipboard read");
                }
            }
        }
    }

    /// A concealed write is offered with KDE's password-manager hint, which
    /// only a clipboard manager that reads it honours.
    fn concealment(&self) -> Concealment {
        Concealment::HintOnly
    }

    /// The entry's source is destroyed, which the compositor takes as the
    /// selection's end only while that source is still the selection; logind
    /// says when the session locks.
    fn expiry_clearing(&self) -> ExpiryClearing {
        ExpiryClearing::AtTimeAndLock
    }

    /// Answered at once. While the seat's selection answers the entry, its
    /// source is destroyed: the compositor serves requests in order, so a
    /// selection another client set first has already cancelled the source,
    /// and destroying it changes nothing of theirs; one set after finds the
    /// selection cleared and takes it. No serial is needed, so a clear works
    /// with the keyboard elsewhere. Text kept for the application alone is
    /// dropped the same way.
    fn clear_expired(&self, entry: ExpiredEntry, answer: Resolver<ExpiredClear>) {
        let (released, cleared) = {
            let mut state = self.shared.state.borrow_mut();
            if state.released {
                (None, ExpiredClear::Failed(ClipboardError::Gone))
            } else if state.owned.read(None).is_some_and(|kept| kept.holds(entry)) {
                (state.owned.take_kept(), ExpiredClear::Cleared)
            } else {
                match state.owned.remove(|owned| owned.holds(entry)) {
                    Some(owned) => (Some(owned), ExpiredClear::Cleared),
                    None => (None, ExpiredClear::NotHeld),
                }
            }
        };
        if let Some(owned) = released {
            owned.release();
        }
        // A retired owner has nobody left to answer.
        let _ = answer.resolve(cleared);
    }

    /// The selection ends with the connection, which the loop releases as it
    /// ends: no client can read the entry after the process, unless a
    /// clipboard manager copied it while it was offered.
    fn clear_expired_before_exit(&self, _within: Duration) -> ExpiredClear {
        ExpiredClear::NotHeld
    }

    /// Answered at once: `Ok` once the seat's selection is set to the
    /// write's source (the compositor may still cancel it for a newer one);
    /// [`ClipboardError::Unavailable`] with no user input in focus to set it
    /// under (none yet, or the keyboard left the window it went to), which
    /// keeps nothing: the window that holds the keyboard again has a serial;
    /// [`ClipboardError::ApplicationOnly`] with no data device on the seat or
    /// no data device manager: there is no system clipboard to go to, and
    /// the text is kept for the application's reads until a newer write or
    /// the first selection that arrives (see the module docs); and
    /// [`ClipboardError::Gone`] once the loop released the clipboard.
    fn write(&self, write: ClipboardWrite, answer: Resolver<ClipboardWritten>) {
        let concealed = write.is_concealed();
        let entry = write.entry();
        let (raw_text, extra_payloads) = write.into_parts();
        let text: Arc<str> = raw_text.into();
        let extra = extra_from_payloads(extra_payloads);
        let last = self.last_input.latest_in_focus();
        let (previous, written): (Vec<Owned>, Result<(), ClipboardError>) = {
            let mut state = self.shared.state.borrow_mut();
            if state.released {
                (Vec::new(), Err(ClipboardError::Gone))
            } else {
                let owned = &mut state.owned;
                let input = last.as_ref();
                // The seat's selection set under this input's serial, which a
                // write may change in place when offered MIME sets match.
                let mut held = input.and_then(|input| {
                    owned
                        .get_mut(&input.seat)
                        .filter(|held| held.serial == Some(input.serial) && held.source.is_some())
                });
                let held_hint = held.as_ref().map(|held| {
                    held.source
                        .as_ref()
                        .is_some_and(|source| source.content.offers_hint)
                });
                let same_extra_mimes = held.as_ref().is_some_and(|held| {
                    held.source
                        .as_ref()
                        .is_some_and(|source| source.content.same_extra_mimes(&extra))
                });
                // The offered types change with concealment or extra MIME set,
                // and only a new source changes them.
                let can_replace_in_place = held_hint == Some(concealed) && same_extra_mimes;
                let fresh = input
                    .filter(|_| !can_replace_in_place)
                    .and_then(|input| self.place(&text, &extra, concealed, entry, input));
                let effect = write_effect(
                    input.is_some(),
                    if same_extra_mimes { held_hint } else { None },
                    concealed,
                    fresh.is_some(),
                );
                match (effect, fresh) {
                    // Nothing is kept: the window that holds the keyboard again
                    // has a serial.
                    (WriteEffect::Refuse(error), _) => (Vec::new(), Err(error)),
                    // No system clipboard on this seat: the text is kept for the
                    // application, never offered later.
                    (WriteEffect::KeepForApplication, _) => {
                        let previous = owned.keep(Owned::kept(text, extra, entry));
                        (
                            previous.into_iter().collect::<Vec<Owned>>(),
                            Err(ClipboardError::ApplicationOnly),
                        )
                    }
                    (WriteEffect::ReplaceInPlace, _) => {
                        if let Some(held) = held.as_mut() {
                            held.replace(Arc::clone(&text), Arc::clone(&extra), concealed, entry);
                        }
                        (
                            owned.take_kept().into_iter().collect::<Vec<Owned>>(),
                            Ok(()),
                        )
                    }
                    // The current source keeps answering the new write in case
                    // the compositor keeps it, unless the write is concealed and
                    // it offers no hint.
                    (WriteEffect::SetOver, Some(source)) => {
                        if let Some(held) = held.as_mut() {
                            held.replace(Arc::clone(&text), Arc::clone(&extra), concealed, entry);
                            if let Some(current) = held.source.replace(source) {
                                SelectionCheck::send(
                                    &current.source,
                                    self.devices.queue().as_ref(),
                                );
                                held.superseded.push(current);
                            }
                        }
                        (
                            owned.take_kept().into_iter().collect::<Vec<Owned>>(),
                            Ok(()),
                        )
                    }
                    // Only this seat's earlier selection is replaced: another
                    // seat keeps the source it reads.
                    (WriteEffect::SetFresh, Some(source)) => {
                        let input = input.expect("BUG: a new source is set only under an input");
                        let previous = owned
                            .set(
                                input.seat.clone(),
                                Owned::seated(text, extra, entry, source, input.serial),
                            )
                            .collect::<Vec<Owned>>();
                        (previous, Ok(()))
                    }
                    (WriteEffect::SetOver | WriteEffect::SetFresh, None) => {
                        unreachable!("BUG: a write sets a new source only once it is made")
                    }
                }
            }
        };
        previous.into_iter().for_each(Owned::release);
        match written {
            Err(ClipboardError::ApplicationOnly) => tracing::debug!(
                "no data device to set the selection on: the text is kept for the application"
            ),
            Err(ClipboardError::Unavailable) => {
                tracing::debug!("no input in focus to set the selection under: nothing was kept");
            }
            _ => {}
        }
        // A retired owner has nobody left to answer.
        let _ = answer.resolve(written);
    }
}

/// What a write under the last input does with the seat's selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WriteEffect {
    /// The source set under this serial answers the new text in place.
    ReplaceInPlace,
    /// The new source is set over the one set under this serial.
    SetOver,
    /// The new source is the seat's selection, set under this serial.
    SetFresh,
    /// No device to set it on, so no system clipboard on this seat: the
    /// text is kept for the application (`ApplicationOnly`).
    KeepForApplication,
    /// No serial to set it under: refused, nothing kept.
    Refuse(ClipboardError),
}

/// What a write does, from what it found: whether an input in focus gives
/// it a serial (`has_input`), the hint offered by the source set under the
/// input's serial, if any (`held_hint`), whether the write is concealed,
/// and whether a new source was made and set (`fresh_set`: only no data
/// device manager or no device on the seat stops that). A write answers
/// `Ok` only where the clipboard serves what it asked: a concealed write is
/// never served by a source that offers no hint, while a plain write a
/// hinted source serves is the plain text, marked secret.
fn write_effect(
    has_input: bool,
    held_hint: Option<bool>,
    concealed: bool,
    fresh_set: bool,
) -> WriteEffect {
    if !has_input {
        return WriteEffect::Refuse(ClipboardError::Unavailable);
    }
    match (held_hint, fresh_set) {
        (Some(hint), _) if hint == concealed => WriteEffect::ReplaceInPlace,
        (Some(_), true) => WriteEffect::SetOver,
        (None, true) => WriteEffect::SetFresh,
        (Some(true), false) if !concealed => WriteEffect::ReplaceInPlace,
        (_, false) => WriteEffect::KeepForApplication,
    }
}

/// A sync sent after a source was set over another under the same serial:
/// the compositor answers it after the `cancelled` it sends the superseded
/// source if it took the new one, so a source still superseded when it
/// answers is the one the compositor kept (Weston up to 13 takes no second
/// selection under one serial).
pub(crate) struct SelectionCheck {
    superseded: WlDataSource,
}

impl SelectionCheck {
    /// Ask the compositor, through `superseded`'s connection, to answer once
    /// it has handled the requests sent before.
    fn send(superseded: &WlDataSource, queue: Option<&QueueHandle<WaylandState>>) {
        let (Some(queue), Some(backend)) = (queue, superseded.backend().upgrade()) else {
            return;
        };
        Connection::from_backend(backend).display().sync(
            queue,
            Self {
                superseded: superseded.clone(),
            },
        );
    }
}

/// The form a read asks `offer` for, with the MIME type its owner offered
/// it under first: an owner may match what it is asked for exactly.
fn preferred(offer: &OfferTold) -> Option<(TextForm, String)> {
    let types = offer.types();
    let form = TextForm::preferred(types.iter().map(String::as_str))?;
    let mime = types
        .iter()
        .find(|mime| TextForm::named(mime) == Some(form))?;
    Some((form, mime.clone()))
}

/// The MIME types a source offers: each text form, and [`CONCEALED_HINT`]
/// for a concealed write (ADR-0152 §6).
fn offered(concealed: bool) -> impl Iterator<Item = &'static str> {
    TextForm::OFFERED
        .into_iter()
        .map(TextForm::name)
        .chain(concealed.then_some(CONCEALED_HINT))
}

/// A data source's user data, none of the clipboard's state: what it answers
/// with is the clipboard's, beside the source in its state ([`HeldSource`]).
pub(crate) struct SourceData;

/// What a source answers with.
struct SourceContent {
    /// Whether the source offers [`CONCEALED_HINT`], fixed as it is set: a
    /// type offered after `set_selection` reaches no offer already made.
    offers_hint: bool,
    /// The write it answers with now. A later write under the same serial
    /// replaces it (see [`SeatClipboard::write`](NativeClipboard::write)).
    text: Arc<str>,
    /// Additional non-text MIME representations offered by this source.
    extra: ExtraPayloads,
    /// Whether the write was concealed.
    concealed: bool,
    /// The entry the write makes, when it expires.
    entry: Option<ClipboardEntryId>,
    /// The text in each form asked for so far, encoded once and shared by
    /// every `send` of that form.
    encoded: Vec<(TextForm, Arc<[u8]>)>,
}

impl SourceContent {
    /// A source's content, answering with `text` and `extra`, offering the hint
    /// when the write is `concealed`.
    fn new(
        text: Arc<str>,
        extra: ExtraPayloads,
        concealed: bool,
        entry: Option<ClipboardEntryId>,
    ) -> Self {
        Self {
            offers_hint: concealed,
            text,
            extra,
            concealed,
            entry,
            encoded: Vec::new(),
        }
    }

    fn same_extra_mimes(&self, other: &ExtraPayloads) -> bool {
        self.extra.len() == other.len()
            && self
                .extra
                .iter()
                .zip(other.iter())
                .all(|((a, _), (b, _))| a == b)
    }

    /// Answer with `text` and `extra` from now on, a write `concealed` or not,
    /// which makes `entry` when it expires.
    fn replace(
        &mut self,
        text: Arc<str>,
        extra: ExtraPayloads,
        concealed: bool,
        entry: Option<ClipboardEntryId>,
    ) {
        self.text = text;
        self.extra = extra;
        self.concealed = concealed;
        self.entry = entry;
        self.encoded.clear();
    }

    /// Whether the source can answer a write `concealed` or not: a concealed
    /// one only while it offers the hint, or a clipboard manager would take
    /// it for an ordinary one.
    fn carries(&self, concealed: bool) -> bool {
        self.offers_hint || !concealed
    }

    /// What a `send` of `mime` answers: the text in that form, any extra
    /// payload offered under `mime`, the hint's value while the write it
    /// answers with is concealed, or `None` for a type not offered.
    fn answer(&mut self, mime: &str) -> Option<Arc<[u8]>> {
        if mime == CONCEALED_HINT {
            return (self.offers_hint && self.concealed)
                .then(|| Arc::<[u8]>::from(CONCEALED_HINT_VALUE));
        }
        if let Some((_, bytes)) = self.extra.iter().find(|(m, _)| m == mime) {
            return Some(Arc::clone(bytes));
        }
        TextForm::named(mime).map(|form| self.bytes(form))
    }

    /// The text in `form`.
    fn bytes(&mut self, form: TextForm) -> Arc<[u8]> {
        if let Some((_, bytes)) = self.encoded.iter().find(|(held, _)| *held == form) {
            return Arc::clone(bytes);
        }
        let bytes: Arc<[u8]> = form.encode(&self.text).into();
        self.encoded.push((form, Arc::clone(&bytes)));
        bytes
    }
}

// ---- The dispatch of the clipboard's objects on the owner's queue: each
// records what the compositor said, and runs no handler.

impl Dispatch<WlDataSource, SourceData> for WaylandState {
    fn event(
        wayland: &mut Self,
        source: &WlDataSource,
        event: wl_data_source::Event,
        _: &SourceData,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let clipboard = clipboard_of(wayland);
        match event {
            wl_data_source::Event::Send { mime_type, fd } => {
                let Some(clipboard) = clipboard else {
                    return;
                };
                // A form the source did not offer, or a source the clipboard
                // no longer holds, is answered with nothing: dropping the
                // descriptor ends the reader's read.
                let bytes = {
                    let mut state = clipboard.shared.state.borrow_mut();
                    state
                        .owned
                        .find_mut(|owned| owned.holds_source(source))
                        .and_then(|owned| {
                            owned
                                .source
                                .iter_mut()
                                .chain(&mut owned.superseded)
                                .find(|held| held.source == *source)
                                .and_then(|held| held.content.answer(&mime_type))
                        })
                };
                let Some(bytes) = bytes else {
                    return;
                };
                let Some(permit) = clipboard.shared.writers.permit() else {
                    tracing::debug!("a clipboard request past {MAX_WRITERS} at once was refused");
                    return;
                };
                let spawned = std::thread::Builder::new()
                    .name("flui-wayland-clipboard".to_owned())
                    .spawn(move || {
                        pipe::write(fd, &bytes, Instant::now() + TRANSFER_TIMEOUT);
                        drop(permit);
                    });
                if let Err(error) = spawned {
                    tracing::warn!(%error, "no thread for a clipboard write");
                }
            }
            wl_data_source::Event::Cancelled => {
                let dropped = clipboard.and_then(|clipboard| {
                    let mut state = clipboard.shared.state.borrow_mut();
                    // A superseded source cancelled: the compositor took
                    // the one set over it, which goes on.
                    if let Some(held) = state.owned.find_mut(|owned| owned.supersedes(source)) {
                        let at = held
                            .superseded
                            .iter()
                            .position(|held| held.source == *source)?;
                        Some(vec![held.superseded.remove(at)])
                    } else {
                        // Only this source's seat lost its selection, and the
                        // sources it superseded go with it.
                        let lost = state.owned.remove(|owned| {
                            owned
                                .source
                                .as_ref()
                                .is_some_and(|held| held.source == *source)
                        })?;
                        Some(lost.source.into_iter().chain(lost.superseded).collect())
                    }
                });
                // Destroyed with the clipboard's state let go of. After the
                // clipboard's release the source is still the protocol's to
                // destroy.
                match dropped {
                    Some(dropped) => dropped.into_iter().for_each(HeldSource::destroy),
                    None => source.destroy(),
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WlCallback, SelectionCheck> for WaylandState {
    fn event(
        wayland: &mut Self,
        _: &WlCallback,
        event: wl_callback::Event,
        check: &SelectionCheck,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let wl_callback::Event::Done { .. } = event else {
            return;
        };
        let Some(clipboard) = clipboard_of(wayland) else {
            return;
        };
        // Still superseded once the compositor has handled the `set_selection`:
        // it kept this source and dropped every one set over it, which no
        // event reports. The selection's text is what the kept source
        // answers: a concealed write it cannot carry was not put on the
        // clipboard.
        let settled = (|| {
            let mut state = clipboard.shared.state.borrow_mut();
            let held = state
                .owned
                .find_mut(|owned| owned.supersedes(&check.superseded))?;
            let at = held
                .superseded
                .iter()
                .position(|held| held.source == check.superseded)?;
            let mut sources = std::mem::take(&mut held.superseded);
            let kept = sources.remove(at);
            let dropped_write = !Arc::ptr_eq(&kept.content.text, &held.text);
            held.text = Arc::clone(&kept.content.text);
            held.entry = kept.content.entry;
            let replaced = held.source.replace(kept);
            Some((
                sources
                    .into_iter()
                    .chain(replaced)
                    .collect::<Vec<HeldSource>>(),
                dropped_write,
            ))
        })();
        let Some((dropped, dropped_write)) = settled else {
            return;
        };
        dropped.into_iter().for_each(HeldSource::destroy);
        // The subscriber runs with the clipboard's state let go.
        if dropped_write {
            tracing::warn!(
                target: "flui.clipboard.wayland",
                "the compositor kept the selection set earlier under this input: the concealed \
                 write made since was not put on the clipboard"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A write answers `Ok` only where the clipboard serves what it asked,
    /// and one no device can take is kept for the application rather than
    /// refused: a concealed write under the serial of a plain selection
    /// whose new source could not be set is kept, never served unmarked by
    /// the plain source, and a write on a seat with no data device, or under
    /// a compositor with no data device manager, is kept too.
    #[test]
    fn a_write_answers_ok_only_where_the_clipboard_serves_it() {
        use WriteEffect::*;
        for (held_hint, concealed, fresh_set, effect) in [
            (Some(false), false, false, ReplaceInPlace),
            (Some(true), true, false, ReplaceInPlace),
            (Some(false), true, true, SetOver),
            (Some(false), true, false, KeepForApplication),
            (Some(true), false, true, SetOver),
            (Some(true), false, false, ReplaceInPlace),
            (None, false, true, SetFresh),
            (None, true, true, SetFresh),
            (None, false, false, KeepForApplication),
            (None, true, false, KeepForApplication),
        ] {
            assert_eq!(
                write_effect(true, held_hint, concealed, fresh_set),
                effect,
                "{held_hint:?} {concealed} {fresh_set}"
            );
        }
        // With no input in focus, whatever else holds, the write is refused
        // `Unavailable` and nothing is kept: the window that holds the
        // keyboard again has a serial, and a selection another client set
        // meanwhile is what a paste reads.
        for (held_hint, concealed) in [(None, false), (None, true), (Some(false), true)] {
            assert_eq!(
                write_effect(false, held_hint, concealed, false),
                Refuse(ClipboardError::Unavailable)
            );
        }
    }

    /// A read asks for the text form [`TextForm::preferred`] picks, under the
    /// spelling the owner offered first, whatever else it offers.
    #[test]
    fn a_read_asks_for_the_spelling_offered_first() {
        let mut data = OfferTold::default();
        for mime in [
            "image/png",
            "UTF8_STRING",
            "text/plain;charset=UTF-8",
            "text/plain;charset=utf-8",
        ] {
            data.offer(mime.to_owned());
        }
        assert_eq!(
            preferred(&data),
            Some((TextForm::PlainUtf8, "text/plain;charset=UTF-8".to_owned()))
        );
        assert_eq!(preferred(&OfferTold::default()), None);
    }

    /// A concealed write offers KDE's password-manager hint beside its text
    /// and answers it `secret`; an ordinary write offers and answers neither
    /// (ADR-0152 §6).
    #[test]
    fn a_concealed_source_offers_and_answers_the_hint() {
        for concealed in [false, true] {
            let offers = offered(concealed).collect::<Vec<&str>>();
            assert_eq!(offers.contains(&CONCEALED_HINT), concealed, "{concealed}");
            let mut data =
                SourceContent::new(Arc::<str>::from("hunter2"), Arc::from([]), concealed, None);
            assert_eq!(
                data.answer(CONCEALED_HINT).as_deref(),
                concealed.then_some(CONCEALED_HINT_VALUE),
                "{concealed}"
            );
            assert_eq!(
                data.answer("text/plain;charset=utf-8").as_deref(),
                Some(&b"hunter2"[..]),
                "{concealed}"
            );
        }
    }

    /// A source changed in place answers the new text in every form, and the
    /// hint only while it offers it and the write it answers is concealed.
    #[test]
    fn a_source_changed_in_place_answers_the_new_write() {
        for (offered_hint, concealed) in
            [(false, false), (false, true), (true, false), (true, true)]
        {
            let mut data =
                SourceContent::new(Arc::<str>::from("first"), Arc::from([]), offered_hint, None);
            assert_eq!(data.answer("UTF8_STRING").as_deref(), Some(&b"first"[..]));
            data.replace(Arc::<str>::from("second"), Arc::from([]), concealed, None);
            let row = format!("offered {offered_hint}, concealed {concealed}");
            assert_eq!(
                data.answer("UTF8_STRING").as_deref(),
                Some(&b"second"[..]),
                "{row}"
            );
            assert_eq!(
                data.answer(CONCEALED_HINT).as_deref(),
                (offered_hint && concealed).then_some(CONCEALED_HINT_VALUE),
                "{row}"
            );
            assert_eq!(data.carries(concealed), offered_hint || !concealed, "{row}");
        }
    }
}
