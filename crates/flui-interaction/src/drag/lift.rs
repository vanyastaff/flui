//! The drag a platform lifts (ADR-0586): a platform that recognises the drag
//! gesture itself asks for the drag of a press, and is answered in the call.

use std::rc::Rc;

use flui_foundation::panic::FirstPanic;
use flui_foundation::{PresentationId, PressId};
use flui_platform::transfer::drag::{DragError, DragMoment, OsDragRequest};

use super::escalation::{
    EscalationRequest, SessionOffer, decide, leave_window, os_plan, os_request,
};
use super::owner::{DragHandle, DragOwner, DragSession, DragStart, Siblings, admit_start};
use super::sessions::{DragPhase, Entry, LiftAnswer, OsStart, SessionRef, Shared, WeakShared};
use crate::binding::GestureBinding;
use crate::close::ClosePanic;

/// A drag made ready for the platform to lift, and not started: its items are
/// made and what it offers is decided. Dropping it leaves no trace of it.
#[must_use = "a prepared drag does nothing until it starts"]
pub struct PreparedDrag {
    shared: WeakShared,
    entry: Entry,
    session_offer: SessionOffer,
}

impl std::fmt::Debug for PreparedDrag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedDrag")
            .field("session", &self.entry.id)
            .finish_non_exhaustive()
    }
}

impl PreparedDrag {
    /// Start the session, which the platform carries from the first: the lift
    /// being answered hands it over.
    ///
    /// # Errors
    ///
    /// [`DragError::SessionClosed`] when the runtime is gone, and where no
    /// platform is waiting for the drag any more.
    pub fn start(self) -> Result<DragSession, DragError> {
        let Self {
            shared,
            mut entry,
            session_offer,
        } = self;
        let shared = shared.upgrade().ok_or(DragError::SessionClosed)?;
        let id = entry.id;
        let (data, press, bounds) = (Rc::clone(&entry.data), entry.press, entry.bounds);
        entry.phase = DragPhase::System {
            start: OsStart::Idle,
        };
        let mut state = shared.borrow_mut();
        if state.stopped || !matches!(state.lift, LiftAnswer::Asked) {
            drop(state);
            return Err(DragError::SessionClosed);
        }
        let slot = state.entries.insert(entry);
        let session = SessionRef {
            shared: Rc::downgrade(&shared),
            slot,
            id,
        };
        let request = os_request(session_offer, data, press, bounds, session.clone());
        state.lift = LiftAnswer::Ready(with_begin_hook(request, session));
        drop(state);
        Ok(DragSession::of(&shared, slot, id))
    }
}

impl DragHandle {
    /// Make a drag ready for a platform that lifts its press now. `None` when
    /// the drag does not leave its window.
    ///
    /// # Errors
    ///
    /// As [`DragHandle::start`].
    pub fn prepare(&self, start: DragStart) -> Result<Option<PreparedDrag>, DragError> {
        let shared = self.shared().ok_or(DragError::SessionClosed)?;
        let entry = admit_start(&shared, start)?;
        let (plan, key) = {
            let state = shared.borrow();
            let plan = os_plan(&state, &entry, DragMoment::Lift, Siblings::ByOs)?;
            (plan, state.key_of(entry.id))
        };
        let Some(plan) = plan else {
            return Ok(None);
        };
        let session_offer = SessionOffer::try_new(&plan, key, &entry.data)?;
        Ok(Some(PreparedDrag {
            shared: Rc::downgrade(&shared),
            entry,
            session_offer,
        }))
    }
}

impl DragOwner {
    /// The platform's own drag gesture completed on `press`, in
    /// `presentation`'s window: the request of the drag that leaves with it.
    ///
    /// That is the session already running on the press in its window, or the
    /// drag `gestures` gives the press to: the one that succeeds a hold, or an
    /// immediate one no long press waits beside. `None` leaves the press and its
    /// drag as they were.
    ///
    /// The caller delivers the press's waiting motion first, and asks from no
    /// callback of the runtime. A panic of the application's code ends a drag
    /// the lift had started, and resumes.
    pub fn lift(
        &self,
        presentation: PresentationId,
        press: PressId,
        gestures: &GestureBinding,
    ) -> Option<OsDragRequest> {
        let shared = self.shared();
        let running = shared
            .borrow()
            .entries
            .iter()
            .find(|(_, entry)| {
                entry.source == presentation && entry.press == Some(press) && entry.held.is_none()
            })
            .map(|(slot, entry)| (slot, entry.id));
        if let Some((slot, id)) = running {
            return lift_running(shared, slot, id);
        }
        if !matches!(shared.borrow().lift, LiftAnswer::Unasked) {
            return None;
        }
        shared.borrow_mut().lift = LiftAnswer::Asked;
        let mut first = FirstPanic::new();
        let _ = first.contain(|| gestures.lift(press));
        let answer = std::mem::take(&mut shared.borrow_mut().lift);
        let LiftAnswer::Ready(request) = answer else {
            first.resume();
            return None;
        };
        if first.is_held() {
            // Its end hook ends the session cancelled.
            let _ = first.contain(|| drop(request));
            first.resume();
            return None;
        }
        Some(request)
    }
}

/// Lift a session out of the window it runs in.
fn lift_running(
    shared: &Shared,
    slot: usize,
    id: flui_foundation::DragSessionId,
) -> Option<OsDragRequest> {
    let escalation_request = match decide(shared, slot, id, DragMoment::Lift, Siblings::ByOs) {
        Ok(escalation_request) => escalation_request?,
        Err(error) => {
            tracing::debug!(%error, "a lifted drag stays in its window");
            return None;
        }
    };
    let EscalationRequest {
        pending,
        tracker,
        parts,
    } = escalation_request;
    let (cursor, capture, observer) = {
        let mut state = shared.borrow_mut();
        let entry = state.entry_mut(slot, id)?;
        entry.phase = DragPhase::System {
            start: OsStart::Idle,
        };
        (
            entry.cursor.clone(),
            entry.capture.take(),
            entry.observer.clone(),
        )
    };
    let mut failure = ClosePanic::new();
    leave_window(&mut failure, &tracker, parts, cursor);
    failure.retire(capture);
    if let Some(observer) = observer {
        failure.invoke(|| observer.lifted());
        failure.retire(observer);
    }
    let request = with_begin_hook(pending.request, pending.session);
    if failure.preserving() {
        failure.retire(request);
        failure.finish();
        return None;
    }
    failure.finish();
    Some(request)
}

/// Tell the source of `session` once the platform carries the item away.
fn with_begin_hook(request: OsDragRequest, session: SessionRef) -> OsDragRequest {
    request.with_begin_hook(Box::new(move || {
        let Some(shared) = session.shared.upgrade() else {
            return;
        };
        let observer = shared
            .borrow()
            .entry(session.slot, session.id)
            .filter(|entry| matches!(entry.phase, DragPhase::System { .. }))
            .and_then(|entry| entry.observer.clone());
        if let Some(observer) = observer {
            observer.left();
        }
    }))
}
