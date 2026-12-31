//! The headless backend's OS drag session (ADR-0211): a double that plays the
//! operating system's side of a drag, so a test can run a whole drag between
//! windows, or a drag arriving from another application, without a display.
//!
//! The double is the platform's one [`DragTransport`]. A window it
//! serves ([`HeadlessPlatform::with_os_drag`](crate::testing::HeadlessPlatform::with_os_drag))
//! starts a session through its [`PlatformDragSource`]; the test then plays the
//! pointer with [`HeadlessDragAndDrop::hover`], [`drop_here`](HeadlessDragAndDrop::drop_here)
//! and [`cancel`](HeadlessDragAndDrop::cancel). Each step reaches the window under
//! the pointer as a [`DragDropEvent`], the target's answer is cached as drop
//! feedback exactly as a native backend caches it, and the drop's action is
//! resolved from that cache.
//!
//! What the simulated system keeps of drag and drop (the offers it holds open
//! and the session in flight) is the loop's, as the rest of that system is
//! ([`OsDrags`]); the source, a window's drag source and the test's side all
//! play over it.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::DataTransferId;
use flui_foundation::panic::catch;
use flui_platform::transfer::data::{
    DragTransport, DropConclusion, DropFeedback, RepresentationDescriptor, RepresentationIndex,
    TransferError, TransferLimits, TransferRequest,
};
use flui_platform::transfer::drag::{
    DragError, OsDragEnd, OsDragParts, OsDragRequest, OsDragStart, PlatformDragSource,
};
use flui_platform::{Unsupported, UnsupportedReason};

use crate::drag::offers::OfferTable;
use crate::host;
use crate::owner::headless::{
    HeadlessLoop, HeadlessState, HeldPresses, OsDragSession, OsDrags, SimulatedOffers,
};
// The test's side of the simulated system, built with `scripted`.
#[cfg(feature = "scripted")]
use {
    crate::host::Host,
    crate::owner::headless::DragOver,
    crate::platform::HostPlatform,
    flui_foundation::geometry::Point,
    flui_platform::transfer::data::{
        DataTransferOffer, TransferActions, TransferFormat, TransferPayload,
    },
    flui_platform::transfer::drag::OsDragProvider,
    flui_platform::{DragDropEvent, PlatformInput, WindowId},
};

/// The simulated system mints its offers in the table every source does.
impl SimulatedOffers for OfferTable {
    fn mint(&mut self, representations: Arc<[RepresentationDescriptor]>) -> DataTransferId {
        OfferTable::mint(self, representations)
    }

    fn retire(&mut self, id: DataTransferId) {
        // A stale id is a no-op, as the system's every retirement may be.
        let _ = OfferTable::retire(self, id);
    }
}

/// The headless host's drag-and-drop transport: the platform's one
/// data-transfer source, over the drag state of the simulated system, which
/// the loop holds.
pub struct DragDouble {
    drags: Rc<RefCell<OsDrags>>,
}

impl std::fmt::Debug for DragDouble {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DragDouble").finish_non_exhaustive()
    }
}

impl host::Drag<HeadlessLoop> for DragDouble {
    fn data_transfer(owner: &HeadlessLoop) -> Rc<dyn DragTransport> {
        // The headless backend's one source: it serves the drags the test plays
        // through `HeadlessDragAndDrop`; it has no clipboard transport yet.
        // Every handle reads the one state, so an id one minted stays
        // redeemable at every other.
        owner.with_state(|state| {
            Rc::new(Self {
                drags: Rc::clone(&state.drags),
            }) as Rc<dyn DragTransport>
        })
    }
}

impl DragTransport for DragDouble {
    fn request(
        &self,
        id: DataTransferId,
        representation: RepresentationIndex,
        limits: TransferLimits,
    ) -> TransferRequest {
        let provider = self.drags.borrow().open.get(&id).cloned();
        let Some(provider) = provider else {
            return TransferRequest::ready(Err(TransferError::StaleOffer(id)));
        };
        // Asked from inside itself, the provider is already taken.
        let Some(mut serve) = provider.borrow_mut().take() else {
            return TransferRequest::ready(Err(TransferError::SourceGone));
        };
        // A source's failure is contained as the OS contains it: the target
        // sees the transfer fail, and the provider stays for its next request.
        let served = catch(|| serve(representation));
        let displaced = provider.borrow_mut().replace(serve);
        crate::owner::panic_boundary::contain_owner_callback(|| drop(displaced));
        // A failure's payload is discarded, contained, when it drops (ADR-0281).
        let result = served.unwrap_or_else(|_failure| {
            crate::owner::panic_boundary::contain_owner_callback(|| {
                tracing::error!("the drag's provider panicked; the request fails");
            });
            Err(TransferError::SourceGone)
        });
        // The last clone of `provider` may be this one, once the target
        // concluded the drop meanwhile: it retires here, outside every borrow.
        crate::owner::panic_boundary::contain_owner_callback(|| drop(provider));
        let result =
            result.and_then(|payload| limits.enforce(payload.byte_len()).map(|()| payload));
        match &mut self.drags.borrow_mut().held {
            Some(held) => {
                let (request, completer) = TransferRequest::pending();
                held.push((completer, result));
                request
            }
            None => TransferRequest::ready(result),
        }
    }

    fn update_drop_feedback(&self, id: DataTransferId, feedback: DropFeedback) {
        let mut inner = self.drags.borrow_mut();
        if !inner.open.contains_key(&id) {
            return;
        }
        if let Some(over) = inner
            .session
            .as_mut()
            .and_then(|session| session.over.as_mut())
            .filter(|over| over.offer == id)
        {
            over.feedback = feedback;
        }
    }

    fn conclude_drop(&self, id: DataTransferId, conclusion: DropConclusion) {
        let (concluded, dropped) = {
            let mut inner = self.drags.borrow_mut();
            inner.table.retire(id);
            if let Some(over) = inner
                .session
                .as_mut()
                .and_then(|session| session.over.as_mut())
                .filter(|over| over.offer == id)
            {
                over.feedback = DropFeedback::default();
            }
            let dropped = inner
                .session
                .as_ref()
                .and_then(|session| session.dropped.filter(|(offer, _)| *offer == id));
            (inner.open.remove(&id), dropped)
        };
        // After the session ended this is the provider's last clone: its
        // captures are user code, so they retire with no borrow held.
        crate::owner::panic_boundary::contain_owner_callback(|| drop(concluded));
        if let Some((_, action)) = dropped {
            end_session(
                &self.drags,
                match conclusion {
                    DropConclusion::Taken => OsDragEnd::Dropped(action),
                    DropConclusion::Failed => OsDragEnd::Cancelled,
                },
            );
        }
    }
}

/// The running session is over: its source lets go of the data and hears `end`.
fn end_session(drags: &RefCell<OsDrags>, end: OsDragEnd) {
    let session = drags.borrow_mut().session.take();
    let Some(OsDragSession {
        representations,
        provider,
        on_end,
        ..
    }) = session
    else {
        return;
    };
    crate::owner::panic_boundary::contain_owner_callback(|| drop((representations, provider)));
    if let Some(hook) = on_end {
        hook(end);
    }
}

/// The drag source a headless window offers, once a test let the windows
/// start sessions ([`HeadlessPlatform::with_os_drag`](crate::testing::HeadlessPlatform::with_os_drag)).
pub(crate) struct HeadlessDragSource {
    drags: Rc<RefCell<OsDrags>>,
    timing: OsDragStart,
    /// The presses the window holds, as its injected input opened them.
    held: Arc<HeldPresses>,
}

impl HeadlessDragSource {
    /// The drag source of a window opened now in `state`'s system, reading
    /// the window's presses from `held`: none until a test let the windows
    /// start sessions.
    pub(crate) fn of(
        state: &HeadlessState,
        held: Arc<HeldPresses>,
    ) -> Option<Rc<dyn PlatformDragSource>> {
        let timing = state.os_drag_start?;
        Some(Rc::new(Self {
            drags: Rc::clone(&state.drags),
            timing,
            held,
        }))
    }
}

impl PlatformDragSource for HeadlessDragSource {
    fn start_timing(&self) -> OsDragStart {
        self.timing
    }

    fn start(&self, request: OsDragRequest) -> Result<(), DragError> {
        // A press the window no longer holds refuses, as on Windows: the
        // session would start from a later press. A request no decoded press
        // began starts from whatever the test plays.
        if request.press().is_some_and(|press| !self.held.holds(press)) {
            return Err(Unsupported::new(UnsupportedReason::Unavailable).into());
        }
        let OsDragParts {
            terms,
            provider,
            on_end,
            ..
        } = request.into_parts();
        let allowed = terms.allowed();
        let representations = terms.into_representations();
        let mut inner = self.drags.borrow_mut();
        if inner.session.is_some() {
            // One OS session at a time, as on a desktop.
            drop(inner);
            crate::owner::panic_boundary::contain_owner_callback(|| drop((provider, on_end)));
            return Err(Unsupported::new(UnsupportedReason::Unavailable).into());
        }
        inner.session = Some(OsDragSession {
            representations: Arc::from(representations),
            allowed,
            provider: Rc::new(RefCell::new(Some(provider))),
            on_end: Some(on_end),
            over: None,
            dropped: None,
        });
        Ok(())
    }
}

/// The headless platform's drag and drop: whether its windows start OS drag
/// sessions, and the test's side of the simulated system.
#[cfg(feature = "scripted")]
impl<H: Host<Loop = HeadlessLoop>> HostPlatform<H> {
    /// Let this backend's windows start OS drag sessions, starting them at
    /// `timing` (desktop: `OnLeavingWindow`; iOS: `AtLift`; the web: `AtStart`), and
    /// report outgoing drags `Native`. Without it its windows have no drag
    /// source, as a Linux/X11 window has none. The test plays the OS through
    /// [`drag_and_drop`](Self::drag_and_drop).
    #[must_use]
    pub fn with_os_drag(self, timing: OsDragStart) -> Self {
        self.owner().with_state(|state| {
            state.os_drag_start = Some(timing);
            state.input_availability = state
                .input_availability
                .to_builder()
                .outgoing_drag(flui_platform::Availability::Native)
                .build();
        });
        self
    }

    /// The simulated OS side of drag-and-drop, valid across [`Platform::run`](crate::Platform::run).
    #[must_use]
    pub fn drag_and_drop(&self) -> HeadlessDragAndDrop {
        HeadlessDragAndDrop::of(&self.owner().state)
    }
}

/// Plays the operating system's side of a drag on a [`HeadlessPlatform`](crate::testing::HeadlessPlatform).
#[cfg(feature = "scripted")]
#[derive(Clone)]
pub struct HeadlessDragAndDrop {
    drags: Rc<RefCell<OsDrags>>,
    /// The system whose windows a step reaches.
    system: std::rc::Weak<std::cell::RefCell<HeadlessState>>,
}

#[cfg(feature = "scripted")]
impl std::fmt::Debug for HeadlessDragAndDrop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeadlessDragAndDrop")
            .field("active", &self.is_active())
            .finish_non_exhaustive()
    }
}

#[cfg(feature = "scripted")]
impl HeadlessDragAndDrop {
    /// The OS side of the simulated system whose state is `system`.
    pub(crate) fn of(system: &std::rc::Rc<std::cell::RefCell<HeadlessState>>) -> Self {
        Self {
            drags: Rc::clone(&system.borrow().drags),
            system: std::rc::Rc::downgrade(system),
        }
    }

    /// Deliver `event` to `window`: `false` when it is closed.
    fn deliver(&self, window: WindowId, event: DragDropEvent) -> bool {
        let system = self.system.upgrade();
        // The windows are the window feature's, which the loop holds without
        // naming them: their callbacks are what the drag reaches.
        let windows = system.map(|system| Rc::clone(&system.borrow().windows));
        let callbacks = windows.and_then(|windows| windows.delivery_of(window));
        let Some(callbacks) = callbacks else {
            return false;
        };
        // No borrow is held: the window's callback reenters the runtime.
        callbacks.dispatch_input(PlatformInput::DragDrop(event));
        true
    }

    /// Whether an OS drag session is running.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.drags.borrow().session.is_some()
    }

    /// The representations the running session offers.
    #[must_use]
    pub fn offered(&self) -> Option<Vec<RepresentationDescriptor>> {
        self.drags
            .borrow()
            .session
            .as_ref()
            .map(|session| session.representations.to_vec())
    }

    /// The actions the running session advertises to its targets.
    #[must_use]
    pub fn advertised(&self) -> Option<TransferActions> {
        self.drags
            .borrow()
            .session
            .as_ref()
            .map(|session| session.allowed)
    }

    /// How many offers the OS still holds open: the one under the pointer, and
    /// every dropped one whose target has not concluded it yet.
    #[must_use]
    pub fn open_offers(&self) -> usize {
        self.drags.borrow().open.len()
    }

    /// The source answers what it is asked from here on only at
    /// [`answer_held`](Self::answer_held), as one does that reads its data from
    /// another process: a request is outstanding until then.
    pub fn hold_answers(&self) {
        self.drags.borrow_mut().held.get_or_insert_default();
    }

    /// The source gives the answers it held, and holds the next ones.
    pub fn answer_held(&self) {
        let held = self.drags.borrow_mut().held.as_mut().map(std::mem::take);
        // A target's waker is user code: it is woken with no borrow held.
        for (completer, answer) in held.into_iter().flatten() {
            completer.complete(answer);
        }
    }

    /// The answer the window under the pointer cached for the OS.
    #[must_use]
    pub fn cached_feedback(&self) -> Option<DropFeedback> {
        self.drags
            .borrow()
            .session
            .as_ref()
            .and_then(|session| session.over.as_ref())
            .map(|over| over.feedback)
    }

    /// Start a drag that comes from another application, offering `payloads` in
    /// order and allowing `allowed`. Its windows see an offer with no FLUI identity.
    ///
    /// # Errors
    ///
    /// [`DragError::Unsupported`] (`Unavailable`) while another session runs: the OS runs one
    /// at a time.
    pub fn start_foreign(
        &self,
        payloads: Vec<(TransferFormat, TransferPayload)>,
        allowed: TransferActions,
    ) -> Result<(), DragError> {
        let representations: Vec<RepresentationDescriptor> = payloads
            .iter()
            .map(|(format, payload)| RepresentationDescriptor {
                format: format.clone(),
                declared_len: Some(payload.byte_len()),
            })
            .collect();
        let payloads: Vec<TransferPayload> =
            payloads.into_iter().map(|(_, payload)| payload).collect();
        let served: OsDragProvider = Box::new(move |RepresentationIndex(index)| {
            payloads
                .get(usize::from(index))
                .cloned()
                .ok_or(TransferError::Cancelled)
        });
        let mut inner = self.drags.borrow_mut();
        if inner.session.is_some() {
            drop(inner);
            drop(served);
            return Err(Unsupported::new(UnsupportedReason::Unavailable).into());
        }
        inner.session = Some(OsDragSession {
            representations: Arc::from(representations),
            allowed,
            provider: Rc::new(RefCell::new(Some(served))),
            on_end: None,
            over: None,
            dropped: None,
        });
        Ok(())
    }

    /// The simulated pointer is over `window` at `position`: the first call
    /// enters it, later ones move, and moving to another window leaves the last.
    ///
    /// # Errors
    ///
    /// [`DragError::SessionClosed`] when no session is running, or it dropped already.
    pub fn hover(&self, window: WindowId, position: Point<f64>) -> Result<(), DragError> {
        let (left, event) = {
            let mut inner = self.drags.borrow_mut();
            let OsDrags {
                table,
                session,
                open,
                held: _,
            } = &mut *inner;
            let session = session
                .as_mut()
                .filter(|session| session.dropped.is_none())
                .ok_or(DragError::SessionClosed)?;
            let allowed = session.allowed;
            let mut left = None;
            let event =
                if let Some(over) = session.over.as_mut().filter(|over| over.window == window) {
                    over.position = position;
                    if !open.contains_key(&over.offer) {
                        return Ok(());
                    }
                    DragDropEvent::Moved {
                        id: over.offer,
                        allowed,
                        position,
                    }
                } else {
                    if let Some(previous) = session.over.take() {
                        table.retire(previous.offer);
                        // Not the provider's last clone: the session holds one.
                        if open.remove(&previous.offer).is_some() {
                            left = Some((previous.window, previous.offer));
                        }
                    }
                    let id = table.mint(Arc::clone(&session.representations));
                    open.insert(id, Rc::clone(&session.provider));
                    session.over = Some(DragOver {
                        window,
                        offer: id,
                        feedback: DropFeedback::default(),
                        position,
                    });
                    DragDropEvent::Entered {
                        offer: DataTransferOffer::new(id, Arc::clone(&session.representations)),
                        allowed,
                        position: Some(position),
                    }
                };
            (left, event)
        };
        if let Some((window, id)) = left {
            self.deliver(window, DragDropEvent::Exited { id });
        }
        self.deliver(window, event);
        Ok(())
    }

    /// The pointer is over no window of the platform.
    pub fn leave(&self) {
        let left = {
            let mut inner = self.drags.borrow_mut();
            let OsDrags {
                table,
                session,
                open,
                held: _,
            } = &mut *inner;
            let over = session.as_mut().and_then(|session| session.over.take());
            over.and_then(|over| {
                table.retire(over.offer);
                // Not the provider's last clone: the session holds one.
                open.remove(&over.offer).map(|_| (over.window, over.offer))
            })
        };
        if let Some((window, id)) = left {
            self.deliver(window, DragDropEvent::Exited { id });
        }
    }

    /// The user releases the pointer. Over a window, the action is resolved
    /// from the answer that window cached, as a native backend resolves it:
    /// one action the source permits ([`DropFeedback::resolve`]). Over no
    /// window, or when the window accepted nothing, the drag is cancelled
    /// instead. Returns the action, `None` when cancelled. The source hears how the drop
    /// ended once the target concludes it.
    ///
    /// # Errors
    ///
    /// [`DragError::SessionClosed`] when no session is running, or it dropped already.
    pub fn drop_here(&self) -> Result<Option<TransferActions>, DragError> {
        let over = {
            let mut inner = self.drags.borrow_mut();
            let OsDrags { session, open, .. } = &mut *inner;
            let session = session.as_mut().ok_or(DragError::SessionClosed)?;
            if session.dropped.is_some() {
                return Err(DragError::SessionClosed);
            }
            let allowed = session.allowed;
            let resolved = |over: &DragOver| {
                open.contains_key(&over.offer)
                    .then(|| over.feedback.resolve(allowed))
                    .flatten()
            };
            session.over.as_ref().and_then(resolved).and_then(|action| {
                let over = session.over.take()?;
                session.dropped = Some((over.offer, action));
                Some((over.window, over.offer, action, over.position))
            })
        };
        let Some((window, id, action, position)) = over else {
            self.cancel();
            return Ok(None);
        };
        let delivered = self.deliver(
            window,
            DragDropEvent::Dropped {
                id,
                action,
                position: Some(position),
            },
        );
        if !delivered {
            // The window closed under the pointer: nobody takes the drop.
            let drags = Rc::clone(&self.drags);
            DragDouble { drags }.conclude_drop(id, DropConclusion::Failed);
        }
        Ok(Some(action))
    }

    /// The user cancels (Escape): the window under the pointer is left and the
    /// source is told.
    pub fn cancel(&self) {
        self.leave();
        end_session(&self.drags, OsDragEnd::Cancelled);
    }
}
