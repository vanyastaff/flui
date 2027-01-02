//! What the clipboard's handle and its thread say to each other: the
//! commands the handle sends, each with the answer it owes, and the
//! [`Notice`] the thread leaves for the owner's loop.

use flui_foundation::sync::CrossThreadMutex;
use flui_platform::{
    ClipboardAsk, ClipboardError, ClipboardFormat, ClipboardWrite, capability::Resolver,
    transfer::TransferPayload,
};
use std::sync::Arc;

use crate::host::{ExpiredClear, ExpiredEntry, text_read_as_payload};

/// One of the two selections the thread speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Name {
    /// `CLIPBOARD`, which a copy writes.
    Clipboard,
    /// `PRIMARY`, the text selected last.
    Primary,
}

/// An offer of the application's primary selection, numbered by the owner
/// thread in the order it made them, from 1.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Generation(u64);

impl Generation {
    /// The offer after this one.
    pub(super) fn next(self) -> Self {
        Self(
            self.0
                .checked_add(1)
                .expect("BUG: an application makes fewer than 2^64 offers"),
        )
    }
}

/// What the handle asks of the thread.
pub(super) enum Command {
    /// Own the clipboard with this write, and answer whether it owned.
    Write(ClipboardWrite, PendingReply<()>),
    /// Own the primary selection with the application's offer, whose text
    /// the owner thread answers.
    Offer(Generation),
    /// Let go of the primary selection if this offer holds it.
    Withdraw(Generation),
    /// The owner thread's text for an offer the thread asked about; `None`
    /// when the offer is no longer the application's or holds no text.
    Answer(Generation, Option<String>),
    /// Answer the reader with what the selection holds.
    Read(Name, Reader),
    /// Let go of the clipboard if it still holds this expiring entry, once
    /// the write asked before it owned or failed (ADR-0363).
    ClearExpired(ExpiredEntry, OwedClear),
    /// Let go of everything and end.
    Stop,
}

/// The answer a read or write command owes its handle. The thread takes the
/// resolver to settle; a command that drops untaken (sent to a thread that
/// has ended, or left in its queue as it ends) answers
/// [`ClipboardError::Gone`], so no exit leaves it without a typed answer.
pub(super) struct PendingReply<V: 'static>(Option<Resolver<Result<V, ClipboardError>>>);

impl<V: 'static> PendingReply<V> {
    /// The answer `resolver` owes.
    pub(super) fn new(resolver: Resolver<Result<V, ClipboardError>>) -> Self {
        Self(Some(resolver))
    }

    /// The resolver, which the thread settles from here.
    pub(super) fn take(mut self) -> Resolver<Result<V, ClipboardError>> {
        self.0
            .take()
            .expect("BUG: an owed answer is taken once, as its command is carried out")
    }
}

impl<V: 'static> Drop for PendingReply<V> {
    fn drop(&mut self) {
        if let Some(resolver) = self.0.take() {
            // A retired owner has nobody left to answer.
            let _ = resolver.resolve(Err(ClipboardError::Gone));
        }
    }
}

/// The answer a conditional clear owes its handle: taken to settle, or
/// [`ExpiredClear::Failed`] with [`ClipboardError::Gone`] when the command
/// drops untaken, as [`PendingReply`] does for a read or write.
pub(super) struct OwedClear(Option<Resolver<ExpiredClear>>);

impl OwedClear {
    /// The answer `resolver` owes.
    pub(super) fn new(resolver: Resolver<ExpiredClear>) -> Self {
        Self(Some(resolver))
    }

    /// Settle with `cleared`. A retired owner has nobody left to answer.
    pub(super) fn settle(mut self, cleared: ExpiredClear) {
        if let Some(resolver) = self.0.take() {
            let _ = resolver.resolve(cleared);
        }
    }
}

impl Drop for OwedClear {
    fn drop(&mut self) {
        if let Some(resolver) = self.0.take() {
            // A retired owner has nobody left to answer.
            let _ = resolver.resolve(ExpiredClear::Failed(ClipboardError::Gone));
        }
    }
}

/// Who reads a selection, answered with what the read found.
pub(super) enum Reader {
    /// A plain-text read.
    Text(PendingReply<Option<Arc<str>>>),
    /// A read by format, which takes no more bytes than its ask says.
    Payload(PendingReply<Option<TransferPayload>>, ClipboardAsk),
}

/// What a read asks the selection for: readers that want the same share one
/// read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Want {
    /// The text, whatever limit each reader puts on it.
    Text,
    /// The first of the ask's formats the selection holds.
    Formats(ClipboardAsk),
}

/// What a read found: `Ok(None)` when the selection holds nothing asked for.
pub(super) type Found = Result<Option<SelectionReply>, ClipboardError>;

/// What a selection held of what a read asked for.
#[derive(Debug, Clone)]
pub(super) enum SelectionReply {
    /// Its text, one copy for every reader.
    Text(Arc<str>),
    /// Another format, already within the limit of the ask it answers.
    Payload(TransferPayload),
}

impl Reader {
    /// What this reader asks the selection for.
    pub(super) fn want(&self) -> Want {
        match self {
            Self::Payload(_, ask) if ask.formats() != [ClipboardFormat::Text] => {
                Want::Formats(ask.clone())
            }
            Self::Text(_) | Self::Payload(..) => Want::Text,
        }
    }

    /// Answer with `found`. A retired owner has nobody left to answer.
    pub(super) fn settle(self, found: Found) {
        match self {
            Self::Text(answer) => {
                let text = found.map(|selection_reply| match selection_reply {
                    Some(SelectionReply::Text(text)) => Some(text),
                    Some(SelectionReply::Payload(_)) | None => None,
                });
                let _ = answer.take().resolve(text);
            }
            Self::Payload(answer, ask) => {
                let payload = match found {
                    Ok(Some(SelectionReply::Text(text))) => {
                        text_read_as_payload(Ok(Some(text)), ask.limits())
                    }
                    Ok(Some(SelectionReply::Payload(payload))) => Ok(Some(payload)),
                    Ok(None) => Ok(None),
                    Err(error) => Err(error),
                };
                let _ = answer.take().resolve(payload);
            }
        }
    }
}

/// What the thread tells the owner thread about its primary selection, and
/// the wake that has the owner's loop read it.
pub(super) struct Notice {
    state: CrossThreadMutex<NoticeState>,
    wake: Box<dyn Fn() + Send + Sync>,
}

#[derive(Default)]
struct NoticeState {
    /// The offer whose text a requestor waits for.
    asked: Option<Generation>,
    /// The newest offer another client took the selection from, or that
    /// never became the selection.
    lost: Generation,
    /// The thread ended: its connection closed, and with it every
    /// selection it owned, so no offer is the selection any more.
    ended: bool,
}

impl Notice {
    /// A notice that calls `wake` for the owner's loop to read it.
    pub(super) fn new(wake: Box<dyn Fn() + Send + Sync>) -> Self {
        Self {
            state: CrossThreadMutex::new(NoticeState::default()),
            wake,
        }
    }

    /// A requestor waits for `offer`'s text.
    pub(super) fn ask(&self, offer: Generation) {
        self.state.lock().asked = Some(offer);
        (self.wake)();
    }

    /// `offer` is not the selection any more.
    pub(super) fn lose(&self, offer: Generation) {
        {
            let mut state = self.state.lock();
            state.lost = state.lost.max(offer);
        }
        (self.wake)();
    }

    /// The thread ended: no offer, made or to come, is the selection.
    pub(super) fn end(&self) {
        {
            let mut state = self.state.lock();
            state.ended = true;
            state.asked = None;
        }
        (self.wake)();
    }

    /// The offer a requestor waits for, once.
    pub(super) fn take_asked(&self) -> Option<Generation> {
        self.state.lock().asked.take()
    }

    /// Whether `offer` may still be the selection: no client took it, and
    /// the thread that owns it still runs.
    pub(super) fn holds(&self, offer: Generation) -> bool {
        let state = self.state.lock();
        !state.ended && offer > state.lost
    }
}
