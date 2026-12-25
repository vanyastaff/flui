//! Text longer than one request, written `INCR`, and what the thread hears
//! of the windows that wait on it.
//!
//! The property says how much is coming, and each time the requestor deletes
//! it the next chunk is written, a zero-length one last. At most
//! [`MAX_TRANSFERS`] such transfers run at once, each given
//! [`TRANSFER_TIMEOUT`] between chunks, and one starts only once the
//! requestor's property deletions are heard ([`DeletionsHeard`]).
//!
//! A requestor that waits past the step that heard it is heard until nothing
//! waits on it, its selection checked. One already gone when the thread
//! starts to hear it is not answered; one the server will not let the thread
//! hear for another reason, or does not answer about in time, is refused
//! ([`NotHeard`]).

use std::sync::Arc;

use web_time::Instant;
use x11rb::connection::Connection as _;
use x11rb::errors::ReplyOrIdError;
use x11rb::protocol::ErrorKind;
use x11rb::protocol::xproto::{
    self, ChangeWindowAttributesAux, ConnectionExt as _, EventMask, PropMode,
};
use x11rb::wrapper::ConnectionExt as _;
use x11rb::x11_utils::X11Error;

use super::super::connection::{Replied, checked};
use super::hand_over::SAVED_TARGETS;
use super::{Phase, Selections};
use crate::clipboard::text::TextForm;
use crate::host::{MAX_TEXT, MAX_TRANSFERS, TRANSFER_TIMEOUT};

/// The most bytes of text the `INCR` writes hold at once, each shared text
/// counted once: room for the text owned now and one an ended ownership
/// left, which a transfer keeps writing (ICCCM §2.2). Each encodes its form
/// a chunk at a time, so the texts are all it holds.
const TRANSFER_BUDGET: usize = 2 * MAX_TEXT;

/// What the thread hears of a requestor's window while a transfer writes to
/// it: the deletions of its property, each asking for the next chunk, and
/// its end.
pub(super) fn transfer_events() -> EventMask {
    EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY
}

/// An `INCR` write: the requestor's property, filled a chunk at a time.
pub(super) struct Transfer {
    pub(super) requestor: xproto::Window,
    pub(super) property: xproto::Atom,
    pub(super) kind: xproto::Atom,
    pub(super) form: TextForm,
    pub(super) text: Arc<str>,
    /// The byte of `text` the next chunk starts at.
    pub(super) written: usize,
    /// Whether the zero-length chunk that ends it is written.
    pub(super) ended: bool,
    pub(super) deadline: Instant,
}

/// Why an `INCR` transfer did not start; its requestor is refused.
#[derive(Debug, Clone, Copy)]
pub(super) enum TransferRefused {
    /// [`MAX_TRANSFERS`] transfers run, or as the text goes to the clipboard
    /// manager, [`SAVED_TARGETS`] of its own.
    Writers,
    /// The text would take the transfers past [`TRANSFER_BUDGET`].
    Budget,
    /// The length does not fit the header's 32 bits.
    Length,
    /// The thread ends, and the transfer would not outlive its connection.
    Closing,
}

/// Proof that the thread hears a requestor window's property deletions,
/// which ask for an `INCR` transfer's chunks, and its end: made only where
/// the server took that selection ([`Selections::watch_deletions`]), so a
/// transfer starts on no window that cannot answer it. The window is the
/// request's that holds the proof.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct DeletionsHeard(());

/// Why the thread does not hear a requestor's window, which anything that
/// waits on the requestor needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NotHeard {
    /// The window is gone (`BadWindow`): its request is never answered.
    Gone,
    /// The server refused otherwise (an allocation failure, a security
    /// policy) or did not answer in time, or the thread stops and did not
    /// ask: the requestor is there and waits, so it is refused.
    Refused,
}

impl NotHeard {
    /// What selecting on the requestor's window came to, as [`checked`]
    /// tells it: `Ok` when the thread hears it.
    pub(super) fn of(selected: Replied<Result<(), X11Error>>) -> Result<(), Self> {
        match selected {
            Replied::Reply(Ok(())) => Ok(()),
            Replied::Reply(Err(error)) => Err(Self::by(&error)),
            Replied::Late | Replied::Stopping => Err(Self::Refused),
        }
    }

    /// What the server's refusal of a request on the requestor's window says
    /// of the window.
    pub(super) fn by(error: &X11Error) -> Self {
        if error.error_kind == ErrorKind::Window {
            Self::Gone
        } else {
            Self::Refused
        }
    }
}

impl Selections {
    /// Start an `INCR` transfer of `text` in `form`, `len` bytes of it, into
    /// `requestor`'s `property`, its chunks encoded as they are written;
    /// `_heard` proves the requestor's deletions, which ask for them, are
    /// heard.
    pub(super) fn start_transfer(
        &mut self,
        requestor: xproto::Window,
        property: xproto::Atom,
        form: TextForm,
        text: Arc<str>,
        len: usize,
        _heard: DeletionsHeard,
    ) -> Result<Result<(), TransferRefused>, ReplyOrIdError> {
        if !self.transfers_to(requestor) {
            return Ok(Err(TransferRefused::Closing));
        }
        self.transfers
            .retain(|transfer| transfer.requestor != requestor || transfer.property != property);
        if let Phase::HandingOver(hand_over) = self.phase {
            // The other transfers end with the connection, so they keep the
            // clipboard manager out of nothing, and the text it reads is held
            // whether it does or not.
            let saving = self
                .transfers
                .iter()
                .filter(|transfer| self.is_client_of(transfer.requestor, hand_over.manager))
                .count();
            if saving >= SAVED_TARGETS {
                return Ok(Err(TransferRefused::Writers));
            }
        } else if self.transfers.len() >= MAX_TRANSFERS {
            return Ok(Err(TransferRefused::Writers));
        } else if !self.within_budget(&text) {
            return Ok(Err(TransferRefused::Budget));
        }
        let Ok(size) = u32::try_from(len) else {
            return Ok(Err(TransferRefused::Length));
        };
        self.connection.change_property32(
            PropMode::REPLACE,
            requestor,
            property,
            self.atoms.incr,
            &[size],
        )?;
        self.transfers.push(Transfer {
            requestor,
            property,
            kind: self.atoms.form(form),
            form,
            text,
            written: 0,
            ended: false,
            deadline: Instant::now() + TRANSFER_TIMEOUT,
        });
        Ok(Ok(()))
    }

    /// Whether a transfer into `requestor`'s window would outlive it: any while
    /// the thread serves, the clipboard manager's own as the text goes to it,
    /// none once it closes.
    pub(super) fn transfers_to(&self, requestor: xproto::Window) -> bool {
        match self.phase {
            Phase::Serving => true,
            Phase::HandingOver(hand_over) => self.is_client_of(requestor, hand_over.manager),
            Phase::Closing => false,
        }
    }

    /// Whether the client that made window `other` made `window`: the ids of
    /// one client share the bits above the ones it numbers.
    pub(super) fn is_client_of(&self, window: xproto::Window, other: xproto::Window) -> bool {
        let client = !self.connection.setup().resource_id_mask;
        window & client == other & client
    }

    /// A requestor deleted `property`: write the next chunk of its transfer,
    /// or end it after the zero-length one.
    pub(super) fn write_chunk(
        &mut self,
        requestor: xproto::Window,
        property: xproto::Atom,
    ) -> Result<(), ReplyOrIdError> {
        let Some(at) = self
            .transfers
            .iter()
            .position(|transfer| transfer.requestor == requestor && transfer.property == property)
        else {
            return Ok(());
        };
        self.read_by(requestor);
        let transfer = &mut self.transfers[at];
        if transfer.ended {
            self.transfers.swap_remove(at);
            self.release(requestor, transfer_events())?;
            return Ok(());
        }
        let (chunk, next) =
            transfer
                .form
                .encode_chunk(&transfer.text, transfer.written, self.chunk);
        transfer.ended = chunk.is_empty();
        transfer.written = next;
        transfer.deadline = Instant::now() + TRANSFER_TIMEOUT;
        self.connection.change_property8(
            PropMode::REPLACE,
            requestor,
            property,
            transfer.kind,
            &chunk,
        )?;
        Ok(())
    }

    /// Whether a transfer of `text` may start. A transfer goes on after the
    /// ownership whose text it writes ends (ICCCM §2.2), so what the
    /// transfers hold is bounded when each starts: [`TRANSFER_BUDGET`] bytes
    /// in all, each shared text counted once.
    fn within_budget(&self, text: &Arc<str>) -> bool {
        let mut held: Vec<&Arc<str>> = Vec::new();
        for transfer in &self.transfers {
            if !held.iter().any(|kept| Arc::ptr_eq(kept, &transfer.text)) {
                held.push(&transfer.text);
            }
        }
        if held.iter().any(|kept| Arc::ptr_eq(kept, text)) {
            return true;
        }
        let total: usize = held.iter().map(|kept| kept.len()).sum();
        total.saturating_add(text.len()) <= TRANSFER_BUDGET
    }

    /// What the thread needs to hear of `requestor`'s window for what waits
    /// on it: its end while a request waits on the owner thread or for its
    /// answer to be written, and its property deletions too while a transfer
    /// writes to it. X keeps one event mask per client and window, a later
    /// selection replacing the earlier, so the mask selected is always this,
    /// moved as it changes ([`Self::watch_deletions`], [`Self::release`]).
    pub(super) fn needs(&self, requestor: xproto::Window) -> EventMask {
        let transfers = self
            .transfers
            .iter()
            .any(|transfer| transfer.requestor == requestor)
            || self
                .pending
                .iter()
                .any(|request| request.event.requestor == requestor && request.transfers());
        if transfers {
            return transfer_events();
        }
        let waits = self
            .asks
            .iter()
            .any(|ask| ask.request.event.requestor == requestor)
            || self
                .pending
                .iter()
                .any(|request| request.event.requestor == requestor);
        if waits {
            EventMask::STRUCTURE_NOTIFY
        } else {
            EventMask::NO_EVENT
        }
    }

    /// Whether the thread hears `requestor`'s window: something waits on it.
    /// The thread's own window is never a requestor ([`Self::request`]).
    pub(super) fn hears(&self, requestor: xproto::Window) -> bool {
        self.needs(requestor) != EventMask::NO_EVENT
    }

    /// Hear `requestor`'s end, for a request about to wait on it, until
    /// nothing does ([`Self::release`]).
    pub(super) fn watch(
        &self,
        requestor: xproto::Window,
    ) -> Result<Result<(), NotHeard>, ReplyOrIdError> {
        if self.hears(requestor) {
            return Ok(Ok(()));
        }
        self.select_checked(requestor, EventMask::STRUCTURE_NOTIFY)
    }

    /// Hear `requestor`'s property deletions as well as its end, for an
    /// `INCR` transfer about to be decided, its selection checked as
    /// [`Self::watch`]'s is: the proof that it took, or why it did not.
    pub(super) fn watch_deletions(
        &self,
        requestor: xproto::Window,
    ) -> Result<Result<DeletionsHeard, NotHeard>, ReplyOrIdError> {
        if self.needs(requestor) == transfer_events() {
            return Ok(Ok(DeletionsHeard(())));
        }
        let heard = self.select_checked(requestor, transfer_events())?;
        Ok(heard.map(|()| DeletionsHeard(())))
    }

    /// Select `mask` on `requestor`'s window and wait, a reply's time at
    /// most, for the server to say it took ([`checked`]). A server that does
    /// not say in time may still carry the selection out later: the mask the
    /// window needs is selected right behind it, so whatever the server
    /// carries out last is that one.
    fn select_checked(
        &self,
        requestor: xproto::Window,
        mask: EventMask,
    ) -> Result<Result<(), NotHeard>, ReplyOrIdError> {
        let cookie = self.connection.change_window_attributes(
            requestor,
            &ChangeWindowAttributesAux::new().event_mask(mask),
        )?;
        let selected = checked(&self.connection, cookie)?;
        if !matches!(selected, Replied::Reply(_)) {
            self.select(requestor, self.needs(requestor))?;
        }
        Ok(NotHeard::of(selected))
    }

    /// Something that waited on `requestor` ended: select what its window
    /// needs now if that is not `before`, nothing once nothing waits on it.
    pub(super) fn release(
        &self,
        requestor: xproto::Window,
        before: EventMask,
    ) -> Result<(), ReplyOrIdError> {
        let now = self.needs(requestor);
        if now != before {
            self.select(requestor, now)?;
        }
        Ok(())
    }

    /// Select `mask` on `requestor`'s window, unchecked: a window gone
    /// meanwhile answers an error event, which the thread ignores.
    fn select(&self, requestor: xproto::Window, mask: EventMask) -> Result<(), ReplyOrIdError> {
        self.connection.change_window_attributes(
            requestor,
            &ChangeWindowAttributesAux::new().event_mask(mask),
        )?;
        Ok(())
    }
}
