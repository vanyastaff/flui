//! What a session hands the OS when it leaves its window (ADR-0211 §2): the
//! plan at one moment, the terms the plan offers of the drag's data, and the
//! request built from them.

use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::DragSessionId;
use flui_foundation::geometry::Rect;
use flui_platform::input::pointer::PressId;
use flui_platform::transfer::drag::{
    DragError, DragMoment, DragSessionKey, OsDragRequest, OsDragTerms, OsOffer, OsSessionPlan,
    plan_os_session,
};
use flui_platform::transfer::{
    Mime, RepresentationDescriptor, RepresentationIndex, TransferError, TransferPayload,
};

use super::cursor::DragCursor;
use super::item::SessionData;
use super::owner::{OsEnd, Siblings, ViewParts, no_source};
use super::sessions::{DragPhase, DragSessions, Entry, PendingOsDrag, SessionRef, Shared};
use super::tracker::DropTracker;
use crate::close::ClosePanic;

/// A session that needs an OS session now, still in its window.
pub(super) struct EscalationRequest {
    pub(super) pending: PendingOsDrag,
    pub(super) tracker: DropTracker,
    pub(super) parts: ViewParts,
}

/// Decide at `moment` whether the session leaves as an OS session. `None` when
/// it stays, or has left or ended already.
///
/// # Errors
///
/// Terms that cannot be offered refuse the OS session; the drag stays in its
/// window.
pub(super) fn decide(
    shared: &Shared,
    slot: usize,
    id: DragSessionId,
    moment: DragMoment,
    siblings: Siblings,
) -> Result<Option<EscalationRequest>, DragError> {
    let state = shared.borrow();
    let entry = state.entry(slot, id).ok_or(DragError::SessionClosed)?;
    if !matches!(entry.phase, DragPhase::Armed | DragPhase::InWindow { .. }) {
        return Ok(None);
    }
    let Some(plan) = os_plan(&state, entry, moment, siblings)? else {
        return Ok(None);
    };
    let decided = (
        entry.source,
        state.key_of(id),
        Rc::clone(&entry.data),
        entry.press,
        entry.bounds,
        entry.tracker.clone(),
        ViewParts::of_entry(&state, entry),
    );
    drop(state);
    let (presentation, key, data, press, bounds, tracker, parts) = decided;
    let session_offer = SessionOffer::try_new(&plan, key, &data)?;
    let session = SessionRef {
        shared: Rc::downgrade(shared),
        slot,
        id,
    };
    let request = os_request(session_offer, data, press, bounds, session.clone());
    Ok(Some(EscalationRequest {
        pending: PendingOsDrag {
            presentation,
            request,
            session,
        },
        tracker,
        parts,
    }))
}

/// What the OS session `entry` needs at `moment` offers, or `None` when it needs none then.
pub(super) fn os_plan(
    state: &DragSessions,
    entry: &Entry,
    moment: DragMoment,
    siblings: Siblings,
) -> Result<Option<OsSessionPlan>, DragError> {
    // A sibling the session reaches on its own capture needs no OS session.
    let sibling = matches!(siblings, Siblings::ByOs)
        && state
            .presentations
            .iter()
            .any(|surface| surface.presentation != entry.source);
    plan_os_session(
        entry.timing,
        moment,
        entry.reach,
        entry.allowed,
        sibling,
        entry.available,
    )
}

/// What one OS session offers of a drag's data: its terms, and for each of their
/// representations but the identity its position among the drag's own.
pub(super) struct SessionOffer {
    terms: OsDragTerms,
    positions: Vec<usize>,
}

impl SessionOffer {
    /// # Errors
    ///
    /// A transport that cannot carry the representations.
    pub(super) fn try_new(
        plan: &OsSessionPlan,
        key: DragSessionKey,
        data: &SessionData,
    ) -> Result<Self, DragError> {
        let (serialized, positions) = match plan.offer {
            OsOffer::Full => first_of_each_type(data.descriptors()),
            OsOffer::IdentityOnly => (Vec::new(), Vec::new()),
        };
        let terms = OsDragTerms::try_new(key, serialized, plan.advertised)?;
        Ok(Self { terms, positions })
    }
}

/// A session leaves every receiver of its window, and its cursor there.
pub(super) fn leave_window(
    failure: &mut ClosePanic,
    tracker: &DropTracker,
    parts: ViewParts,
    cursor: Option<Rc<DragCursor>>,
) {
    failure.invoke(|| {
        parts.with_view(&no_source(), |view| tracker.finish(view, None));
    });
    // Hidden even if a receiver's `drag_left` panics.
    if let Some(cursor) = cursor {
        failure.invoke(|| cursor.hide());
    }
    parts.retire(failure);
}

/// The serialized representations an OS session offers: the first of each
/// media type, in offer order, since a transport offers each type once (a drag
/// of two items with text offers the first item's). Returns them with the
/// position each has among the drag's own representations.
fn first_of_each_type(
    descriptors: Vec<RepresentationDescriptor>,
) -> (Vec<RepresentationDescriptor>, Vec<usize>) {
    let mut seen = std::collections::BTreeSet::new();
    let mut kept: Vec<RepresentationDescriptor> = Vec::with_capacity(descriptors.len());
    let mut positions = Vec::with_capacity(descriptors.len());
    for (position, descriptor) in descriptors.into_iter().enumerate() {
        if seen.insert(descriptor.format.essence().to_owned()) {
            kept.push(descriptor);
            positions.push(position);
        }
    }
    (kept, positions)
}

pub(super) fn os_request(
    session_offer: SessionOffer,
    data: Rc<SessionData>,
    press: Option<PressId>,
    bounds: Option<Rect>,
    session: SessionRef,
) -> OsDragRequest {
    let SessionOffer { terms, positions } = session_offer;
    // The identity is the terms' last representation, after the `session_offer`
    // ones.
    let serialized = positions.len();
    let end = OsEnd {
        session,
        reported: false,
    };
    let request = OsDragRequest::new(
        terms,
        press,
        Box::new(move |RepresentationIndex(index)| {
            let index = usize::from(index);
            match index.cmp(&serialized) {
                std::cmp::Ordering::Less => data.serialized(positions[index]),
                std::cmp::Ordering::Equal => Ok(TransferPayload::Custom {
                    mime: Mime::new(flui_platform::transfer::drag::IDENTITY_ESSENCE),
                    bytes: Arc::from(Vec::new()),
                }),
                std::cmp::Ordering::Greater => Err(TransferError::Cancelled),
            }
        }),
        Box::new(move |outcome| end.report(outcome)),
    );
    match bounds {
        Some(bounds) => request.with_bounds(bounds),
        None => request,
    }
}
