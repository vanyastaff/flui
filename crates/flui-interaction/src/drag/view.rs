//! What a drop target sees of a drag: [`DragView`] (ADR-0211 §1, §4).

use std::any::Any;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::task::{Context, Poll};

use flui_platform::transfer::data::{
    DataTransferOffer, DragTransport, TransferActions, TransferError, TransferFormat,
    TransferLimits, TransferPayload, TransferRequest,
};
use flui_platform::transfer::drag::DragSessionKey;

use super::item::SessionData;
use super::requests::{Answer, Pending, Requests};
use crate::events::PointerKind;
use crate::pointer::LocalPayloadId;

/// Where a drag comes from, relative to the target looking at it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "the source's own window, its runtime, another runtime and elsewhere cover every source"
)]
pub enum DragScope {
    /// Started in the target's own window and still running there: no OS
    /// session, no offer.
    Window,
    /// Started in another presentation of the target's runtime, reaching the
    /// target on its source window's capture or through an OS session: the
    /// Rust value is redeemable.
    Runtime,
    /// Started by another runtime of this process: only the serialized
    /// representations are redeemable (ADR-0211 §4).
    OtherRuntime,
    /// Started elsewhere: another process, or any drag not made by FLUI.
    External,
}

/// Which drag a view is of, so a receiver over which several drags hover
/// keeps them apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a drag is a FLUI session or an OS offer that names none"
)]
pub enum DragIdentity {
    /// A session of a FLUI runtime, this one or another.
    Session(DragSessionKey),
    /// An operating-system drag that names no FLUI session.
    Offer(flui_foundation::DataTransferId),
}

/// A drag as one drop target sees it, valid for the callback it is passed to.
///
/// Redeems the Rust value only for [`DragScope::Window`] and
/// [`DragScope::Runtime`]; serialized representations are requested for every
/// scope through [`Self::request`].
pub struct DragView<'a> {
    pub(super) data: Option<&'a SessionData>,
    pub(super) offer: Option<&'a DataTransferOffer>,
    pub(super) key: Option<DragSessionKey>,
    pub(super) scope: DragScope,
    pub(super) allowed: TransferActions,
    pub(super) source: Option<&'a Rc<dyn DragTransport>>,
    /// The receiver looking, and where what it asks is logged; `None` before the drag's tracker
    /// hands the view to one.
    pub(super) asker: Option<(&'a Arc<Requests>, LocalPayloadId)>,
    pub(super) pointer: PointerKind,
}

impl std::fmt::Debug for DragView<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DragView")
            .field("scope", &self.scope)
            .field("allowed", &self.allowed)
            .finish_non_exhaustive()
    }
}

impl<'a> DragView<'a> {
    /// This view, as the receiver `by` sees it.
    pub(super) fn asked_by<'b>(
        &self,
        requests: &'b Arc<Requests>,
        by: LocalPayloadId,
    ) -> DragView<'b>
    where
        'a: 'b,
    {
        DragView {
            asker: Some((requests, by)),
            data: self.data,
            offer: self.offer,
            key: self.key,
            scope: self.scope,
            allowed: self.allowed,
            source: self.source,
            pointer: self.pointer,
        }
    }

    /// Where this drag comes from.
    #[must_use]
    pub fn scope(&self) -> DragScope {
        self.scope
    }

    /// What this target may do with the drag: the source's allowance for the
    /// target's scope, narrowed by what the OS currently permits.
    #[must_use]
    pub fn allowed(&self) -> TransferActions {
        self.allowed
    }

    /// The session's identity, when the drag is FLUI's own.
    #[must_use]
    pub fn session(&self) -> Option<DragSessionKey> {
        self.key
    }

    /// Which drag this is: its session, or else its offer. Every view of a
    /// drag carries one or the other.
    #[must_use]
    pub fn identity(&self) -> Option<DragIdentity> {
        self.key
            .map(DragIdentity::Session)
            .or_else(|| self.offer.map(|offer| DragIdentity::Offer(offer.id())))
    }

    /// The kind of pointer that drags, when this runtime started the drag
    /// (in its window, or back through the OS over another of its windows);
    /// [`PointerKind::Unknown`] for another application's drag, whose pointer
    /// the OS does not name.
    #[must_use]
    pub fn pointer_kind(&self) -> PointerKind {
        self.pointer
    }

    /// The OS offer, for a drag that is one. A window-scope drag mints none.
    #[must_use]
    pub fn offer(&self) -> Option<&'a DataTransferOffer> {
        self.offer
    }

    /// How many items the drag carries, when this target can tell: an in-process
    /// drag knows its items; an offer announces representations, not items.
    #[must_use]
    pub fn item_count(&self) -> Option<usize> {
        self.data.map(SessionData::item_count)
    }

    /// The first item's in-process value of type `T`, if the drag is
    /// redeemable here and carries one.
    ///
    /// A receiver that looks for it as it takes the drop has its data if the drag carries one, and
    /// went without it if not: such a drop is told to its source as failed, unless the receiver was
    /// given something else it asked for. A look while the drag hovers decides nothing.
    #[must_use]
    pub fn value<T: Any>(&self) -> Option<&'a T> {
        let value = self.data.and_then(SessionData::value::<T>);
        self.redeemed(value.is_some());
        value
    }

    /// Every item's in-process value of type `T`, in item order. A look for them as the receiver
    /// takes the drop counts as one for [`value`](Self::value).
    pub fn values<T: Any>(&self) -> impl Iterator<Item = &'a T> + use<'a, T> {
        let data = self.data;
        self.redeemed(data.is_some_and(|data| data.value::<T>().is_some()));
        data.into_iter().flat_map(SessionData::values::<T>)
    }

    /// A receiver that takes the drag's value as it takes the drop has its data (ADR-0312 §4), and
    /// one that looks for a value the drag lacks is left without it as one that asks for an absent
    /// format is. A look while the drag hovers says nothing: what it lends ends with the callback.
    fn redeemed(&self, carries: bool) {
        if let Some((requests, by)) = self.asker {
            requests.looked(by, carries);
        }
    }

    /// The serialized formats the drag offers, in the source's preference order.
    #[must_use]
    pub fn formats(&self) -> Vec<TransferFormat> {
        if let Some(data) = self.data {
            return data.formats();
        }
        self.offer.map_or_default(|offer| {
            offer
                .representations()
                .iter()
                .map(|descriptor| descriptor.format.clone())
                .collect()
        })
    }

    /// Ask for the first representation in `format`. `None` when the drag offers
    /// none. The request is a future the target spawns on its scheduler; the drop
    /// is not concluded with the OS until it resolves or is dropped.
    ///
    /// The fetch resolves with [`TransferError::TooLarge`] for a payload past
    /// `limits` ([`TransferLimits::enforce`]), whether the drag's own items
    /// serialized it or the OS delivered it: a backend that failed to hold the
    /// limit still cannot hand the target more than it asked for.
    #[must_use]
    pub fn request(&self, format: &TransferFormat, limits: TransferLimits) -> Option<DragFetch> {
        // Counted before the transport hears of it: asking may run the owner's messages.
        let awaited = || self.asker.map(|(requests, by)| requests.awaited(by));
        let asked = if let Some(data) = self.data {
            data.find(format).map(|index| {
                let pending = awaited();
                (TransferRequest::ready(data.serialized(index)), pending)
            })
        } else if let (Some(offer), Some(source)) = (self.offer, self.source) {
            offer.find(format).map(|index| {
                let pending = awaited();
                (source.request(offer.id(), index, limits), pending)
            })
        } else {
            None
        };
        let Some((request, pending)) = asked else {
            if let Some((requests, by)) = self.asker {
                requests.looked(by, false);
            }
            return None;
        };
        Some(DragFetch::new(request, limits, pending))
    }
}

/// One outstanding request for a representation of a drag.
///
/// A `Send` future. Dropping it before it resolves cancels the delivery. The
/// runtime concludes the drop with the OS once every request made from it has
/// resolved or been dropped, so a target may fetch after its callback returned.
///
/// A move deletes the source's original, so a drop counts as done only where its target has the
/// data: a request made as it took the drop that fails or is dropped before it resolves tells the
/// source that nothing was taken. So does one of its hover that fails after the drop, one of its
/// hover that it drops after the drop having asked for nothing again, and a target that asked and
/// was given nothing. A request made as it took the drop whose payload is in memory is given then:
/// whether the target polls it makes no difference.
#[must_use = "dropping a DragFetch cancels the request"]
pub struct DragFetch {
    request: TransferRequest,
    // What the target asked for: every payload the request resolves with is
    // held to it.
    limits: TransferLimits,
    // Ended as the request is answered, or let go of with it.
    pending: Option<Pending>,
}

impl DragFetch {
    /// A fetch of `request`. A drop does not wait for the target to poll one made with its answer.
    fn new(request: TransferRequest, limits: TransferLimits, pending: Option<Pending>) -> Self {
        let mut fetch = Self {
            request,
            limits,
            pending,
        };
        let fits = fetch.request.answer().map(
            |answer| matches!(answer, Ok(payload) if limits.enforce(payload.byte_len()).is_ok()),
        );
        match fits {
            Some(true) => fetch.pending = fetch.pending.take().and_then(Pending::in_memory),
            Some(false) => fetch.end(Answer::Refused),
            None => {}
        }
        fetch
    }

    fn end(&mut self, answer: Answer) {
        if let Some(pending) = self.pending.take() {
            pending.end(answer);
        }
    }
}

impl std::fmt::Debug for DragFetch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DragFetch").finish_non_exhaustive()
    }
}

impl Future for DragFetch {
    type Output = Result<TransferPayload, TransferError>;

    fn poll(mut self: Pin<&mut Self>, ctx: &mut Context<'_>) -> Poll<Self::Output> {
        let Poll::Ready(result) = Pin::new(&mut self.request).poll(ctx) else {
            return Poll::Pending;
        };
        let limits = self.limits;
        let result =
            result.and_then(|payload| limits.enforce(payload.byte_len()).map(|()| payload));
        self.end(if result.is_ok() {
            Answer::Given
        } else {
            Answer::Refused
        });
        Poll::Ready(result)
    }
}
