//! Exact-contact logical routing capture (ADR-0164).

use std::{
    cell::{Cell, RefCell},
    fmt,
    rc::{Rc, Weak},
};

use flui_platform::{PlatformWindow, input::pointer::PointerSource};

use super::PointerTarget;

/// Why a pointer dispatch could not acquire explicit capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PointerCaptureError {
    /// Only a Down callback may acquire capture.
    #[error("pointer capture requires a Down dispatch")]
    NotDown,
    /// This dispatch carries no admitted contact route.
    #[error("pointer dispatch has no capture authority")]
    Unavailable,
    /// An earlier target already claimed this Down transaction.
    #[error("pointer capture has already been claimed")]
    AlreadyClaimed,
    /// This contact ended or was replaced by a newer Down.
    #[error("pointer capture contact is stale")]
    StaleSequence,
    /// The presentation that owned the contact has closed.
    #[error("pointer capture owner is closed")]
    ClosedOwner,
}

#[derive(Clone)]
enum CaptureStatus {
    Unclaimed,
    Claimed(PointerTarget),
    Released(PointerTarget),
    Ended(Option<PointerTarget>),
    Closed(Option<PointerTarget>),
}

/// One binding-admitted generation. All fields are framework-owned values;
/// releasing a token never retires a handler or invokes an event callback.
pub(crate) struct ContactCapture {
    pointer: PointerSource,
    sequence: u64,
    status: RefCell<CaptureStatus>,
    deliveries: Cell<usize>,
    wake: Option<Weak<dyn PlatformWindow>>,
    /// The target feeding the arena member that won the continuing contact
    /// (ADR-0208 rule 5). Later packets reach it alone.
    owner: RefCell<Option<PointerTarget>>,
    /// One `Cancel(Claimed)` owed to every other target of the route.
    claim_debt: Cell<bool>,
}

/// The route target that fed one arena admission: the contact it belongs to
/// and the entry whose handler admitted the member.
#[derive(Clone)]
pub(crate) struct ContactFeeder {
    contact: Weak<ContactCapture>,
    target: PointerTarget,
}

impl ContactFeeder {
    /// The arena gave the continuing contact to the member this target feeds.
    pub(crate) fn hand_off(&self) {
        if let Some(contact) = self.contact.upgrade() {
            contact.hand_off(self.target.clone());
        }
    }
}

impl ContactCapture {
    pub(crate) fn new(
        pointer: PointerSource,
        sequence: u64,
        wake: Option<Weak<dyn PlatformWindow>>,
    ) -> Rc<Self> {
        Rc::new(Self {
            pointer,
            sequence,
            status: RefCell::new(CaptureStatus::Unclaimed),
            deliveries: Cell::new(0),
            wake,
            owner: RefCell::new(None),
            claim_debt: Cell::new(false),
        })
    }

    pub(crate) fn target(&self) -> Option<PointerTarget> {
        match &*self.status.borrow() {
            CaptureStatus::Unclaimed => None,
            CaptureStatus::Claimed(target) | CaptureStatus::Released(target) => {
                Some(target.clone())
            }
            CaptureStatus::Ended(target) | CaptureStatus::Closed(target) => target.clone(),
        }
    }

    /// The one target later packets reach: the explicit capture, else the
    /// target feeding the arena's winner.
    pub(crate) fn delivery_target(&self) -> Option<PointerTarget> {
        self.target().or_else(|| self.owner.borrow().clone())
    }

    /// Record the winner's feeding target once, while no explicit capture
    /// already restricts delivery and the contact continues. Commits the
    /// `Cancel(Claimed)` debt before any callback can run.
    fn hand_off(&self, target: PointerTarget) {
        if matches!(*self.status.borrow(), CaptureStatus::Unclaimed)
            && self.owner.borrow().is_none()
        {
            *self.owner.borrow_mut() = Some(target);
            self.claim_debt.set(true);
        }
    }

    /// Take the owed `Cancel(Claimed)`, naming the target it skips.
    pub(crate) fn take_claim_debt(&self) -> Option<PointerTarget> {
        if self.claim_debt.replace(false) {
            self.owner.borrow().clone()
        } else {
            None
        }
    }

    pub(crate) fn owes_claim(&self) -> bool {
        self.claim_debt.get()
    }

    pub(crate) fn release_requested(&self) -> bool {
        matches!(*self.status.borrow(), CaptureStatus::Released(_))
    }

    pub(crate) fn is_delivering(&self) -> bool {
        self.deliveries.get() != 0
    }

    pub(crate) fn begin_delivery(&self) -> CaptureDelivery<'_> {
        let deliveries = self
            .deliveries
            .get()
            .checked_add(1)
            .expect("BUG: pointer capture delivery depth exhausted");
        self.deliveries.set(deliveries);
        CaptureDelivery(self)
    }

    pub(crate) fn end(&self) {
        let target = self.target();
        *self.status.borrow_mut() = CaptureStatus::Ended(target);
    }

    pub(crate) fn close(&self) {
        let target = self.target();
        *self.status.borrow_mut() = CaptureStatus::Closed(target);
    }

    fn claim(
        self: &Rc<Self>,
        pointer: PointerSource,
        target: PointerTarget,
    ) -> Result<PointerCapture, PointerCaptureError> {
        if pointer != self.pointer {
            return Err(PointerCaptureError::StaleSequence);
        }
        let mut status = self.status.borrow_mut();
        match &*status {
            CaptureStatus::Unclaimed => {
                *status = CaptureStatus::Claimed(target.clone());
                // Explicit capture takes priority over any earlier arena
                // hand-off on the same Down, so no `Cancel(Claimed)` is owed.
                *self.owner.borrow_mut() = None;
                self.claim_debt.set(false);
                Ok(PointerCapture {
                    contact: Rc::downgrade(self),
                    pointer,
                    sequence: self.sequence,
                    target,
                })
            }
            CaptureStatus::Claimed(_) | CaptureStatus::Released(_) => {
                Err(PointerCaptureError::AlreadyClaimed)
            }
            CaptureStatus::Ended(_) => Err(PointerCaptureError::StaleSequence),
            CaptureStatus::Closed(_) => Err(PointerCaptureError::ClosedOwner),
        }
    }

    fn release(&self, pointer: PointerSource, sequence: u64, target: PointerTarget) {
        if pointer != self.pointer || sequence != self.sequence {
            return;
        }
        {
            // Debt is committed before platform code can reenter or fail. There
            // is no contact-map borrow and no handler ownership in this state.
            let mut status = self.status.borrow_mut();
            if !matches!(&*status, CaptureStatus::Claimed(current) if *current == target) {
                return;
            }
            *status = CaptureStatus::Released(target);
        }
        let Some(window) = self.wake.as_ref().and_then(Weak::upgrade) else {
            return;
        };
        let mut failure = crate::close::ClosePanic::new();
        failure.invoke(|| window.request_redraw());
        failure.retire(window);
        failure.finish();
    }
}

pub(crate) struct CaptureDelivery<'a>(&'a ContactCapture);

impl Drop for CaptureDelivery<'_> {
    fn drop(&mut self) {
        self.0.deliveries.set(self.0.deliveries.get() - 1);
    }
}

#[derive(Clone, Copy)]
pub(crate) struct CaptureRequest<'a> {
    pub(crate) contact: &'a Rc<ContactCapture>,
    pub(crate) target: &'a PointerTarget,
}

impl CaptureRequest<'_> {
    pub(crate) fn claim(
        self,
        pointer: PointerSource,
    ) -> Result<PointerCapture, PointerCaptureError> {
        self.contact.claim(pointer, self.target.clone())
    }

    pub(crate) fn feeder(self) -> ContactFeeder {
        ContactFeeder {
            contact: Rc::downgrade(self.contact),
            target: self.target.clone(),
        }
    }
}

impl fmt::Debug for CaptureRequest<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CaptureRequest").finish_non_exhaustive()
    }
}

/// Exclusive logical delivery to the target that claimed a contact's Down.
///
/// Retain the token for as long as that target should receive the contact.
/// Dropping it, or calling [`Self::release`], commits one
/// `Cancel(CaptureLost)` for delivery on the owner's next input entry or
/// frame. Already accepted motion is delivered before that cancellation;
/// release invokes no event callbacks inline. Native Up/Cancel, replacement
/// Down, and owner close make an older token inert.
///
/// The token is owner-affine and weak: it cannot keep its presentation alive.
/// This controls framework routing; existing native automatic capture is
/// managed by the platform backend.
#[must_use = "retain the capture token until the contact should be released"]
pub struct PointerCapture {
    contact: Weak<ContactCapture>,
    pointer: PointerSource,
    sequence: u64,
    target: PointerTarget,
}

impl PointerCapture {
    /// Release this capture through the same deferred cancellation as Drop.
    pub fn release(self) {
        drop(self);
    }
}

impl fmt::Debug for PointerCapture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PointerCapture").finish_non_exhaustive()
    }
}

impl Drop for PointerCapture {
    fn drop(&mut self) {
        if let Some(contact) = self.contact.upgrade() {
            contact.release(self.pointer, self.sequence, self.target.clone());
        }
    }
}
