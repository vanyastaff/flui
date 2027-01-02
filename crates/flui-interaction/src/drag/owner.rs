//! Starting, driving and delivering drag sessions (ADR-0211).
//!
//! [`DragOwner`] belongs to one UI runtime. Source code (the `Draggable` widget)
//! reaches it through a [`DragHandle`] and holds a [`DragSession`] per drag; the
//! runtime attaches its presentations, enters the OS sessions the table decided
//! on, and delivers the OS's drag events to the receivers under them.

use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::geometry::{Offset, Rect};
use flui_foundation::{DataTransferId, DragSessionId, PresentationId, UiRuntimeId};
use flui_platform::input::pointer::{PointerSource, PressId};
use flui_platform::transfer::drag::{
    AllowedActions, DragError, DragMoment, DragReach, DragSessionKey, OsDragEnd, OsDragStart,
    PlatformDragSource, ProcessNonce, validate_session,
};
use flui_platform::transfer::{
    DataTransferOffer, DragTransport, DropConclusion, DropFeedback, TransferActions,
};
use flui_platform::{
    DragDropEvent, EventTime, PlatformWindow, Unsupported, UnsupportedReason, WindowAt, WindowId,
};

use super::cursor::{DragCursor, drag_cursor};
use super::escalation::{EscalationRequest, decide, leave_window};
use super::item::{DragItem, SessionData};
use super::receiver::{DragPoint, DropReceiverSlot, ResolvedReceiver, receivers_on_path};
use super::requests::OwnerWake;
use super::sessions::{
    DragPhase, DragSessions, Entry, Incoming, OfferState, OsStart, PendingOsDrag, SessionRef,
    Shared, Surface, WeakShared, pointer_kind,
};
use super::tracker::{DragRecord, DropDisposition, DropTracker, OwedWithdrawal, single_action};
use super::view::{DragScope, DragView};
use crate::close::{CloseMode, ClosePanic};
use crate::events::PointerKind;
use crate::pointer::mouse_tracker::WeakMouseTracker;
use crate::pointer::{HitTestEntry, HitTestHandle, LocalPayloadTarget, PointerCapture};
use flui_platform::CursorIcon;

/// How a drag ended, as its source is told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a drag ends dropped or not dropped"
)]
pub enum DragOutcome {
    /// A receiver took the drop with this action.
    Dropped {
        /// The action the drop resolved to.
        action: TransferActions,
    },
    /// Nothing took the drop, it was cancelled, or the receiver that took it went without the data
    /// it asked for: the source keeps what it offered.
    Cancelled,
}

/// Hears about the life of a session its source started.
///
/// Called on the owner thread with no session borrow held, so a method may use
/// the session it hears about.
pub trait DragObserver {
    /// The drag moved to `at` while it ran in its window.
    fn moved(&self, at: DragPoint) {
        let _ = at;
    }

    /// The drag needed an OS session and the backend has none. It stays in the
    /// window; leaving the window is a move with no target.
    fn escalation_refused(&self, error: DragError) {
        let _ = error;
    }

    /// The platform draws the drag from here on: a session that ran in its window was lifted
    /// out of it, and what the window shows of it goes. A drag that starts at the lift hears
    /// nothing, having shown nothing.
    fn lifted(&self) {}

    /// The platform carries the item it lifted away from where it was. Until then the item may
    /// come back to its place, and what it was lifted from stays.
    fn left(&self) {}

    /// The drag is over.
    fn ended(&self, outcome: DragOutcome) {
        let _ = outcome;
    }
}

/// What a session is doing, without the data each stage carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DragStage {
    /// Started; the pointer has not moved yet.
    Armed,
    /// Running in its window on pointer capture.
    InWindow,
    /// Decided to become an OS session; the host has not entered it yet.
    EscalationPending,
    /// The OS runs it.
    System,
    /// Over.
    Concluded,
}

/// What one pointer move did to a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MoveOutcome {
    /// The drag runs in its window; the innermost accepting receiver would take
    /// the drop with this action, if any accepts.
    Tracking(Option<TransferActions>),
    /// The pointer left the window and the session became an OS session, waiting
    /// for the host to enter it.
    Escalating,
    /// The session needed an OS session and the backend cannot start one. It
    /// stays in the window with no target.
    Refused(DragError),
    /// The OS owns the drag; pointer input no longer drives it.
    OsOwned,
}

/// What it takes to start a drag.
#[must_use = "a DragStart does nothing until it starts a session"]
pub struct DragStart {
    source: PresentationId,
    items: Vec<DragItem>,
    allowed: AllowedActions,
    reach: Option<DragReach>,
    pointer: Option<PointerSource>,
    press: Option<PressId>,
    window: Option<std::rc::Weak<dyn PlatformWindow>>,
    hit_test: Option<HitTestHandle>,
    capture: Option<PointerCapture>,
    observer: Option<Rc<dyn DragObserver>>,
    bounds: Option<Rect>,
    /// The presentation cursor a mouse or pen drag shows its state on.
    pub(super) cursor: Option<WeakMouseTracker>,
}

impl DragStart {
    /// A drag of `items` from `source`'s window, allowing `allowed`.
    pub fn new(source: PresentationId, items: Vec<DragItem>, allowed: AllowedActions) -> Self {
        Self {
            source,
            items,
            allowed,
            reach: None,
            pointer: None,
            press: None,
            window: None,
            hit_test: None,
            capture: None,
            observer: None,
            bounds: None,
            cursor: None,
        }
    }

    /// How far the session may reach. Without this it derives from the actions
    /// ([`AllowedActions::derived_reach`]); reorder sets [`DragReach::Window`].
    pub fn reach(mut self, reach: DragReach) -> Self {
        self.reach = Some(reach);
        self
    }

    /// The contact that drags, and so the kind hit tests ask with.
    pub fn pointer(mut self, pointer: PointerSource) -> Self {
        self.pointer = Some(pointer);
        self
    }

    /// The press sequence the drag began in, as its press event named it
    /// ([`PointerPress::press`](flui_platform::input::pointer::PointerPress::press)).
    /// An OS session starts from that press, and the backend refuses it once
    /// the window no longer holds the press, rather than starting from a later
    /// press of the same contact.
    pub fn press(mut self, press: PressId) -> Self {
        self.press = Some(press);
        self
    }

    /// The window the drag starts in: it says when the pointer leaves, and
    /// starts the OS session.
    pub fn window(mut self, window: std::rc::Weak<dyn PlatformWindow>) -> Self {
        self.window = Some(window);
        self
    }

    /// How to find the receivers under the pointer while the drag runs in the
    /// window. Without it the drag hit-tests the tree its runtime attached for
    /// the source presentation, and finds none when there is no such tree.
    pub fn hit_test(mut self, hit_test: HitTestHandle) -> Self {
        self.hit_test = Some(hit_test);
        self
    }

    /// The capture the contact's drag holds; the session keeps it until the
    /// drag is over or the OS takes it.
    pub fn capture(mut self, capture: PointerCapture) -> Self {
        self.capture = Some(capture);
        self
    }

    /// Where the item is in its window, for a platform that lifts a picture of it.
    pub fn bounds(mut self, bounds: Rect) -> Self {
        self.bounds = Some(bounds);
        self
    }

    /// Who hears about the session.
    pub fn observer(mut self, observer: Rc<dyn DragObserver>) -> Self {
        self.observer = Some(observer);
        self
    }
}

impl std::fmt::Debug for DragStart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DragStart")
            .field("source", &self.source)
            .field("items", &self.items.len())
            .field("allowed", &self.allowed)
            .finish_non_exhaustive()
    }
}

/// Retire hit-test entries' metadata payloads individually under `failure`.
fn retire_path(path: &mut [HitTestEntry], failure: &mut ClosePanic) {
    for entry in path {
        if let Some(metadata) = entry.take_metadata() {
            failure.retire(metadata);
        }
    }
}

/// The drag machinery of one UI runtime.
pub struct DragOwner {
    shared: Shared,
    source: std::cell::RefCell<Option<Rc<dyn DragTransport>>>,
    wake: OwnerWake,
}

impl std::fmt::Debug for DragOwner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DragOwner").finish_non_exhaustive()
    }
}

impl DragOwner {
    pub(super) fn shared(&self) -> &Shared {
        &self.shared
    }

    /// The machinery of `runtime`, in the platform instance named by `nonce`,
    /// answering the OS through `source`.
    ///
    /// `wake` is called, from whichever thread it happens on, when the last
    /// request a drop made resolves or is dropped: the owner then has a drop
    /// to conclude ([`next_deadline`](Self::next_deadline)) and may be asleep.
    #[must_use]
    pub fn new(
        nonce: ProcessNonce,
        runtime: UiRuntimeId,
        source: Rc<dyn DragTransport>,
        wake: OwnerWake,
    ) -> Self {
        Self {
            shared: Rc::new(std::cell::RefCell::new(DragSessions::new(nonce, runtime))),
            source: std::cell::RefCell::new(Some(source)),
            wake,
        }
    }

    fn source(&self) -> Option<Rc<dyn DragTransport>> {
        self.source.borrow().clone()
    }

    /// This owner issuing session identities from `mint`, so a test can reach the
    /// terminal identity.
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn with_session_mint(self, mint: flui_foundation::IdMint<DragSessionId>) -> Self {
        self.shared.borrow_mut().mint = mint;
        self
    }

    /// A weak handle for source code.
    #[must_use]
    pub fn handle(&self) -> DragHandle {
        DragHandle {
            shared: Rc::downgrade(&self.shared),
        }
    }

    /// Note that `presentation` is open over `window`, its receivers found
    /// through `hit_test`. A session of this runtime moving over that window on
    /// its source's capture reaches them without an OS session; where the
    /// backend cannot place its windows, a session whose runtime has another
    /// open presentation may become an identity-only OS session instead.
    pub fn attach_presentation(
        &self,
        presentation: PresentationId,
        window: WindowId,
        hit_test: HitTestHandle,
    ) {
        let mut sessions = self.shared.borrow_mut();
        if sessions.stopped {
            return;
        }
        if !sessions
            .presentations
            .iter()
            .any(|open| open.presentation == presentation)
        {
            sessions.presentations.push(Surface {
                presentation,
                window,
                hit_test,
            });
        }
    }

    /// `presentation` is closing: its sessions are cancelled, the offers it was
    /// shown are left and concluded, and a session from another window hovering
    /// it leaves its receivers while its tree still stands. An OS session its
    /// window started keeps running; the OS ends it.
    pub fn detach_presentation(&self, presentation: PresentationId) {
        let mut failure = ClosePanic::new();
        let (sessions, incoming, hovering) = {
            let mut state = self.shared.borrow_mut();
            state
                .presentations
                .retain(|open| open.presentation != presentation);
            let hovering: Vec<(usize, DragSessionId)> = state
                .entries
                .iter()
                .filter(|(_, entry)| {
                    entry.source != presentation
                        && entry.over == presentation
                        && matches!(entry.phase, DragPhase::InWindow { .. })
                })
                .map(|(slot, entry)| (slot, entry.id))
                .collect();
            let sessions: Vec<(usize, DragSessionId)> = state
                .entries
                .iter()
                .filter(|(_, entry)| {
                    entry.source == presentation
                        && matches!(
                            entry.phase,
                            DragPhase::Armed
                                | DragPhase::InWindow { .. }
                                | DragPhase::EscalationPending
                        )
                })
                .map(|(slot, entry)| (slot, entry.id))
                .collect();
            let incoming: Vec<DataTransferId> = state
                .incoming
                .iter()
                .filter(|incoming| incoming.presentation == presentation)
                .map(|incoming| incoming.offer.id())
                .collect();
            (sessions, incoming, hovering)
        };
        for (slot, id) in hovering {
            failure.invoke(|| leave_hovered(&self.shared, slot, id));
        }
        for (slot, id) in sessions {
            failure.invoke(|| cancel_session(&self.shared, slot, id));
        }
        for id in incoming {
            failure.invoke(|| self.exit_incoming(presentation, id));
        }
        failure.finish();
    }

    /// The runtime stops: every window's drags end as in
    /// [`detach_presentation`](Self::detach_presentation), and each drop is told to its source as it
    /// stands: failed where its target was not done by then, since nobody is left to conclude it.
    pub fn stop(&self) {
        self.stop_with_mode(CloseMode::Ordinary);
    }

    /// Stop the drag owner under `mode`: in [`CloseMode::PreservingFailure`],
    /// optional application callbacks (`DragObserver::ended`,
    /// `DropReceiver::drag_left`) are skipped while required OS drop
    /// conclusions still run under containment (ADR-0281 §3).
    pub fn stop_with_mode(&self, mode: CloseMode) {
        let mut failure = ClosePanic::for_rejection(mode);
        self.shared.borrow_mut().stopped = true;
        let preserving = mode == CloseMode::PreservingFailure || std::thread::panicking();
        if !preserving {
            // On an ordinary stop, with `stopped` set so no new presentation,
            // session, or offer can be admitted, drain every presentation
            // discovered across live entries and incoming hovers even when an
            // earlier sibling callback fails. In `PreservingFailure` or during
            // an active unwind, optional callbacks are skipped and only
            // required OS drop conclusions run below (ADR-0281 §3).
            for _ in 0..64 {
                let open: Vec<PresentationId> = {
                    let state = self.shared.borrow();
                    let mut presentations: Vec<PresentationId> = state
                        .presentations
                        .iter()
                        .map(|open| open.presentation)
                        .collect();
                    for (_, entry) in &state.entries {
                        if matches!(
                            entry.phase,
                            DragPhase::Armed
                                | DragPhase::InWindow { .. }
                                | DragPhase::EscalationPending
                        ) {
                            if !presentations.contains(&entry.source) {
                                presentations.push(entry.source);
                            }
                            if !presentations.contains(&entry.over) {
                                presentations.push(entry.over);
                            }
                        }
                    }
                    for incoming in &state.incoming {
                        if !presentations.contains(&incoming.presentation) {
                            presentations.push(incoming.presentation);
                        }
                    }
                    presentations
                };
                if open.is_empty() {
                    break;
                }
                for presentation in open {
                    failure.invoke(|| self.detach_presentation(presentation));
                }
            }
        }
        let offers = std::mem::take(&mut self.shared.borrow_mut().offers);
        let source = self.source();
        for offer in offers {
            let requests = &offer.record.requests;
            if requests.has_dropped()
                && let Some(source) = &source
            {
                let conclusion = requests.conclusion().unwrap_or(DropConclusion::Failed);
                failure.invoke(|| source.conclude_drop(offer.id, conclusion));
            }
            failure.retire(offer);
        }
        failure.retire(source);
        failure.finish();
    }

    /// Retire every remaining session, pending OS drag, incoming hover, offer,
    /// surface, and transport handle under containment so dropping the owning
    /// runtime never runs application destructors inside uncontrolled drop glue
    /// (ADR-0281 §3).
    pub fn retire(&self) {
        let mut failure = ClosePanic::new();
        let (presentations, pending, incoming, offers, entries) = {
            let mut state = self.shared.borrow_mut();
            state.stopped = true;
            state.held = None;
            (
                std::mem::take(&mut state.presentations),
                std::mem::take(&mut state.pending),
                std::mem::take(&mut state.incoming),
                std::mem::take(&mut state.offers),
                std::mem::take(&mut state.entries),
            )
        };
        let source = self.source.borrow_mut().take();
        for surface in presentations {
            failure.retire(surface);
        }
        for (_, pending_drag) in pending {
            failure.retire(pending_drag);
        }
        // Retire incoming hovers before entries so `entries` holds the last
        // strong `Rc<SessionData>` when no external view survives.
        for hover in incoming {
            retire_incoming(hover, &mut failure);
        }
        for offer in offers {
            failure.retire(offer);
        }
        for (_, entry) in entries {
            retire_entry(entry, &mut failure);
        }
        failure.retire(source);
        failure.finish();
    }

    /// The OS sessions decided on since the last call, each to enter with
    /// [`PendingOsDrag::start`]: each moves to the system phase before the
    /// host starts it, because a backend may run a modal loop inside `start`
    /// and the session must already be the OS's when its first event arrives.
    /// Call at the outermost quiescent point.
    #[must_use]
    pub fn take_pending_os_drags(&self) -> Vec<PendingOsDrag> {
        let mut state = self.shared.borrow_mut();
        let mut taken = Vec::new();
        // A request whose session was withdrawn is dropped outside the
        // borrow: its end hook looks the session up.
        let mut stale = Vec::new();
        let mut capture_release = Vec::new();
        while let Some((id, pending)) = state.pending.pop_front() {
            let slot = state
                .entries
                .iter()
                .find(|(_, entry)| entry.id == id)
                .map(|(slot, _)| slot);
            let Some(entry) = slot.and_then(|slot| state.entries.get_mut(slot)) else {
                stale.push(pending);
                continue;
            };
            if !matches!(entry.phase, DragPhase::EscalationPending) {
                stale.push(pending);
                continue;
            }
            entry.phase = DragPhase::System {
                start: OsStart::Idle,
            };
            capture_release.extend(entry.capture.take());
            taken.push(pending);
        }
        drop(state);
        drop(stale);
        // Releasing a capture defers its cancellation; no user code runs here.
        drop(capture_release);
        taken
    }

    /// Whether a session decided on an OS session the host has not entered yet.
    #[must_use]
    pub fn has_pending_os_drags(&self) -> bool {
        !self.shared.borrow().pending.is_empty()
    }

    /// The host could not start `session`'s OS session ([`PendingOsDrag::start`]
    /// failed or panicked): it returns to its window, targets and drops there,
    /// and leaving the window is a move with no target from then on, as on a
    /// backend with no OS drags. An end hook the backend kept is ignored from
    /// then on. A session whose source already let go of its handle has nobody to go on in the window
    /// for, and ends cancelled.
    pub fn os_drag_refused(&self, session: DragSessionKey, error: DragError) {
        let (observer, cursor, finished, unheld) = {
            let mut state = self.shared.borrow_mut();
            if session.nonce() != state.nonce || session.runtime() != state.runtime {
                return;
            }
            let Some((slot, entry)) = state
                .entries
                .iter_mut()
                .find(|(_, entry)| entry.id == session.session())
            else {
                return;
            };
            if !matches!(entry.phase, DragPhase::System { .. }) {
                return;
            }
            let unheld = entry.released.then_some(slot);
            // Leave `DragPhase::System` before releasing the borrow so a kept
            // OS end hook or re-entrant `os_drag_refused` cannot conclude the
            // session with a backend outcome. Reset `entry.over` to source since
            // escalation left every window's receivers.
            entry.phase = if unheld.is_some() {
                DragPhase::Dropping
            } else {
                DragPhase::InWindow { accepted: None }
            };
            entry.over = entry.source;
            // Escalating finished the tracker, leaving every receiver: back in
            // its window the drag targets afresh. The backend that refused
            // will refuse again, so the drag stays in its window as one with
            // no OS session does, rather than asking on every move out.
            let finished = std::mem::take(&mut entry.tracker);
            entry.available = false;
            let observer = if std::mem::replace(&mut entry.refusal_told, true) {
                None
            } else {
                entry.observer.clone()
            };
            (observer, entry.cursor.clone(), finished, unheld)
        };
        let mut failure = ClosePanic::new();
        failure.retire(finished);
        // Back in its window, the drag shows its cursor again, unless its source let it go: nobody
        // is left to move it or drop it there.
        if let Some(cursor) = cursor
            && unheld.is_none()
        {
            failure.invoke(|| cursor.show(CursorIcon::Grabbing));
        }
        // Only tell the observer if the session has not already concluded
        // (for instance during the cursor callback above).
        let still_not_concluded = {
            let state = self.shared.borrow();
            state
                .entries
                .iter()
                .find(|(_, entry)| entry.id == session.session())
                .is_some_and(|(_, entry)| !matches!(entry.phase, DragPhase::Concluded { .. }))
        };
        if let Some(observer) = observer {
            if still_not_concluded {
                failure.invoke(|| observer.escalation_refused(error));
            }
            failure.retire(observer);
        }
        if let Some(slot) = unheld {
            failure.invoke(|| {
                conclude(
                    &self.shared,
                    slot,
                    session.session(),
                    DragOutcome::Cancelled,
                );
            });
        }
        failure.finish();
    }

    /// Escape was pressed in `presentation`: cancel every drag that runs in
    /// its window, hovers its window, awaits OS escalation there, or is held as
    /// a cut or copy transfer, as an OS drag loop cancels on Escape. Every
    /// receiver entered gets its leave and nothing is dropped. Returns whether
    /// anything was cancelled, so the key goes no further; with nothing to
    /// cancel it reaches focus as usual.
    ///
    /// A drag the OS runs is the OS's to cancel, and a drop a receiver is taking is no longer a
    /// drag; one the host has yet to hand to the OS is cancelled here.
    pub fn cancel_on_escape(&self, presentation: PresentationId) -> bool {
        let sessions: Vec<(usize, DragSessionId)> = self
            .shared
            .borrow()
            .entries
            .iter()
            .filter(|(_, entry)| {
                (entry.source == presentation || entry.over == presentation || entry.held.is_some())
                    && !entry.tracker.is_dropping()
                    && matches!(
                        entry.phase,
                        DragPhase::Armed
                            | DragPhase::InWindow { .. }
                            | DragPhase::EscalationPending
                    )
            })
            .map(|(slot, entry)| (slot, entry.id))
            .collect();
        let mut failure = ClosePanic::new();
        for &(slot, id) in &sessions {
            failure.invoke(|| cancel_session(&self.shared, slot, id));
        }
        failure.finish();
        !sessions.is_empty()
    }

    /// Advance every session and offer to `now`: receivers whose widgets
    /// unregistered them leave, spring-loading that came due runs, one
    /// autoscroll frame runs, and the drops whose requests have resolved are
    /// concluded.
    ///
    /// Runs in the owner's lane scope, as frames do; outside it a receiver's
    /// registration cannot be checked and it stays entered.
    pub fn tick(&self, now: EventTime) {
        let mut failure = ClosePanic::new();
        let live: Vec<(HoveringDrag, DropTracker, ViewParts)> = {
            let state = self.shared.borrow();
            let sessions = state
                .entries
                .iter()
                .filter(|(_, entry)| {
                    matches!(entry.phase, DragPhase::Armed | DragPhase::InWindow { .. })
                })
                .map(|(slot, entry)| {
                    (
                        HoveringDrag::Session(slot, entry.id),
                        entry.tracker.clone(),
                        ViewParts::of_entry(&state, entry),
                    )
                });
            // A held hover waits for its tree, and an already-dropped offer
            // runs no further hover callbacks while async fetches complete.
            let incoming = state
                .incoming
                .iter()
                .filter(|incoming| {
                    !incoming.dropped
                        && incoming.held_position.is_none()
                        && !state.has_dropped(incoming.offer.id())
                })
                .map(|incoming| {
                    (
                        HoveringDrag::Offer(incoming.presentation, incoming.offer.id()),
                        incoming.tracker.clone(),
                        ViewParts::of_incoming(incoming),
                    )
                });
            sessions.chain(incoming).collect()
        };
        for (hovering_drag, tracker, parts) in live {
            let active = match hovering_drag {
                HoveringDrag::Session(_, _) => true,
                HoveringDrag::Offer(presentation, id) => {
                    let state = self.shared.borrow();
                    !state.has_dropped(id)
                        && state.incoming.iter().any(|inc| {
                            inc.is(presentation, id) && !inc.dropped && inc.held_position.is_none()
                        })
                }
            };
            if active && let Some(source) = self.source() {
                let ticked = failure
                    .invoke(|| parts.with_view(&source, |view| tracker.tick(view, now)))
                    .unwrap_or_default();
                failure.retire(source);
                // Owed whether or not a receiver failed in the tick, and kept until it is passed on.
                if let Some(owed) = tracker.owed_withdrawal()
                    && failure
                        .invoke(|| self.accepting_gone(hovering_drag))
                        .is_some()
                {
                    tracker.withdrawal_passed_on(owed);
                }
                // Content scrolled under a pointer that rests: find what is under
                // it now, as a move there would, for both in-window sessions and
                // incoming OS drags (ADR-0211 §16).
                if ticked.scrolled {
                    match hovering_drag {
                        HoveringDrag::Session(slot, id) => {
                            if let Some(global) = self.resting_position(slot, id) {
                                failure.invoke(|| {
                                    move_session(&self.shared, slot, id, global, Some(now))
                                });
                            }
                        }
                        HoveringDrag::Offer(presentation, id) => {
                            let resting = {
                                let state = self.shared.borrow();
                                if state.has_dropped(id) {
                                    None
                                } else {
                                    let pos = state
                                        .incoming
                                        .iter()
                                        .find(|inc| {
                                            inc.presentation == presentation && inc.offer.id() == id
                                        })
                                        .filter(|inc| !inc.dropped && inc.held_position.is_none())
                                        .and_then(|inc| inc.position);
                                    let hit_test = state
                                        .presentations
                                        .iter()
                                        .find(|s| s.presentation == presentation)
                                        .map(|s| s.hit_test.clone());
                                    pos.zip(hit_test)
                                }
                            };
                            if let Some((pos, hit_test)) = resting {
                                failure.invoke(|| {
                                    self.update_incoming(presentation, id, pos, &mut |p, kind| {
                                        hit_test
                                            .hit_test_at(p, kind)
                                            .ok()
                                            .map(|snap| snap.path().to_vec())
                                    });
                                });
                            }
                        }
                    }
                }
            }
            parts.retire(&mut failure);
        }
        failure.invoke(|| self.conclude_resolved_drops());
        failure.finish();
    }

    /// Where an in-window session's pointer last moved to.
    fn resting_position(&self, slot: usize, id: DragSessionId) -> Option<Offset<f64>> {
        let state = self.shared.borrow();
        let entry = state.entry(slot, id)?;
        matches!(entry.phase, DragPhase::InWindow { .. })
            .then_some(entry.last_position)
            .flatten()
    }

    /// The receiver that accepted `hovering_drag`'s last move went away: nothing
    /// would take a drop now, and the OS is told so for an offer.
    fn accepting_gone(&self, hovering_drag: HoveringDrag) {
        match hovering_drag {
            HoveringDrag::Session(slot, id) => {
                let cursor_update = {
                    let mut state = self.shared.borrow_mut();
                    if let Some(entry) = state.entry_mut(slot, id)
                        && matches!(entry.phase, DragPhase::InWindow { .. })
                    {
                        entry.phase = DragPhase::InWindow { accepted: None };
                        entry
                            .cursor
                            .clone()
                            .map(|cursor| (cursor, entry.tracker.is_over_receiver()))
                    } else {
                        None
                    }
                };
                if let Some((cursor, over_receiver)) = cursor_update {
                    cursor.show(drag_cursor(over_receiver, None));
                }
            }
            HoveringDrag::Offer(presentation, id) => {
                // Only the hover that answered the OS last can withdraw the
                // answer: the pointer is over its window, and never after drop.
                let waiting = {
                    let mut state = self.shared.borrow_mut();
                    let answering = state.offer_mut(id).is_some_and(|offer| {
                        offer.answering == Some(presentation)
                            && !offer.record.requests.has_dropped()
                    });
                    answering
                        && state
                            .incoming_mut(presentation, id)
                            .is_some_and(|incoming| !incoming.dropped)
                };
                if waiting && let Some(source) = self.source() {
                    source.update_drop_feedback(id, DropFeedback { accept: None });
                }
            }
        }
    }

    /// When [`tick`](Self::tick) next has work: the earliest pending
    /// spring-loading, the next frame of an autoscroll that is scrolling, or
    /// at once when a hover has no time yet or a drop's last request has
    /// resolved and the OS is still waiting to hear that the target is done
    /// with it.
    #[must_use]
    pub fn next_deadline(&self) -> Option<EventTime> {
        let state = self.shared.borrow();
        let concludable = state
            .offers
            .iter()
            .any(|offer| offer.record.requests.conclusion().is_some() || state.abandoned(offer));
        if concludable {
            return Some(EventTime::from_nanos(0));
        }
        state
            .entries
            .iter()
            .map(|(_, entry)| &entry.tracker)
            .chain(
                state
                    .incoming
                    .iter()
                    .filter(|incoming| {
                        !incoming.dropped
                            && incoming.held_position.is_none()
                            && !state.has_dropped(incoming.offer.id())
                    })
                    .map(|incoming| &incoming.tracker),
            )
            .filter_map(DropTracker::next_deadline)
            .min()
    }

    /// The identity of the live session `key` names, if this owner holds it.
    #[must_use]
    pub fn is_live(&self, key: DragSessionKey) -> bool {
        self.shared.borrow().find_live(key).is_some()
    }

    /// Deliver an OS drag event to `presentation`'s receivers.
    ///
    /// `hit` returns the hit-test path under a window position for a pointer
    /// of the given kind, innermost first: the kind of the session the drag
    /// is, when this runtime started it (so a touch drag gets touch-sized
    /// targets), and [`PointerKind::Unknown`] for another application's drag,
    /// whose pointer the OS does not name.
    /// `None` says that the tree cannot answer now: the receivers and the OS keep what they were last
    /// told, and the position waits as one [`hold`](Self::hold) keeps.
    /// Runs in the owner's lane scope, where dispatch runs. The target's answer
    /// to each enter and move reaches the OS as drop feedback.
    pub fn deliver(
        &self,
        presentation: PresentationId,
        event: DragDropEvent,
        hit: &mut dyn FnMut(Offset<f64>, PointerKind) -> Option<Vec<HitTestEntry>>,
    ) {
        match event {
            DragDropEvent::Entered {
                offer,
                allowed,
                position,
            } => {
                let id = offer.id();
                self.admit_offer(presentation, offer, allowed);
                self.on_move_over(presentation, id);
                if let Some(position) = position {
                    self.update_incoming(
                        presentation,
                        id,
                        Offset::new(position.x, position.y),
                        hit,
                    );
                }
            }
            DragDropEvent::Moved {
                id,
                allowed,
                position,
            } => {
                {
                    let mut state = self.shared.borrow_mut();
                    if !state.has_dropped(id)
                        && let Some(incoming) = state.incoming_mut(presentation, id)
                        && !incoming.dropped
                    {
                        incoming.os_allowed = allowed;
                    }
                }
                self.on_move_over(presentation, id);
                self.update_incoming(presentation, id, Offset::new(position.x, position.y), hit);
            }
            DragDropEvent::Dropped {
                id,
                action,
                position,
            } => {
                // A receiver failing in the drop's last hover does not keep the
                // drop from running: the OS waits for its conclusion, and no
                // leave follows a drop.
                //
                // When the pointer is resting at the same position as the last
                // delivered hover (ADR-0211 §16), do not re-hit-test against a
                // tree that may have shifted after the OS cached DropFeedback:
                // deliver directly to the receiver that answered the OS.
                let mut failure = ClosePanic::new();
                if let Some(position) = position {
                    let drop_pos = Offset::new(position.x, position.y);
                    let skip_update = {
                        let state = self.shared.borrow();
                        state.has_dropped(id)
                            || state
                                .incoming
                                .iter()
                                .find(|inc| {
                                    inc.presentation == presentation && inc.offer.id() == id
                                })
                                .is_some_and(|inc| {
                                    inc.position == Some(drop_pos) || inc.held_position.is_some()
                                })
                    };
                    if !skip_update {
                        self.on_move_over(presentation, id);
                        failure.invoke(|| {
                            self.update_incoming(presentation, id, drop_pos, hit);
                        });
                    }
                }
                failure.invoke(|| self.drop_incoming(presentation, id, action));
                failure.finish();
            }
            DragDropEvent::Exited { id } => self.exit_incoming(presentation, id),
        }
    }

    /// Take an OS drag event for `presentation` while its window takes no input, so no receiver
    /// answers it. An enter or a move changes nothing. The OS acted on a leave and on a drop
    /// already: a hover the window still holds leaves its receivers, and the drop, which nobody
    /// takes, ends failed.
    pub fn refuse(&self, presentation: PresentationId, event: &DragDropEvent) {
        match *event {
            DragDropEvent::Entered { .. } | DragDropEvent::Moved { .. } => {}
            DragDropEvent::Dropped { id, .. } => {
                self.drop_incoming(presentation, id, TransferActions::empty());
            }
            DragDropEvent::Exited { id } => self.exit_incoming(presentation, id),
        }
    }

    /// Take an OS drag event for `presentation` while its window does not show the tree a hit
    /// test would read: a frame of it was painted and is not on screen yet (ADR-0211 §16).
    ///
    /// An enter or a move is held: the offer is admitted and the actions the source permits are
    /// kept, while the hover's last position waits for [`release_next_held`](Self::release_next_held), so
    /// receivers answer from the tree the user sees, and the OS keeps the answer it was last given.
    /// A drop and a leave are not held, since the OS has already acted on them: the returned event
    /// is the caller's to [`deliver`](Self::deliver) now. A drop comes back without its position,
    /// so it lands on the receiver that accepted the last delivered move, whose answer the OS
    /// resolved the drop from, at that move's point, and a held position goes with it.
    ///
    /// Runs no user code.
    #[must_use = "a drop or a leave comes back to be delivered at once"]
    pub fn hold(
        &self,
        presentation: PresentationId,
        event: DragDropEvent,
    ) -> Option<DragDropEvent> {
        let (id, allowed, position) = match event {
            DragDropEvent::Entered {
                offer,
                allowed,
                position,
            } => {
                let id = offer.id();
                self.admit_offer(presentation, offer, allowed);
                self.on_move_over(presentation, id);
                (id, None, position)
            }
            DragDropEvent::Moved {
                id,
                allowed,
                position,
            } => {
                self.on_move_over(presentation, id);
                (id, Some(allowed), Some(position))
            }
            DragDropEvent::Dropped { id, action, .. } => {
                if let Some(incoming) = self.shared.borrow_mut().incoming_mut(presentation, id) {
                    incoming.held_position = None;
                }
                return Some(DragDropEvent::Dropped {
                    id,
                    action,
                    position: None,
                });
            }
            exited @ DragDropEvent::Exited { .. } => return Some(exited),
        };
        let mut state = self.shared.borrow_mut();
        if state.has_dropped(id) {
            return None;
        }
        if let Some(incoming) = state.incoming_mut(presentation, id)
            && !incoming.dropped
        {
            if let Some(allowed) = allowed {
                incoming.os_allowed = allowed;
            }
            if let Some(position) = position {
                incoming.held_position = Some(Offset::new(position.x, position.y));
            }
        }
        None
    }

    /// Withdraw from the OS each answer whose receiver went away: when a build unmounts the
    /// receiver that accepted an OS drag's last move, the OS is told at once that nothing accepts
    /// the drag, before it can resolve a drop from that answer, and the drop gets no recipient
    /// (ADR-0211 §16). The receivers that went leave at the next [`tick`](Self::tick), or, for a
    /// hover [`hold`](Self::hold) keeps, when it is released or dropped. The runtime calls this
    /// after each frame's build, whether the frame ends or unwinds. Runs no receiver.
    pub fn withdraw_unregistered_answers(&self) {
        let owed: Vec<(PresentationId, DataTransferId, DropTracker, OwedWithdrawal)> = {
            let state = self.shared.borrow();
            state
                .incoming
                .iter()
                .filter(|incoming| !incoming.dropped && !state.has_dropped(incoming.offer.id()))
                .filter_map(|incoming| {
                    incoming.tracker.forget_unregistered_acceptance();
                    let owed = incoming.tracker.owed_withdrawal()?;
                    Some((
                        incoming.presentation,
                        incoming.offer.id(),
                        incoming.tracker.clone(),
                        owed,
                    ))
                })
                .collect()
        };
        // Each withdrawal reaches the OS through the platform. One that fails keeps the others,
        // and stays owed, so the next turn, build or move tells the OS again; the first failure
        // propagates after them.
        let mut failure = flui_foundation::panic::FirstPanic::new();
        for (presentation, id, tracker, owed) in owed {
            if failure
                .contain(|| self.accepting_gone(HoveringDrag::Offer(presentation, id)))
                .is_some()
            {
                tracker.withdrawal_passed_on(owed);
            }
        }
        failure.resume();
    }

    /// How many hovers [`hold`](Self::hold) kept positions for in `presentation` that
    /// [`release_next_held`](Self::release_next_held) has not delivered yet.
    #[must_use]
    pub fn held_count(&self, presentation: PresentationId) -> usize {
        let state = self.shared.borrow();
        state
            .incoming
            .iter()
            .filter(|incoming| {
                incoming.presentation == presentation
                    && !incoming.dropped
                    && incoming.held_position.is_some()
                    && !state.has_dropped(incoming.offer.id())
            })
            .count()
    }

    /// Number of active resting (unheld, undropped) incoming OS drags over
    /// `presentation` that have a delivered position (ADR-0211 §16).
    #[must_use]
    pub fn resting_offer_count(&self, presentation: PresentationId) -> usize {
        let state = self.shared.borrow();
        state
            .incoming
            .iter()
            .filter(|incoming| {
                incoming.presentation == presentation
                    && !incoming.dropped
                    && incoming.held_position.is_none()
                    && incoming.position.is_some()
                    && !state.has_dropped(incoming.offer.id())
            })
            .count()
    }

    /// Re-hit-test every resting incoming OS drag over `presentation` after a
    /// committed frame changed the tree, updating `DropFeedback` in the OS only
    /// when the receivers or local positions under the resting pointer actually
    /// changed (ADR-0211 §16).
    ///
    /// Returns `true` if at least one resting offer changed targets and ran
    /// receiver callbacks.
    pub fn recheck_resting_offers(
        &self,
        presentation: PresentationId,
        hit: &mut dyn FnMut(Offset<f64>, PointerKind) -> Option<Vec<HitTestEntry>>,
    ) -> bool {
        let offers: Vec<(DataTransferId, Offset<f64>, DropTracker, PointerKind)> = {
            let state = self.shared.borrow();
            state
                .incoming
                .iter()
                .filter(|incoming| {
                    incoming.presentation == presentation
                        && !incoming.dropped
                        && incoming.held_position.is_none()
                        && !state.has_dropped(incoming.offer.id())
                })
                .filter_map(|incoming| {
                    let pos = incoming.position?;
                    Some((
                        incoming.offer.id(),
                        pos,
                        incoming.tracker.clone(),
                        incoming.pointer,
                    ))
                })
                .collect()
        };
        let mut changed = false;
        let mut failure = ClosePanic::new();
        for (id, pos, tracker, pointer) in offers {
            // Re-verify the hover is still resting at `pos` before hit-testing:
            // an earlier offer's callback may have moved, held, exited, or dropped it.
            let still_resting = |state: &DragSessions| {
                !state.has_dropped(id)
                    && state.incoming.iter().any(|inc| {
                        inc.is(presentation, id)
                            && !inc.dropped
                            && inc.held_position.is_none()
                            && inc.position == Some(pos)
                    })
            };
            if !still_resting(&self.shared.borrow()) {
                continue;
            }
            // A tree that cannot answer now is asked again after its next commit.
            let Some(Some(mut path)) = failure.invoke(|| hit(pos, pointer)) else {
                continue;
            };
            if !still_resting(&self.shared.borrow()) {
                retire_path(&mut path, &mut failure);
                continue;
            }
            let Ok(hits) = receivers_on_path(&path, pos) else {
                retire_path(&mut path, &mut failure);
                continue;
            };
            let unchanged = tracker.matches_entered(&hits);
            for hit in hits {
                failure.retire(hit);
            }
            if unchanged {
                retire_path(&mut path, &mut failure);
                continue;
            }
            changed = true;
            let mut handed = Some(path);
            failure.invoke(|| {
                self.update_incoming(presentation, id, pos, &mut |_, _| handed.take());
            });
            if let Some(mut leftover) = handed {
                retire_path(&mut leftover, &mut failure);
            }
        }
        failure.finish();
        changed
    }

    /// Deliver the first hover [`hold`](Self::hold) kept for `presentation`, in the order the
    /// hovers entered, now that its window shows the tree `hit` reads: the hover moves to its
    /// last position. Does nothing when none is held. The held position is taken before any
    /// receiver runs, so a caller that calls this once per hover [`held_count`](Self::held_count)
    /// counts delivers each, and keeps each hover's failures in the order they happened.
    pub fn release_next_held(
        &self,
        presentation: PresentationId,
        hit: &mut dyn FnMut(Offset<f64>, PointerKind) -> Option<Vec<HitTestEntry>>,
    ) {
        let held = {
            let mut state = self.shared.borrow_mut();
            let dropped: Vec<DataTransferId> = state
                .offers
                .iter()
                .filter(|offer| offer.record.requests.has_dropped())
                .map(|offer| offer.id)
                .collect();
            state
                .incoming
                .iter_mut()
                .filter(|incoming| {
                    incoming.presentation == presentation
                        && !incoming.dropped
                        && !dropped.contains(&incoming.offer.id())
                })
                .find_map(|incoming| {
                    let position = incoming.held_position.take()?;
                    Some((incoming.offer.id(), position))
                })
        };
        if let Some((id, position)) = held {
            self.update_incoming(presentation, id, position, hit);
        }
    }

    /// The OS says that the drag of offer `id` is over `presentation`'s window.
    fn on_move_over(&self, presentation: PresentationId, id: DataTransferId) {
        let mut state = self.shared.borrow_mut();
        if let Some(offer) = state.offer_mut(id)
            && !offer.record.requests.has_dropped()
        {
            offer.over = Some(presentation);
        }
    }

    fn admit_offer(
        &self,
        presentation: PresentationId,
        offer: DataTransferOffer,
        os_allowed: TransferActions,
    ) {
        let mut state = self.shared.borrow_mut();
        if state.stopped || state.has_dropped(offer.id()) {
            drop(state);
            return;
        }
        // The same offer announced again over the same window is the same drag:
        // one tracker, so its receivers still hear one enter and one leave or drop.
        if let Some(incoming) = state.incoming_mut(presentation, offer.id()) {
            incoming.os_allowed = os_allowed;
            return;
        }
        let key = DragSessionKey::from_offer(&offer);
        let (scope, data, source_allowed, pointer) = match key {
            None => (DragScope::External, None, None, PointerKind::Unknown),
            Some(key) if key.nonce() != state.nonce => {
                (DragScope::External, None, None, PointerKind::Unknown)
            }
            Some(key) => match state.find_live(key) {
                Some(entry) => (
                    DragScope::Runtime,
                    Some(Rc::clone(&entry.data)),
                    Some(entry.allowed.within_app),
                    pointer_kind(entry.pointer),
                ),
                None => (DragScope::OtherRuntime, None, None, PointerKind::Unknown),
            },
        };
        // A hover that left may have requests in flight still: the offer's
        // record outlives it.
        let record = if let Some(known) = state.offer_mut(offer.id()) {
            known.record.clone()
        } else {
            let record = DragRecord::waking(Arc::clone(&self.wake));
            state.offers.push(OfferState {
                id: offer.id(),
                record: record.clone(),
                over: None,
                answering: None,
            });
            record
        };
        state.incoming.push(Incoming {
            offer,
            presentation,
            scope,
            key,
            data,
            source_allowed,
            os_allowed,
            tracker: DropTracker::new(record),
            dropped: false,
            position: None,
            pointer,
            held_position: None,
        });
    }

    /// Move the hover of offer `id` over `presentation` to `position`. While the tree cannot say
    /// what is there the hover keeps its receivers and the OS its answer, and the position is held
    /// as [`hold`](Self::hold) keeps one. The OS hears the answer of the window the drag is over,
    /// until the offer is dropped.
    fn update_incoming(
        &self,
        presentation: PresentationId,
        id: DataTransferId,
        position: Offset<f64>,
        hit: &mut dyn FnMut(Offset<f64>, PointerKind) -> Option<Vec<HitTestEntry>>,
    ) {
        let pointer = {
            let mut state = self.shared.borrow_mut();
            if state.has_dropped(id) {
                return;
            }
            match state.incoming_mut(presentation, id) {
                Some(incoming) if !incoming.dropped => incoming.pointer,
                _ => return,
            }
        };
        let mut path = hit(position, pointer);
        let hits = match path.as_deref() {
            Some(path) => receivers_on_path(path, position).ok(),
            None => None,
        };
        let mut path_failure = ClosePanic::new();
        if let Some(mut path) = path.take() {
            retire_path(&mut path, &mut path_failure);
        }
        let (tracker, parts, hits) = {
            let mut state = self.shared.borrow_mut();
            if state.has_dropped(id) {
                drop(state);
                if let Some(hits) = hits {
                    for hit in hits {
                        path_failure.retire(hit);
                    }
                }
                path_failure.finish();
                return;
            }
            let Some(incoming) = state.incoming_mut(presentation, id) else {
                drop(state);
                if let Some(hits) = hits {
                    for hit in hits {
                        path_failure.retire(hit);
                    }
                }
                path_failure.finish();
                return;
            };
            // The hit test may have run the drop.
            if incoming.dropped {
                drop(state);
                if let Some(hits) = hits {
                    for hit in hits {
                        path_failure.retire(hit);
                    }
                }
                path_failure.finish();
                return;
            }
            let Some(hits) = hits else {
                incoming.held_position = Some(position);
                drop(state);
                path_failure.finish();
                return;
            };
            incoming.position = Some(position);
            // A position delivered is newer than one held.
            incoming.held_position = None;
            let (tracker, parts) = (incoming.tracker.clone(), ViewParts::of_incoming(incoming));
            if let Some(offer) = state.offer_mut(id)
                && offer.answers(presentation)
            {
                offer.answering = Some(presentation);
            }
            (tracker, parts, hits)
        };
        // The debts this move's answer replaces: a receiver the move itself runs can owe a newer one.
        let replaced = tracker.owed_withdrawal();
        // A failed hover still answers the OS with the tracker's actual post-
        // update acceptance before the failure propagates.
        let Some(source) = self.source() else {
            let mut failure = path_failure;
            for hit in hits {
                failure.retire(hit);
            }
            parts.retire(&mut failure);
            failure.finish();
            return;
        };
        let mut failure = path_failure;
        let _ = failure
            .invoke(|| parts.with_view(&source, |view| tracker.update(hits, view, position, None)));
        let accepted = tracker.accepted_action();
        let answers = {
            let mut state = self.shared.borrow_mut();
            state
                .offer_mut(id)
                .is_some_and(|offer| offer.answers(presentation))
        };
        if answers
            && failure
                .invoke(|| {
                    source.update_drop_feedback(id, DropFeedback { accept: accepted });
                })
                .is_some()
        {
            // The OS holds this move's answer now, which replaces the withdrawals owed before it.
            if let Some(replaced) = replaced {
                tracker.withdrawal_passed_on(replaced);
            }
        }
        failure.retire(source);
        parts.retire(&mut failure);
        failure.finish();
    }

    fn drop_incoming(
        &self,
        presentation: PresentationId,
        id: DataTransferId,
        action: TransferActions,
    ) {
        enum DropAction {
            Deliver(DropTracker, ViewParts),
            AlreadyDroppedLeave(DropTracker, ViewParts),
            AlreadyDroppedIgnore,
            Lose,
        }
        let next = {
            let mut state = self.shared.borrow_mut();
            let already_dropped = state.has_dropped(id);
            if let Some(incoming) = state.incoming_mut(presentation, id) {
                if std::mem::replace(&mut incoming.dropped, true) {
                    return;
                }
                // A dropped hover moves no more.
                incoming.held_position = None;
                let tracker = incoming.tracker.clone();
                let parts = ViewParts::of_incoming(incoming);
                if tracker.drop_begins() {
                    if let Some(offer) = state.offer_mut(id) {
                        offer.answering = None;
                    }
                    DropAction::Deliver(tracker, parts)
                } else {
                    DropAction::AlreadyDroppedLeave(tracker, parts)
                }
            } else if already_dropped {
                DropAction::AlreadyDroppedIgnore
            } else {
                DropAction::Lose
            }
        };
        match next {
            DropAction::AlreadyDroppedIgnore => {}
            DropAction::Lose => {
                // Its hover is gone, so nobody takes the drop, and the OS still waits to hear it.
                self.lose_drop(id);
            }
            DropAction::AlreadyDroppedLeave(tracker, parts) => {
                // Another window already took this drop: leave this window's
                // receivers without clobbering the accepted drop's conclusion.
                let mut failure = ClosePanic::new();
                if let Some(source) = self.source() {
                    failure.invoke(|| {
                        parts.with_view(&source, |view| tracker.finish(view, None));
                    });
                    failure.retire(source);
                }
                parts.retire(&mut failure);
                failure.finish();
            }
            DropAction::Deliver(tracker, parts) => {
                // A receiver failing with the drop does not keep the OS from hearing how it ended,
                // and stays the failure that propagates.
                let mut failure = ClosePanic::new();
                if let Some(source) = self.source() {
                    failure.invoke(|| {
                        parts.with_view(&source, |view| tracker.finish(view, Some(action)));
                    });
                    failure.retire(source);
                }
                parts.retire(&mut failure);
                // The OS is told once every request the target made from the drop has resolved.
                failure.invoke(|| self.conclude_resolved_drops());
                failure.finish();
            }
        }
    }

    /// Nobody takes the drop of `id`: the OS hears so.
    fn lose_drop(&self, id: DataTransferId) {
        let known = {
            let mut state = self.shared.borrow_mut();
            let offer = state.offer_mut(id);
            offer
                .map(|offer| {
                    offer.answering = None;
                    offer.record.requests.drop_unmet();
                })
                .is_some()
        };
        if known {
            self.conclude_resolved_drops();
        } else if let Some(source) = self.source() {
            source.conclude_drop(id, DropConclusion::Failed);
        }
    }

    fn exit_incoming(&self, presentation: PresentationId, id: DataTransferId) {
        let incoming = {
            let mut state = self.shared.borrow_mut();
            let Some(index) = state
                .incoming
                .iter()
                .position(|incoming| incoming.is(presentation, id))
            else {
                return;
            };
            if let Some(offer) = state.offer_mut(id) {
                if offer.over == Some(presentation) {
                    offer.over = None;
                }
                if offer.answering == Some(presentation) {
                    offer.answering = None;
                }
            }
            state.incoming.remove(index)
        };
        let mut failure = ClosePanic::new();
        if !incoming.dropped
            && let Some(source) = self.source()
        {
            failure.invoke(|| {
                let parts = ViewParts::of_incoming(&incoming);
                parts.with_view(&source, |view| incoming.tracker.finish(view, None));
            });
            failure.retire(source);
        }
        // The offer's data may be the last owner of user values: it retires
        // here, outside the table's borrow.
        retire_incoming(incoming, &mut failure);
        // The offer outlives its hover: a dropped one is concluded, and one
        // no window hovers forgotten, once no request of it is in flight.
        failure.invoke(|| self.conclude_resolved_drops());
        failure.finish();
    }

    /// Tell the OS every dropped offer that has no request in flight that the
    /// target is done with it, and whether it has what it asked for. Its hovers
    /// go with it: one that did not take the drop leaves its receivers. An offer
    /// no window hovers, never dropped, goes once its last request resolves.
    fn conclude_resolved_drops(&self) {
        let (done, hovers) = {
            let mut state = self.shared.borrow_mut();
            let done: Vec<(DataTransferId, DropConclusion)> = state
                .offers
                .iter()
                .filter_map(|offer| Some((offer.id, offer.record.requests.conclusion()?)))
                .collect();
            let abandoned: Vec<DataTransferId> = state
                .offers
                .iter()
                .filter(|offer| state.abandoned(offer))
                .map(|offer| offer.id)
                .collect();
            let is_done = |id| done.iter().any(|(done, _)| *done == id);
            state
                .offers
                .retain(|offer| !is_done(offer.id) && !abandoned.contains(&offer.id));
            if done.is_empty() {
                return;
            }
            let (hovers, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut state.incoming)
                .into_iter()
                .partition(|incoming| is_done(incoming.offer.id()));
            state.incoming = kept;
            (done, hovers)
        };
        let mut failure = ClosePanic::new();
        let source = self.source();
        for incoming in hovers {
            if !incoming.dropped
                && let Some(source) = &source
            {
                failure.invoke(|| {
                    let parts = ViewParts::of_incoming(&incoming);
                    parts.with_view(source, |view| incoming.tracker.finish(view, None));
                });
            }
            retire_incoming(incoming, &mut failure);
        }
        for (id, conclusion) in done {
            if let Some(source) = &source {
                failure.invoke(|| source.conclude_drop(id, conclusion));
            }
        }
        failure.retire(source);
        failure.finish();
    }
}

/// A drag a tick advanced: a session of this runtime or an OS offer.
#[derive(Clone, Copy)]
enum HoveringDrag {
    Session(usize, DragSessionId),
    Offer(PresentationId, DataTransferId),
}

/// Removes a freshly inserted session entry if `DragHandle::start` unwinds
/// (for example in the presentation's cursor callback) before returning a
/// [`DragSession`].
struct StartGuard<'a> {
    shared: &'a Shared,
    slot: usize,
    id: DragSessionId,
    armed: bool,
}

impl Drop for StartGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let removed = {
            let mut state = self.shared.borrow_mut();
            if state.entry(self.slot, self.id).is_some() {
                state.entries.try_remove(self.slot)
            } else {
                None
            }
        };
        if let Some(entry) = removed {
            let mut failure = ClosePanic::new();
            retire_entry(entry, &mut failure);
            failure.finish();
        }
    }
}

/// Everything a [`DragView`] borrows, owned, so the view outlives no borrow.
pub(super) struct ViewParts {
    data: Option<Rc<SessionData>>,
    offer: Option<DataTransferOffer>,
    key: Option<DragSessionKey>,
    scope: DragScope,
    allowed: TransferActions,
    pointer: PointerKind,
}

impl ViewParts {
    pub(super) fn retire(self, failure: &mut ClosePanic) {
        let Self {
            data, offer, scope, ..
        } = self;
        if let Some(data) = data {
            SessionData::retire(data, failure);
        }
        failure.retire(offer);
        failure.retire(scope);
    }
}

impl ViewParts {
    pub(super) fn of_entry(state: &DragSessions, entry: &Entry) -> Self {
        Self {
            data: Some(Rc::clone(&entry.data)),
            offer: None,
            key: Some(state.key_of(entry.id)),
            scope: scope_over(entry, entry.over),
            allowed: entry.allowed.within_app,
            pointer: pointer_kind(entry.pointer),
        }
    }

    fn of_incoming(incoming: &Incoming) -> Self {
        let allowed = match incoming.source_allowed {
            Some(within) => within & incoming.os_allowed,
            None => incoming.os_allowed,
        };
        Self {
            data: incoming.data.clone(),
            offer: Some(incoming.offer.clone()),
            key: incoming.key,
            scope: incoming.scope,
            allowed,
            pointer: incoming.pointer,
        }
    }

    pub(super) fn with_view<R>(
        &self,
        source: &Rc<dyn DragTransport>,
        run: impl FnOnce(&DragView<'_>) -> R,
    ) -> R {
        let view = DragView {
            data: self.data.as_deref(),
            offer: self.offer.as_ref(),
            key: self.key,
            scope: self.scope,
            allowed: self.allowed,
            source: self.offer.is_some().then_some(source),
            asker: None,
            pointer: self.pointer,
        };
        run(&view)
    }
}

/// A weak handle to a runtime's drag machinery, for source code.
#[derive(Clone)]
pub struct DragHandle {
    shared: WeakShared,
}

impl std::fmt::Debug for DragHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DragHandle").finish_non_exhaustive()
    }
}

impl DragHandle {
    pub(super) fn shared(&self) -> Option<Shared> {
        self.shared.upgrade()
    }

    /// Start a session.
    ///
    /// # Errors
    ///
    /// Every [`DragError`] a configuration can earn, or
    /// [`DragError::SessionClosed`] when the runtime is gone.
    pub fn start(&self, start: DragStart) -> Result<DragSession, DragError> {
        let shared = self.shared.upgrade().ok_or(DragError::SessionClosed)?;
        if shared.borrow().stopped {
            return Err(DragError::SessionClosed);
        }
        let entry = admit_start(&shared, start)?;
        let (id, timing, cursor) = (entry.id, entry.timing, entry.cursor.clone());
        let slot = shared.borrow_mut().entries.insert(entry);
        let mut guard = StartGuard {
            shared: &shared,
            slot,
            id,
            armed: true,
        };
        // An at-start backend decides now; a failed start leaves no session.
        if matches!(timing, OsDragStart::AtStart)
            && let Err(error) = escalate(&shared, slot, id, DragMoment::Start, Siblings::ByOs)
        {
            return Err(error);
        }
        // A drag that stays in its window shows that it holds the item.
        if let Some(cursor) = cursor
            && matches!(
                shared.borrow().entry(slot, id).map(|entry| &entry.phase),
                Some(DragPhase::Armed)
            )
        {
            cursor.show(CursorIcon::Grabbing);
        }
        guard.armed = false;
        Ok(DragSession {
            shared: Rc::downgrade(&shared),
            slot,
            id,
        })
    }

    /// Start a session that no pointer moves: a cut (`action` is
    /// [`TransferActions::MOVE`]) or copy held for the next paste, the
    /// keyboard's and assistive technology's way to drag. It replaces, and
    /// cancels, the transfer held before it; it never becomes an OS session.
    pub(super) fn hold(
        &self,
        start: DragStart,
        action: TransferActions,
    ) -> Result<DragSession, DragError> {
        if single_action(action) != Some(action) || !start.allowed.within_app.contains(action) {
            return Err(DragError::NoAllowedActions);
        }
        let session = self.start(start.reach(DragReach::Window))?;
        let shared = session.shared()?;
        let replaced = {
            let mut state = shared.borrow_mut();
            if let Some(entry) = state.entry_mut(session.slot, session.id) {
                entry.held = Some(action);
            }
            state
                .held
                .replace((session.slot, session.id))
                .filter(|held| *held != (session.slot, session.id))
        };
        if let Some((slot, id)) = replaced {
            cancel_session(&shared, slot, id);
        }
        Ok(session)
    }

    /// Drop the held transfer on the receiver `target` names, as a drag
    /// released over it would: it is entered at `at`, answers, and takes the
    /// drop when it accepts the held action, or is left. `presentation` is
    /// the receiver's. Returns the action the receiver took; `None` when
    /// nothing is held, the ticket names no receiver, or it declined, in
    /// which case the transfer stays held, or when it did not get the data it
    /// asked for, which ends the transfer cancelled.
    ///
    /// Runs in the owner's lane scope, where key and action dispatch run.
    pub(super) fn paste(
        &self,
        presentation: PresentationId,
        target: LocalPayloadTarget,
        at: DragPoint,
    ) -> Option<TransferActions> {
        let shared = self.shared.upgrade()?;
        let (slot, id, action, tracker, parts) = {
            let mut state = shared.borrow_mut();
            let (slot, id) = state.held?;
            let entry = state.entry(slot, id)?;
            if !matches!(entry.phase, DragPhase::Armed) {
                return None;
            }
            let action = entry.held?;
            let mut parts = ViewParts::of_entry(&state, entry);
            // A cut pastes as a move and a copy as a copy, whatever else the
            // receiver could do with the drag.
            parts.allowed = action;
            if entry.source != presentation {
                parts.scope = DragScope::Runtime;
            }
            let tracker = entry.tracker.clone();
            // Detach `state.held` before callbacks so a re-entrant `paste`
            // cannot mutate this tracker and a `hold` inside `dropped()`
            // stages a new transfer without cancelling this one.
            state.held = None;
            (slot, id, action, tracker, parts)
        };
        let restore_held = |shared: &Shared| {
            let mut state = shared.borrow_mut();
            if state.held.is_none()
                && state
                    .entry(slot, id)
                    .is_some_and(|entry| matches!(entry.phase, DragPhase::Armed))
            {
                state.held = Some((slot, id));
            }
        };
        let Some(lane) = target.lane_handle().ok() else {
            restore_held(&shared);
            return None;
        };
        let Some(receiver) = lane
            .resolve_local_payload(target.clone())
            .ok()
            .and_then(|payload| payload.downcast::<DropReceiverSlot>().ok())
        else {
            restore_held(&shared);
            return None;
        };
        let hit = ResolvedReceiver {
            key: target,
            receiver: Rc::clone(&receiver.0),
            local: at.local,
            lane,
        };
        drop(receiver);
        let mut failure = ClosePanic::new();
        let accepted = failure
            .invoke(|| {
                parts.with_view(&no_source(), |view| {
                    tracker.update(vec![hit], view, at.global, at.time)
                })
            })
            .flatten();
        if accepted.is_some() {
            let mut state = shared.borrow_mut();
            if let Some(entry) = state.entry_mut(slot, id)
                && matches!(entry.phase, DragPhase::Armed)
            {
                entry.phase = DragPhase::Dropping;
            }
        }
        let finished =
            failure.invoke(|| parts.with_view(&no_source(), |view| tracker.finish(view, accepted)));
        // Only conclude when a drop was actually attempted (`accepted.is_some()`).
        // When the receiver declined (`accepted.is_none()`), keep the transfer
        // held even if its `drag_left` panicked.
        let outcome = if accepted.is_some() {
            match finished {
                Some(DropDisposition::NoRecipient) => None,
                _ => Some(drop_outcome(&tracker, action)),
            }
        } else {
            None
        };
        if let Some(outcome) = outcome {
            failure.invoke(|| conclude(&shared, slot, id, outcome));
        } else {
            // The receiver declined: keep the transfer held unless its handle
            // was dropped while `Dropping` or a re-entrant `hold()` already
            // replaced `state.held` with a newer transfer (in which case this
            // transfer must conclude cancelled rather than stay orphaned).
            let (declined, should_cancel) = {
                let mut state = shared.borrow_mut();
                let released = state.entry(slot, id).is_some_and(|entry| entry.released);
                let live_for_restore = state.entry(slot, id).is_some_and(|entry| {
                    matches!(entry.phase, DragPhase::Armed | DragPhase::Dropping)
                });
                if live_for_restore && (released || state.held.is_some()) {
                    (None, true)
                } else {
                    let declined = state.entry_mut(slot, id).map(|entry| {
                        if matches!(entry.phase, DragPhase::Dropping) {
                            entry.phase = DragPhase::Armed;
                        }
                        std::mem::take(&mut entry.tracker)
                    });
                    if state.held.is_none()
                        && state
                            .entry(slot, id)
                            .is_some_and(|entry| matches!(entry.phase, DragPhase::Armed))
                    {
                        state.held = Some((slot, id));
                    }
                    (declined, false)
                }
            };
            failure.retire(declined);
            if should_cancel {
                failure.invoke(|| conclude(&shared, slot, id, DragOutcome::Cancelled));
            }
        }
        parts.retire(&mut failure);
        failure.finish();
        match outcome {
            Some(DragOutcome::Dropped { action }) => Some(action),
            Some(DragOutcome::Cancelled) | None => None,
        }
    }
}

/// One drag, as its source holds it.
///
/// Dropping the last handle of a drag that still runs in its window cancels it;
/// one the OS runs continues until the OS ends it.
pub struct DragSession {
    shared: WeakShared,
    slot: usize,
    id: DragSessionId,
}

impl std::fmt::Debug for DragSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DragSession")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl DragSession {
    pub(super) fn of(shared: &Shared, slot: usize, id: DragSessionId) -> Self {
        Self {
            shared: Rc::downgrade(shared),
            slot,
            id,
        }
    }

    fn shared(&self) -> Result<Shared, DragError> {
        self.shared.upgrade().ok_or(DragError::SessionClosed)
    }

    /// The session's identity within its runtime.
    #[must_use]
    pub fn id(&self) -> DragSessionId {
        self.id
    }

    /// The session's identity across presentations and processes.
    ///
    /// # Errors
    ///
    /// [`DragError::SessionClosed`] when the runtime is gone.
    pub fn key(&self) -> Result<DragSessionKey, DragError> {
        Ok(self.shared()?.borrow().key_of(self.id))
    }

    /// What the session is doing.
    ///
    /// # Errors
    ///
    /// [`DragError::SessionClosed`] when the runtime is gone.
    pub fn stage(&self) -> Result<DragStage, DragError> {
        let shared = self.shared()?;
        let state = shared.borrow();
        let entry = state
            .entry(self.slot, self.id)
            .ok_or(DragError::SessionClosed)?;
        Ok(match entry.phase {
            DragPhase::Armed => DragStage::Armed,
            DragPhase::InWindow { .. } | DragPhase::Dropping => DragStage::InWindow,
            DragPhase::EscalationPending => DragStage::EscalationPending,
            DragPhase::System { .. } => DragStage::System,
            DragPhase::Concluded { .. } => DragStage::Concluded,
        })
    }

    /// How the session ended, once it has.
    #[must_use]
    pub fn outcome(&self) -> Option<DragOutcome> {
        let shared = self.shared.upgrade()?;
        let state = shared.borrow();
        match state.entry(self.slot, self.id)?.phase {
            DragPhase::Concluded { outcome } => Some(outcome),
            _ => None,
        }
    }

    /// The pointer moved to `global` (window space) at `time`.
    ///
    /// # Errors
    ///
    /// [`DragError::SessionClosed`] once the session is over.
    pub fn pointer_moved(
        &self,
        global: Offset<f64>,
        time: Option<EventTime>,
    ) -> Result<MoveOutcome, DragError> {
        move_session(&self.shared()?, self.slot, self.id, global, time)
    }

    /// The contact lifted at `global`: the drop. `None` when the OS owns the
    /// drag and decides how it ends.
    ///
    /// # Errors
    ///
    /// [`DragError::SessionClosed`] once the session is over.
    pub fn pointer_released(
        &self,
        global: Offset<f64>,
        time: Option<EventTime>,
    ) -> Result<Option<DragOutcome>, DragError> {
        release_session(&self.shared()?, self.slot, self.id, global, time)
    }

    /// Cancel the drag (Escape, the contact was cancelled). Every receiver it
    /// entered gets its leave. A drag the OS runs is not cancelled from here, nor a drop that a
    /// receiver is taking.
    ///
    /// # Errors
    ///
    /// [`DragError::SessionClosed`] once the session is over.
    pub fn cancel(&self) -> Result<(), DragError> {
        let shared = self.shared()?;
        {
            let state = shared.borrow();
            let Some(entry) = state.entry(self.slot, self.id) else {
                return Err(DragError::SessionClosed);
            };
            if matches!(
                entry.phase,
                DragPhase::Dropping | DragPhase::Concluded { .. }
            ) || entry.tracker.is_dropping()
            {
                return Err(DragError::SessionClosed);
            }
        }
        cancel_session(&shared, self.slot, self.id);
        Ok(())
    }
}

impl Drop for DragSession {
    fn drop(&mut self) {
        let Some(shared) = self.shared.upgrade() else {
            return;
        };
        let live = {
            let mut state = shared.borrow_mut();
            let Some(entry) = state.entry_mut(self.slot, self.id) else {
                return;
            };
            entry.released = true;
            match entry.phase {
                DragPhase::Armed | DragPhase::InWindow { .. } | DragPhase::EscalationPending => {
                    !entry.tracker.is_dropping()
                }
                DragPhase::Dropping | DragPhase::System { .. } => false,
                DragPhase::Concluded { .. } => {
                    let removed = state.entries.try_remove(self.slot);
                    drop(state);
                    if let Some(removed) = removed {
                        let mut failure = ClosePanic::new();
                        retire_entry(removed, &mut failure);
                        failure.finish();
                    }
                    return;
                }
            }
        };
        if live {
            cancel_session(&shared, self.slot, self.id);
        }
    }
}

/// What a move needs of a session, cloned out of the table.
struct Running {
    tracker: DropTracker,
    parts: ViewParts,
    hit_test: Option<HitTestHandle>,
    kind: PointerKind,
    window: Option<std::rc::Weak<dyn PlatformWindow>>,
    observer: Option<Rc<dyn DragObserver>>,
    cursor: Option<Rc<DragCursor>>,
    stage_system: bool,
    stage_escalating: bool,
    accepted: Option<TransferActions>,
    reach: DragReach,
    source: PresentationId,
    over: PresentationId,
}

fn running(shared: &Shared, slot: usize, id: DragSessionId) -> Result<Running, DragError> {
    let state = shared.borrow();
    let entry = state.entry(slot, id).ok_or(DragError::SessionClosed)?;
    if matches!(
        entry.phase,
        DragPhase::Dropping | DragPhase::Concluded { .. }
    ) {
        return Err(DragError::SessionClosed);
    }
    let accepted = match entry.phase {
        DragPhase::InWindow { accepted } => accepted,
        _ => None,
    };
    Ok(Running {
        tracker: entry.tracker.clone(),
        parts: ViewParts::of_entry(&state, entry),
        hit_test: entry.hit_test.clone(),
        kind: pointer_kind(entry.pointer),
        window: entry.window.clone(),
        observer: entry.observer.clone(),
        cursor: entry.cursor.clone(),
        stage_system: matches!(entry.phase, DragPhase::System { .. }),
        stage_escalating: matches!(entry.phase, DragPhase::EscalationPending),
        accepted,
        reach: entry.reach,
        source: entry.source,
        over: entry.over,
    })
}

/// How a receiver in `presentation` sees `entry`'s drag.
fn scope_over(entry: &Entry, presentation: PresentationId) -> DragScope {
    if presentation == entry.source {
        DragScope::Window
    } else {
        DragScope::Runtime
    }
}

/// Whether the sessions of a runtime reach its other presentations themselves,
/// or only through an OS session.
#[derive(Clone, Copy)]
pub(super) enum Siblings {
    /// The backend placed the pointer: a sibling window under it is reached on
    /// the source's capture, so none needs an OS session.
    InProcess,
    /// The backend cannot place its windows; only the OS reaches a sibling.
    ByOs,
}

/// Where a drag's pointer is, for the receivers it reaches.
enum Over {
    /// Over the content of `presentation` of the source's runtime, at
    /// `position` in that window's coordinates.
    Presentation {
        presentation: PresentationId,
        hit_test: Option<HitTestHandle>,
        position: Offset<f64>,
    },
    /// Past the window's edge while the tree is busy, so nothing says yet whether a popup of the
    /// window is there.
    Unanswered,
    /// Over nothing the runtime reaches without the OS.
    Beyond(Siblings),
}

/// Where `global`, in the source window's coordinates, lies for a session.
fn locate(shared: &Shared, running: &Running, global: Offset<f64>) -> Over {
    let source = running.source;
    let hit_test = running.hit_test.clone().or_else(|| {
        let state = shared.borrow();
        state
            .presentations
            .iter()
            .find(|surface| surface.presentation == source)
            .map(|surface| surface.hit_test.clone())
    });
    let here = Over::Presentation {
        presentation: source,
        hit_test,
        position: global,
    };
    let window = running.window.as_ref().and_then(std::rc::Weak::upgrade);
    let Some(window) = window else {
        return here;
    };
    let size = window.state().content_size.get();
    let inside =
        global.dx >= 0.0 && global.dy >= 0.0 && global.dx <= size.width && global.dy <= size.height;
    if inside {
        return here;
    }
    // A popup of the window is the window's, past its edge too. A busy tree does not say, and an
    // escalation cannot be taken back, so the drag waits for one that does.
    if let Over::Presentation {
        hit_test: Some(hit_test),
        ..
    } = &here
    {
        match hit_test.shows_popup_at(global) {
            Ok(true) => return here,
            Ok(false) => {}
            Err(error) => {
                tracing::debug!(?error, "the window's popups are unavailable past its edge");
                return Over::Unanswered;
            }
        }
    }
    // A reorder never leaves its window, and so never looks for another.
    if running.reach == DragReach::Window {
        return Over::Beyond(Siblings::ByOs);
    }
    match window.window_at(flui_foundation::geometry::Point::new(global.dx, global.dy)) {
        WindowAt::Unknown => Over::Beyond(Siblings::ByOs),
        WindowAt::Window { window, position } => {
            let state = shared.borrow();
            let surface = state
                .presentations
                .iter()
                .find(|surface| surface.window == window);
            match surface {
                Some(surface) if surface.presentation == source => here,
                Some(surface) => Over::Presentation {
                    presentation: surface.presentation,
                    hit_test: Some(surface.hit_test.clone()),
                    position: Offset::new(position.x, position.y),
                },
                // Another runtime's window, or one whose presentation closed.
                None => Over::Beyond(Siblings::InProcess),
            }
        }
        _ => Over::Beyond(Siblings::InProcess),
    }
}

/// A no-op view source: a window-scope view never asks the platform.
pub(super) fn no_source() -> Rc<dyn DragTransport> {
    Rc::new(flui_platform::transfer::NullDragTransport)
}

fn move_session(
    shared: &Shared,
    slot: usize,
    id: DragSessionId,
    global: Offset<f64>,
    time: Option<EventTime>,
) -> Result<MoveOutcome, DragError> {
    move_session_tracked(shared, slot, id, global, time).map(|(outcome, _)| outcome)
}

fn move_session_tracked(
    shared: &Shared,
    slot: usize,
    id: DragSessionId,
    global: Offset<f64>,
    time: Option<EventTime>,
) -> Result<(MoveOutcome, bool), DragError> {
    let running = running(shared, slot, id)?;
    if running.stage_system {
        return Ok((MoveOutcome::OsOwned, true));
    }
    if running.stage_escalating {
        return Ok((MoveOutcome::Escalating, true));
    }
    {
        let mut state = shared.borrow_mut();
        if let Some(entry) = state.entry_mut(slot, id) {
            if matches!(entry.phase, DragPhase::Armed) {
                entry.phase = DragPhase::InWindow { accepted: None };
            }
            entry.last_position = Some(global);
        }
    }
    // The debts this move's answer replaces: a receiver the move itself runs can owe a newer one.
    let replaced = running.tracker.owed_withdrawal();
    let mut outcome = None;
    let mut hits = Vec::new();
    let over = locate(shared, &running, global);
    let mut parts = running.parts;
    let mut at = global;
    let mut failure = ClosePanic::new();
    let mut run_update = true;
    match over {
        // The targets stay as the last answered move left them.
        Over::Unanswered => return Ok((MoveOutcome::Tracking(running.accepted), false)),
        Over::Beyond(siblings) => {
            if let Some(entry) = shared.borrow_mut().entry_mut(slot, id) {
                entry.over = entry.source;
            }
            match escalate(shared, slot, id, DragMoment::LeavesWindow, siblings) {
                Ok(true) => {
                    return Ok((MoveOutcome::Escalating, true));
                }
                Ok(false) => {}
                Err(error) => {
                    failure.invoke(|| tell_refusal(shared, slot, id, error));
                    outcome = Some(MoveOutcome::Refused(error));
                }
            }
        }
        Over::Presentation {
            presentation,
            hit_test,
            position,
        } => {
            if let Some(hit_test) = &hit_test {
                match hit_test.hit_test_at(position, running.kind) {
                    Ok(snapshot) => {
                        let resolved = receivers_on_path(snapshot.path(), position);
                        failure.retire(snapshot);
                        match resolved {
                            Ok(resolved) => hits = resolved,
                            Err(error) => {
                                failure.invoke(|| {
                                    tracing::debug!(
                                        ?error,
                                        "drag hit targets unavailable; keeping the last targets"
                                    );
                                });
                                parts.retire(&mut failure);
                                failure.retire(running.observer);
                                failure.finish();
                                return Ok((MoveOutcome::Tracking(running.accepted), false));
                            }
                        }
                    }
                    Err(error) => {
                        failure.invoke(|| {
                            tracing::debug!(
                                ?error,
                                "drag hit test unavailable; keeping the last targets"
                            );
                        });
                        parts.retire(&mut failure);
                        failure.retire(running.observer);
                        failure.finish();
                        return Ok((MoveOutcome::Tracking(running.accepted), false));
                    }
                }
            }
            if presentation != running.over {
                // Crossing into another window: the last window's receivers
                // leave, seeing the drag as they saw it, before any receiver of
                // the new one enters.
                let moves_before = running.tracker.moves();
                let _ = failure.invoke(|| {
                    parts.with_view(&no_source(), |view| {
                        running.tracker.update(Vec::new(), view, position, time)
                    })
                });
                let can_enter_target = {
                    let mut state = shared.borrow_mut();
                    let still_attached = presentation == running.source
                        || state
                            .presentations
                            .iter()
                            .any(|surface| surface.presentation == presentation);
                    let no_reentrant_move = running.tracker.moves() == moves_before + 1;
                    if still_attached
                        && no_reentrant_move
                        && let Some(entry) = state.entry_mut(slot, id)
                        && matches!(entry.phase, DragPhase::InWindow { .. })
                    {
                        entry.over = presentation;
                        parts.scope = scope_over(entry, presentation);
                        true
                    } else {
                        false
                    }
                };
                if !can_enter_target {
                    run_update = false;
                }
            }
            at = position;
        }
    }
    let update_succeeded = if run_update {
        failure
            .invoke(|| {
                parts.with_view(&no_source(), |view| {
                    running.tracker.update(hits, view, at, time)
                })
            })
            .is_some()
    } else {
        for hit in hits {
            failure.retire(hit);
        }
        true
    };
    let accepted = running.tracker.accepted_action();
    let in_window = {
        let mut state = shared.borrow_mut();
        match state.entry_mut(slot, id) {
            Some(entry) if matches!(entry.phase, DragPhase::InWindow { .. }) => {
                entry.phase = DragPhase::InWindow { accepted };
                true
            }
            _ => false,
        }
    };
    // The session's phase holds this move's answer now, which replaces the withdrawals owed before
    // it.
    if let Some(replaced) = replaced {
        running.tracker.withdrawal_passed_on(replaced);
    }
    if in_window && let Some(cursor) = &running.cursor {
        failure.invoke(|| cursor.show(drag_cursor(running.tracker.is_over_receiver(), accepted)));
    }
    let still_in_window = in_window
        && shared
            .borrow()
            .entry(slot, id)
            .is_some_and(|entry| matches!(entry.phase, DragPhase::InWindow { .. }));
    if let Some(observer) = running.observer {
        if update_succeeded && still_in_window {
            failure.invoke(|| {
                observer.moved(DragPoint {
                    global,
                    local: global,
                    time,
                });
            });
        }
        failure.retire(observer);
    }
    parts.retire(&mut failure);
    failure.finish();
    Ok((outcome.unwrap_or(MoveOutcome::Tracking(accepted)), true))
}

fn tell_refusal(shared: &Shared, slot: usize, id: DragSessionId, error: DragError) {
    let observer = {
        let mut state = shared.borrow_mut();
        let Some(entry) = state.entry_mut(slot, id) else {
            return;
        };
        if std::mem::replace(&mut entry.refusal_told, true) {
            return;
        }
        entry.observer.clone()
    };
    if let Some(observer) = observer {
        observer.escalation_refused(error);
    }
}

fn release_session(
    shared: &Shared,
    slot: usize,
    id: DragSessionId,
    global: Offset<f64>,
    time: Option<EventTime>,
) -> Result<Option<DragOutcome>, DragError> {
    // A receiver that panics does not keep the session from ending: the
    // panic propagates once the source has been told. A drop whose receiver
    // failed or went without the data ends cancelled, so a source that moves
    // keeps its item.
    let mut failure = ClosePanic::new();
    let last_move_held =
        match failure.invoke(|| move_session_tracked(shared, slot, id, global, time)) {
            Some(Err(error)) => {
                failure.finish();
                return Err(error);
            }
            Some(Ok((MoveOutcome::OsOwned, _))) => {
                failure.finish();
                return Ok(None);
            }
            Some(Ok((MoveOutcome::Escalating, _))) => {
                // Released before the host entered the OS session: nothing to drop.
                failure.invoke(|| cancel_session(shared, slot, id));
                failure.finish();
                return Ok(Some(DragOutcome::Cancelled));
            }
            Some(Ok((MoveOutcome::Tracking(_) | MoveOutcome::Refused(_), answered))) => answered,
            None => false,
        };
    let running = match running(shared, slot, id) {
        Ok(running) => running,
        Err(error) => {
            failure.finish();
            return Err(error);
        }
    };
    // A re-entrant callback inside `move_session` may have escalated the
    // session into the OS: once the OS owns it, release ends nothing here.
    if running.stage_system {
        running.parts.retire(&mut failure);
        failure.finish();
        return Ok(None);
    }
    // The targets kept through a move nothing answered are not where the pointer is.
    let last_move_held =
        last_move_held && !matches!(locate(shared, &running, global), Over::Unanswered);
    let accepted = {
        let mut state = shared.borrow_mut();
        match state.entry_mut(slot, id) {
            Some(entry) => {
                let accepted = match entry.phase {
                    DragPhase::InWindow { accepted } if last_move_held => accepted,
                    _ => None,
                };
                entry.phase = DragPhase::Dropping;
                accepted
            }
            None => None,
        }
    };
    failure.invoke(|| {
        running
            .parts
            .with_view(&no_source(), |view| running.tracker.finish(view, accepted))
    });
    let outcome = accepted.map_or(DragOutcome::Cancelled, |action| {
        drop_outcome(&running.tracker, action)
    });
    failure.invoke(|| conclude(shared, slot, id, outcome));
    running.parts.retire(&mut failure);
    failure.finish();
    Ok(Some(outcome))
}

/// What the source of a session dropped for `action` is told: a move takes its item away only where
/// the target has it. The session's requests are answered as they are made, so nothing is awaited.
fn drop_outcome(tracker: &DropTracker, action: TransferActions) -> DragOutcome {
    match tracker.conclusion() {
        Some(DropConclusion::Taken) => DragOutcome::Dropped { action },
        Some(DropConclusion::Failed) | None => DragOutcome::Cancelled,
    }
}

/// The window a session hovers is closing: its receivers leave now, while its
/// tree still stands, and the drag goes on with no target until it moves.
fn leave_hovered(shared: &Shared, slot: usize, id: DragSessionId) {
    let Ok(running) = running(shared, slot, id) else {
        return;
    };
    {
        let mut state = shared.borrow_mut();
        if let Some(entry) = state.entry_mut(slot, id) {
            entry.over = entry.source;
            if matches!(entry.phase, DragPhase::InWindow { .. }) {
                entry.phase = DragPhase::InWindow { accepted: None };
            }
        }
    }
    let mut failure = ClosePanic::new();
    failure.invoke(|| {
        running.parts.with_view(&no_source(), |view| {
            running
                .tracker
                .update(Vec::new(), view, Offset::new(0.0, 0.0), None)
        });
    });
    // Only update the in-window cursor if the session is still running in a
    // window after `drag_left` (it may have escalated, moved, or concluded).
    let in_window_accepted = {
        let state = shared.borrow();
        match state.entry(slot, id).map(|entry| &entry.phase) {
            Some(DragPhase::InWindow { accepted }) => Some(*accepted),
            _ => None,
        }
    };
    if let Some(accepted) = in_window_accepted
        && let Some(cursor) = &running.cursor
    {
        failure.invoke(|| cursor.show(drag_cursor(running.tracker.is_over_receiver(), accepted)));
    }
    running.parts.retire(&mut failure);
    failure.finish();
}

fn cancel_session(shared: &Shared, slot: usize, id: DragSessionId) {
    let Ok(running) = running(shared, slot, id) else {
        return;
    };
    if running.stage_system || running.tracker.is_dropping() {
        return;
    }
    // Transition out of the mutable in-window phase before invoking `drag_left`
    // so callbacks cannot move, escalate, or re-entrantly conclude the session.
    let withdrawn: VecDeque<_> = {
        let mut state = shared.borrow_mut();
        if let Some(entry) = state.entry_mut(slot, id) {
            entry.phase = DragPhase::Dropping;
        }
        let (withdrawn, kept) = std::mem::take(&mut state.pending)
            .into_iter()
            .partition(|(pending, _)| *pending == id);
        state.pending = kept;
        withdrawn
    };
    let mut failure = ClosePanic::new();
    failure.invoke(|| drop(withdrawn));
    failure.invoke(|| {
        running
            .parts
            .with_view(&no_source(), |view| running.tracker.finish(view, None));
    });
    // An observer failing to hear the end does not replace a receiver's
    // earlier failure.
    failure.invoke(|| conclude(shared, slot, id, DragOutcome::Cancelled));
    running.parts.retire(&mut failure);
    failure.finish();
}

/// Move a session to its last phase, tell its observer and release what it
/// held. Each step runs whatever an earlier one did; the first failure
/// propagates once all have run.
fn conclude(shared: &Shared, slot: usize, id: DragSessionId, outcome: DragOutcome) {
    let (observer, capture, cursor, removed, withdrawn) = {
        let mut state = shared.borrow_mut();
        let Some(entry) = state.entry_mut(slot, id) else {
            return;
        };
        if matches!(entry.phase, DragPhase::Concluded { .. }) {
            return;
        }
        let _ = std::mem::replace(&mut entry.phase, DragPhase::Concluded { outcome });
        let observer = entry.observer.clone();
        let capture = entry.capture.take();
        let cursor = entry.cursor.take();
        let removed = if entry.released {
            state.entries.try_remove(slot)
        } else {
            None
        };
        if state.held == Some((slot, id)) {
            state.held = None;
        }
        let (withdrawn, kept) = std::mem::take(&mut state.pending)
            .into_iter()
            .partition(|(pending, _)| *pending == id);
        state.pending = kept;
        (observer, capture, cursor, removed, withdrawn)
    };
    let mut failure = ClosePanic::new();
    failure.invoke(|| drop(withdrawn));
    if let Some(observer) = observer {
        failure.invoke(|| observer.ended(outcome));
        failure.retire(observer);
    }
    failure.retire(capture);
    if let Some(cursor) = cursor {
        failure.invoke(|| cursor.hide());
    }
    // The entry may hold the last owner of the drag's values.
    if let Some(removed) = removed {
        retire_entry(removed, &mut failure);
    }
    failure.finish();
}

fn retire_entry(entry: Entry, failure: &mut ClosePanic) {
    let Entry {
        data,
        window,
        hit_test,
        capture,
        observer,
        cursor,
        tracker,
        ..
    } = entry;
    tracker.retire(failure);
    failure.retire(tracker);
    failure.retire(observer);
    SessionData::retire(data, failure);
    failure.retire(capture);
    failure.retire(cursor);
    failure.retire(hit_test);
    failure.retire(window);
}

fn retire_incoming(incoming: Incoming, failure: &mut ClosePanic) {
    let Incoming {
        offer,
        scope,
        data,
        tracker,
        ..
    } = incoming;
    tracker.retire(failure);
    failure.retire(tracker);
    if let Some(data) = data {
        SessionData::retire(data, failure);
    }
    failure.retire(offer);
    failure.retire(scope);
}

/// The end hook an OS session's backend holds. It ends the session once:
/// with the outcome the backend reports, or cancelled when the backend drops
/// the hook without reporting one, so a session the OS took always ends.
pub(super) struct OsEnd {
    pub(super) session: SessionRef,
    pub(super) reported: bool,
}

impl OsEnd {
    pub(super) fn report(mut self, end: OsDragEnd) {
        self.reported = true;
        let outcome = match end {
            OsDragEnd::Dropped(action) => DragOutcome::Dropped { action },
            OsDragEnd::Cancelled => DragOutcome::Cancelled,
        };
        end_os_session(&self.session, outcome);
    }
}

impl Drop for OsEnd {
    fn drop(&mut self) {
        if self.reported {
            return;
        }
        let Some(shared) = self.session.shared.upgrade() else {
            return;
        };
        let SessionRef { slot, id, .. } = self.session;
        let idle = {
            let Ok(mut state) = shared.try_borrow_mut() else {
                tracing::error!("BUG: an OS drag's end hook was dropped inside its session table");
                return;
            };
            let Some(entry) = state.entry_mut(slot, id) else {
                return;
            };
            match &mut entry.phase {
                // Whether the start failed is known once it returns.
                DragPhase::System {
                    start: OsStart::Running { end_dropped },
                } => {
                    *end_dropped = true;
                    false
                }
                DragPhase::System {
                    start: OsStart::Idle,
                } => true,
                _ => false,
            }
        };
        if idle {
            // Inside an unwind, the observer's failure is retained.
            let mut failure = ClosePanic::new();
            failure.invoke(|| conclude(&shared, slot, id, DragOutcome::Cancelled));
            failure.finish();
        }
    }
}

/// End `session`'s OS session with `outcome`, while the OS still runs it: a
/// session a refused start sent back to its window ignores the hook.
fn end_os_session(session: &SessionRef, outcome: DragOutcome) {
    let Some(shared) = session.shared.upgrade() else {
        return;
    };
    let system = shared
        .borrow()
        .entry(session.slot, session.id)
        .is_some_and(|entry| matches!(entry.phase, DragPhase::System { .. }));
    if system {
        conclude(&shared, session.slot, session.id, outcome);
    }
}

/// A session's OS start while the backend runs it.
struct StartRunning<'a> {
    session: &'a SessionRef,
    left: bool,
}

impl<'a> StartRunning<'a> {
    fn enter(session: &'a SessionRef) -> Self {
        if let Some(shared) = session.shared.upgrade()
            && let Some(entry) = shared.borrow_mut().entry_mut(session.slot, session.id)
            && let DragPhase::System { start } = &mut entry.phase
        {
            *start = OsStart::Running { end_dropped: false };
        }
        Self {
            session,
            left: false,
        }
    }

    /// The start returned: whether the backend dropped the end hook uncalled.
    fn leave(mut self) -> bool {
        self.left = true;
        self.reset()
    }

    fn reset(&self) -> bool {
        let Some(shared) = self.session.shared.upgrade() else {
            return false;
        };
        let mut state = shared.borrow_mut();
        let Some(entry) = state.entry_mut(self.session.slot, self.session.id) else {
            return false;
        };
        match &mut entry.phase {
            DragPhase::System { start } => {
                let dropped = matches!(start, OsStart::Running { end_dropped: true });
                *start = OsStart::Idle;
                dropped
            }
            _ => false,
        }
    }
}

impl Drop for StartRunning<'_> {
    /// The start panicked: the host refuses the session, which sends it back
    /// to its window.
    fn drop(&mut self) {
        if !self.left {
            let _ = self.reset();
        }
    }
}

impl PendingOsDrag {
    /// The session this request starts.
    #[must_use]
    pub fn key(&self) -> DragSessionKey {
        self.request.terms().key()
    }

    /// Start the OS session through `source`, the drag source of the window
    /// the session leaves; `None` when that window has none, which refuses.
    /// Owner thread, at the outermost quiescent point, with no borrow of the
    /// runtime held: a backend may run the OS's modal loop inside.
    ///
    /// # Errors
    ///
    /// The backend's refusal, or [`DragError::Unsupported`] with no source
    /// ([`UnsupportedReason::NotOnThisPlatform`]).
    /// The host then sends the session back to its window with
    /// [`DragOwner::os_drag_refused`], as it does when the start panics.
    pub fn start(self, source: Option<&dyn PlatformDragSource>) -> Result<(), DragError> {
        let Self {
            request, session, ..
        } = self;
        let running = StartRunning::enter(&session);
        let started = if let Some(source) = source {
            source.start(request)
        } else {
            drop(request);
            Err(Unsupported::new(UnsupportedReason::NotOnThisPlatform).into())
        };
        let end_dropped = running.leave();
        if started.is_ok() && end_dropped {
            // Started, and its end hook dropped without an end: nothing will
            // end it later.
            end_os_session(&session, DragOutcome::Cancelled);
        }
        started
    }
}

/// The session `start` describes, in the table's form and not in it yet.
///
/// # Errors
///
/// Every [`DragError`] a configuration can earn.
pub(super) fn admit_start(shared: &Shared, start: DragStart) -> Result<Entry, DragError> {
    let DragStart {
        source,
        items,
        allowed,
        reach,
        pointer,
        press,
        window,
        hit_test,
        capture,
        observer,
        cursor,
        bounds,
    } = start;
    let cursor = cursor
        .zip(pointer)
        .and_then(|(tracker, pointer)| DragCursor::for_pointer(tracker, pointer))
        .map(Rc::new);
    let reach = reach.unwrap_or_else(|| allowed.derived_reach());
    let data = Rc::new(SessionData::new(items));
    validate_session(allowed, reach, data.has_serialized())?;
    let (timing, available) = window
        .as_ref()
        .and_then(std::rc::Weak::upgrade)
        .and_then(|window| window.drag_source())
        .map_or((OsDragStart::OnLeavingWindow, false), |drag_source| {
            (drag_source.start_timing(), true)
        });
    let id = shared.borrow_mut().mint.next()?;
    Ok(Entry {
        id,
        data,
        allowed,
        reach,
        source,
        pointer,
        press,
        window,
        hit_test,
        capture,
        observer,
        cursor,
        held: None,
        last_position: None,
        bounds,
        tracker: DropTracker::default(),
        over: source,
        phase: DragPhase::Armed,
        timing,
        available,
        refusal_told: false,
        released: false,
    })
}

/// Decide at `moment` whether the session becomes an OS session, and if so
/// record the request for the host and leave every receiver of the window.
fn escalate(
    shared: &Shared,
    slot: usize,
    id: DragSessionId,
    moment: DragMoment,
    siblings: Siblings,
) -> Result<bool, DragError> {
    let Some(escalation_request) = decide(shared, slot, id, moment, siblings)? else {
        return Ok(false);
    };
    let EscalationRequest {
        pending,
        tracker,
        parts,
    } = escalation_request;
    let cursor = {
        let mut state = shared.borrow_mut();
        let Some(entry) = state.entry_mut(slot, id) else {
            drop(state);
            return Err(DragError::SessionClosed);
        };
        entry.phase = DragPhase::EscalationPending;
        let cursor = entry.cursor.clone();
        state.pending.push_back((id, pending));
        cursor
    };
    let mut failure = ClosePanic::new();
    leave_window(&mut failure, &tracker, parts, cursor);
    failure.finish();
    Ok(true)
}
