//! Drag and drop on the native Wayland host's windows, as targets and as
//! sources (`wl_data_device` up to version 3, ADR-0312, ADR-0211).
//!
//! [`SeatDrag`] is the platform's one [`DragTransport`] and the loop's
//! `WaylandDrag`. A window tells it as it opens and closes; the drags over
//! the windows reach it through the seats' data devices
//! (`transfer::linux::wayland`), whose dispatch records them, and
//! [`SeatDrag::deliver`] tells the windows on the loop's turn:
//!
//! - **Entering.** `enter` names the surface, the position and the offer,
//!   whose types its `offer` events named first. Over a window's surface the
//!   offer is minted at once and the window hears `Entered` with the
//!   position; over a surface of no window (a window's own frame) the drag
//!   is refused, and the offer kept until the drag leaves: destroying a
//!   drag's offer early cancels its source.
//! - **Hovering.** Each `motion` is `Moved`. After each the source is
//!   answered from the feedback the window's target cached: the action
//!   (`set_actions`, version 3) and the first type it would read
//!   (`accept`), or a refusal. Unlike XDND nothing asks again, so a change of
//!   feedback is answered as it is made.
//! - **Dropping.** `drop` resolves the action the compositor chose (version
//!   3; copy before it) against the cached feedback; a refusal, or no
//!   action, ends the hover and the window hears `Exited`. An accepted drop
//!   keeps the offer until the target concludes it, which `finish`es it
//!   (version 3) and destroys it. One whose target went without the data it
//!   asked for is destroyed unfinished, which cancels its source. Before
//!   version 3 an offer has no `finish` and drops only copies, so its end
//!   says nothing of the data and no source deletes anything for it.
//! - **Fetching.** A request asks the offer to write the representation's
//!   type into a pipe (`receive`), which a thread of its own reads, bounded
//!   by the request's limit and [`TRANSFER_TIMEOUT`]. At most
//!   [`MAX_TRANSFERS`] read at once and more wait their turn; a fetch whose
//!   offer retires answers [`TransferError::SourceGone`] at once, and keeps
//!   its place until the loop's turn after its thread ends. The thread only
//!   reads: it hands its outcome back (`SourceGone` if it unwinds first) and
//!   wakes the loop, whose turn answers the request and starts the next
//!   waiting fetch, so the drag's state stays on the owner thread. An
//!   answer therefore needs a turn: an owner that blocks for it, which
//!   `DragTransport` forbids, waits for good.
//!
//! One drag is told at a time: a drag entering on another seat ends the
//! one before it. No method dispatches with the drag's state borrowed, and
//! no completer is completed under it: a window's handler, which may ask for
//! the payload or conclude the drop at once, and a request's waker run with
//! nothing of the transfer held.
//!
//! A window starts a session from a press it holds (`source`): the seat's
//! device drags a data source of its own, which serves the session's
//! representations, one session at a time.

#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::collections::VecDeque;
use std::num::NonZeroU64;
use std::rc::{self, Rc};

use rustc_hash::FxHashMap;
use std::os::fd::AsFd as _;
use std::sync::Arc;

use flui_foundation::geometry::{Offset, Point};
use flui_foundation::panic::{CaughtPanic, FirstPanic};
use flui_foundation::sync::CrossThreadMutex as Mutex;
use flui_foundation::{DataTransferId, IdMint};
use flui_platform::transfer::drag::PlatformDragSource;
use flui_platform::transfer::{
    DataTransferOffer, DragTransport, DropConclusion, DropFeedback, RepresentationDescriptor,
    RepresentationIndex, TransferActions, TransferCompleter, TransferError, TransferLimits,
    TransferPayload, TransferRequest,
};
use flui_platform::{DragDropEvent, PlatformInput, WindowId};
use wayland_client::Proxy as _;
use wayland_client::protocol::wl_data_device_manager::DndAction;
use wayland_client::protocol::wl_data_offer::WlDataOffer;
use wayland_client::protocol::wl_data_source::WlDataSource;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::protocol::wl_surface::WlSurface;
use web_time::Instant;

use crate::drag::offers::{Kind, OfferTable, representations, too_large};
use crate::host::{MAX_TRANSFERS, MAX_WAITING_TRANSFERS, TRANSFER_TIMEOUT};
use crate::owner::linux::wayland::{DragWindow, LastInput, WaylandDrag};
use crate::owner::window_delivery::WindowDelivery;
use crate::transfer::linux::wayland::pipe::{self, PipeError};
use crate::transfer::linux::wayland::{DataDevices, DragListener, DragWire, OfferTold};

mod source;

/// `wl_data_offer.set_actions` and `finish` exist from version 3.
const ACTIONS_VERSION: u32 = 3;

/// The actions `actions` names as FLUI names them: copy and move; `ask`
/// names none.
pub(crate) fn transfer_actions(actions: DndAction) -> TransferActions {
    let mut named = TransferActions::empty();
    if actions.contains(DndAction::Copy) {
        named |= TransferActions::COPY;
    }
    if actions.contains(DndAction::Move) {
        named |= TransferActions::MOVE;
    }
    named
}

/// The action `action` is on the wire; link, which Wayland has no action
/// for, and none are none.
pub(crate) fn dnd_action(action: Option<TransferActions>) -> DndAction {
    match action {
        Some(action) if action == TransferActions::COPY => DndAction::Copy,
        Some(action) if action == TransferActions::MOVE => DndAction::Move,
        _ => DndAction::empty(),
    }
}

/// The actions an offer's source permits, from those it named
/// (`source_actions`, version 3): copy before it named any.
fn allowed_by(source_actions: Option<DndAction>) -> TransferActions {
    source_actions.map_or(TransferActions::COPY, transfer_actions)
}

/// What a drag over the windows is over.
#[derive(Debug)]
enum Over {
    /// A surface of no window, a popup that went, or a window whose target concluded the drag
    /// while it hovered: the drag is refused, and its offer, if any, kept
    /// until it leaves.
    Nothing(Option<WlDataOffer>),
    /// A window, which heard `Entered` for this offer.
    Offer(DataTransferId),
}

/// The drag over the windows: one at a time.
#[derive(Debug)]
struct Hover {
    seat: WlSeat,
    /// The surface the drag entered: a window's or a popup's.
    surface: WlSurface,
    over: Over,
}

/// A live offer, hovering or dropped.
#[derive(Debug)]
struct Offer {
    proxy: WlDataOffer,
    /// The window the drag is over or was dropped on.
    window: WindowId,
    /// The serial of the drag's `enter`, which an answer names.
    serial: u32,
    /// The type each representation is read as, by index.
    types: Arc<[(String, Kind)]>,
    feedback: DropFeedback,
    /// The actions the source permitted at the last event.
    allowed: TransferActions,
    /// The last position the window was told.
    position: Point<f64>,
    /// The last answer the source was sent: the action and the type
    /// accepted, `None` before the first.
    answered: Option<(Option<TransferActions>, Option<String>)>,
    /// The action the drop took, once dropped.
    dropped: Option<TransferActions>,
    /// The target has the drop's data: its source may be told that it is done.
    taken: bool,
}

impl Offer {
    /// What the source is answered now: the action the feedback resolves,
    /// and the first type, when there is one to read.
    fn answer(&self) -> (Option<TransferActions>, Option<String>) {
        let mime = self.types.first().map(|(mime, _)| mime.clone());
        let action = self
            .feedback
            .resolve(self.allowed)
            .filter(|_| mime.is_some());
        (action, mime.filter(|_| action.is_some()))
    }

    /// Send the source the answer, unless it was sent already.
    fn send_answer(&mut self) {
        let answer = self.answer();
        if self.answered.as_ref() == Some(&answer) {
            return;
        }
        let (action, mime) = &answer;
        if self.proxy.version() >= ACTIONS_VERSION {
            let action = dnd_action(*action);
            self.proxy.set_actions(action, action);
        }
        self.proxy.accept(self.serial, mime.clone());
        self.answered = Some(answer);
    }

    /// The offer goes: `finish`ed where the target has the data and the source was
    /// told that its action is accepted, then destroyed. Destroyed unfinished, it
    /// cancels its source. Both are of version 3.
    fn end(self) {
        let accepted = self
            .answered
            .as_ref()
            .is_some_and(|(action, mime)| action.is_some() && mime.is_some());
        if self.taken && accepted && self.proxy.version() >= ACTIONS_VERSION {
            self.proxy.finish();
        }
        self.proxy.destroy();
    }
}

/// A request for one representation.
#[derive(Debug)]
struct RepresentationRequest {
    id: DataTransferId,
    mime: String,
    kind: Kind,
    limit: u64,
    completer: TransferCompleter,
}

/// The identity of one fetch, minted by the transfer's [`State::tickets`]:
/// the answer its thread sends back finds its fetch by it, never by place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FetchTicket(NonZeroU64);

/// A fetch whose thread reads the pipe.
#[derive(Debug)]
struct Fetch {
    ticket: FetchTicket,
    id: DataTransferId,
    /// `None` once its offer retired and the request was answered.
    completer: Option<TransferCompleter>,
}

/// Where a popup of a window is: a drag over it is the window's (ADR-0536 §6).
struct PopupPlace {
    surface: WlSurface,
    window: WindowId,
    /// The corner of its surface on the window's content.
    corner: Offset<f64>,
}

/// The drag's state, on the owner thread.
#[derive(Default)]
struct State {
    table: OfferTable,
    windows: Vec<(WindowId, WlSurface)>,
    popups: Vec<PopupPlace>,
    hover: Option<Hover>,
    offers: FxHashMap<DataTransferId, Offer>,
    /// The fetches reading, at most [`MAX_TRANSFERS`].
    fetches: Vec<Fetch>,
    /// Requests waiting for a fetch to end.
    waiting: VecDeque<RepresentationRequest>,
    /// The fetches' tickets. Exhausted, it starts no fetch: a request that
    /// gets no ticket is answered as one whose `receive` could not be made.
    tickets: IdMint<NonZeroU64>,
}

/// What a step leaves to do once the state is let go of: completers to
/// resolve, an event for a window, offers to end, failures to log.
#[derive(Default)]
struct After {
    completions: Vec<(TransferCompleter, Result<TransferPayload, TransferError>)>,
    dispatch: Option<(WindowId, DragDropEvent)>,
    ended: Vec<Offer>,
    /// A request went out to the compositor: the loop is woken to flush it.
    sent: bool,
    /// Fetches that could not start, logged with nothing of the state held:
    /// a subscriber is user code.
    warnings: Vec<FetchWarning>,
}

/// Why a fetch could not start.
#[derive(Debug)]
enum FetchWarning {
    NoPipe(rustix::io::Errno),
    NoThread(std::io::Error),
}

impl After {
    fn gone(&mut self, completer: TransferCompleter) {
        self.completions
            .push((completer, Err(TransferError::SourceGone)));
    }
}

impl State {
    /// Retire `id`: its fetches and waiting requests answer
    /// [`TransferError::SourceGone`], and the offer is handed back.
    fn retire(&mut self, id: DataTransferId, after: &mut After) -> Option<Offer> {
        let _ = self.table.retire(id);
        for fetch in self.fetches.iter_mut().filter(|fetch| fetch.id == id) {
            if let Some(completer) = fetch.completer.take() {
                after.gone(completer);
            }
        }
        let (stale, kept): (
            VecDeque<RepresentationRequest>,
            VecDeque<RepresentationRequest>,
        ) = std::mem::take(&mut self.waiting)
            .into_iter()
            .partition(|representation_request| representation_request.id == id);
        self.waiting = kept;
        for representation_request in stale {
            after.gone(representation_request.completer);
        }
        self.offers.remove(&id)
    }

    /// End the drag over the windows: an offer not dropped retires, the
    /// window it was over hears `Exited`, and its proxy goes.
    fn end_hover(&mut self, after: &mut After) {
        let Some(hover) = self.hover.take() else {
            return;
        };
        match hover.over {
            Over::Nothing(offer) => {
                if let Some(offer) = offer {
                    offer.destroy();
                }
            }
            Over::Offer(id) => {
                if let Some(offer) = self.retire(id, after) {
                    if self
                        .windows
                        .iter()
                        .any(|(window, _)| *window == offer.window)
                    {
                        after.dispatch = Some((offer.window, DragDropEvent::Exited { id }));
                    }
                    after.ended.push(offer);
                }
            }
        }
    }

    /// The window that hears a drag over `surface`, its own or that of a popup of it, and where the
    /// surface's corner is on the window's content.
    fn shown_on(&self, surface: &WlSurface) -> Option<(WindowId, Offset<f64>)> {
        let mut windows = self.windows.iter();
        if let Some((id, _)) = windows.find(|(_, held)| held == surface) {
            return Some((*id, Offset::ZERO));
        }
        let popup = self.popups.iter().find(|popup| popup.surface == *surface)?;
        Some((popup.window, popup.corner))
    }

    /// The drag's offer is over nothing from now on, and is kept until the drag leaves.
    fn over_nothing(&mut self, over: DataTransferId, after: &mut After) {
        if let Some(offer) = self.retire(over, after)
            && let Some(hover) = self.hover.as_mut()
        {
            hover.over = Over::Nothing(Some(offer.proxy));
        }
    }

    /// The live offer the drag is over, when it hovers over a window.
    fn hovering(&mut self, seat: &WlSeat) -> Option<(DataTransferId, &mut Offer)> {
        let hover = self.hover.as_ref().filter(|hover| hover.seat == *seat)?;
        let Over::Offer(id) = hover.over else {
            return None;
        };
        Some((id, self.offers.get_mut(&id)?))
    }
}

/// What the drag's fetch threads hand back (ADR-0327 §2): a fetch's thread,
/// once its pipe is read, posts its ticket and outcome here and wakes the
/// loop, whose turn answers the request and starts the next waiting fetch
/// ([`SeatDrag::deliver`]). It holds one outcome per fetch at most, so
/// [`MAX_TRANSFERS`]; once the drag is released it keeps none.
struct FetchMessage {
    /// Wakes the loop, which delivers the outcomes.
    wake: Box<dyn Fn() + Send + Sync>,
    mailbox: Mutex<Mailbox>,
}

#[derive(Default)]
struct Mailbox {
    done: Vec<(FetchTicket, Result<TransferPayload, TransferError>)>,
    /// The drag was released: an outcome posted now answers nobody.
    closed: bool,
}

impl FetchMessage {
    /// The fetch `ticket` ended with `outcome`, on its thread.
    fn post(&self, ticket: FetchTicket, outcome: Result<TransferPayload, TransferError>) {
        let refused = {
            let mut mailbox = self.mailbox.lock();
            if mailbox.closed {
                Some(outcome)
            } else {
                mailbox.done.push((ticket, outcome));
                None
            }
        };
        match refused {
            // Dropped with the mailbox let go of.
            Some(outcome) => drop(outcome),
            None => (self.wake)(),
        }
    }

    /// The outcomes posted since the last take.
    fn take(&self) -> Vec<(FetchTicket, Result<TransferPayload, TransferError>)> {
        std::mem::take(&mut self.mailbox.lock().done)
    }

    /// Keep no outcome from now on; the ones posted are handed back.
    fn close(&self) -> Vec<(FetchTicket, Result<TransferPayload, TransferError>)> {
        let mut mailbox = self.mailbox.lock();
        mailbox.closed = true;
        std::mem::take(&mut mailbox.done)
    }
}

/// A fetch's place among the fetches, held by its thread: a thread that
/// unwinds before it posts its outcome posts [`TransferError::SourceGone`]
/// as it ends, so its request is answered and its place freed.
struct FetchPlace {
    fetch_message: Arc<FetchMessage>,
    ticket: FetchTicket,
    posted: bool,
}

impl FetchPlace {
    fn post(mut self, outcome: Result<TransferPayload, TransferError>) {
        self.posted = true;
        self.fetch_message.post(self.ticket, outcome);
    }
}

impl Drop for FetchPlace {
    fn drop(&mut self) {
        if !self.posted {
            self.fetch_message
                .post(self.ticket, Err(TransferError::SourceGone));
        }
    }
}

/// What a session's data source recorded, by its source.
type SourceWires = VecDeque<(WlDataSource, source::SourceWire)>;

/// The Wayland host's drag and drop: its windows as drag targets and as the
/// sources of drag sessions. See the module docs.
pub(crate) struct SeatDrag {
    /// The drags over the windows and their offers and fetches, on the
    /// owner thread.
    state: RefCell<State>,
    /// The writes of a session's data under way.
    writers: pipe::Writers,
    /// What the fetch threads hand back.
    fetch_message: Arc<FetchMessage>,
    /// What the seats' devices recorded, delivered on the loop's turn.
    wires: RefCell<VecDeque<(WlSeat, DragWire)>>,
    /// What a session's data source recorded, delivered on the loop's turn.
    source_wires: RefCell<SourceWires>,
    deliveries: RefCell<FxHashMap<WindowId, Rc<WindowDelivery>>>,
    session: RefCell<Option<source::Session>>,
    /// The seats' pointer grabs, which a session starts under.
    last_input: LastInput,
    /// The seats' data devices, which start a session's drag.
    devices: DataDevices,
}

// Owner-local (ADR-0327 §1): only `FetchMessage` crosses to the fetch threads.
static_assertions::assert_not_impl_any!(SeatDrag: Send, Sync);

impl std::fmt::Debug for SeatDrag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SeatDrag").finish_non_exhaustive()
    }
}

impl DragListener for SeatDrag {
    fn dragged(&self, seat: &WlSeat, wire: DragWire) {
        let mut wires = self.wires.borrow_mut();
        // Movements between two turns tell the last alone.
        if let (DragWire::Motion { .. }, Some((held, DragWire::Motion { .. }))) =
            (&wire, wires.back())
            && held == seat
        {
            wires.pop_back();
        }
        wires.push_back((seat.clone(), wire));
    }
}

impl SeatDrag {
    /// Start the waiting requests the fetches have room for.
    fn start_waiting(&self, state: &mut State, after: &mut After) {
        while state.fetches.len() < MAX_TRANSFERS {
            let Some(representation_request) = state.waiting.pop_front() else {
                return;
            };
            if representation_request.completer.is_cancelled() {
                after.gone(representation_request.completer);
                continue;
            }
            let Some(offer) = state.offers.get(&representation_request.id) else {
                after.gone(representation_request.completer);
                continue;
            };
            // Minted before the request goes out, so a source is never asked
            // for bytes no fetch would read.
            let Ok(ticket) = state.tickets.next().map(FetchTicket) else {
                after.gone(representation_request.completer);
                continue;
            };
            let (reader, writer) = match rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC) {
                Ok(ends) => ends,
                Err(error) => {
                    after.warnings.push(FetchWarning::NoPipe(error));
                    after.gone(representation_request.completer);
                    continue;
                }
            };
            // The type as the source offered it.
            offer
                .proxy
                .receive(representation_request.mime.clone(), writer.as_fd());
            // The source holds the write end once the request is sent.
            drop(writer);
            after.sent = true;
            // A thread that cannot be made drops its place unposted, which
            // posts an outcome no fetch takes.
            let place = FetchPlace {
                fetch_message: Arc::clone(&self.fetch_message),
                ticket,
                posted: false,
            };
            let (kind, limit) = (representation_request.kind, representation_request.limit);
            let spawned = std::thread::Builder::new()
                .name("flui-wayland-drop".to_owned())
                .spawn(move || {
                    let bytes = pipe::read(
                        reader,
                        Instant::now() + TRANSFER_TIMEOUT,
                        usize::try_from(limit).unwrap_or(usize::MAX),
                    );
                    place.post(outcome(&kind, limit, bytes));
                });
            match spawned {
                Ok(_) => state.fetches.push(Fetch {
                    ticket,
                    id: representation_request.id,
                    completer: Some(representation_request.completer),
                }),
                Err(error) => {
                    after.warnings.push(FetchWarning::NoThread(error));
                    after.gone(representation_request.completer);
                }
            }
        }
    }
}

impl SeatDrag {
    /// The drag on the owner thread, hearing the drags through `devices`,
    /// starting sessions under the grabs `last_input` holds, and calling
    /// `wake` to have the loop turn when a fetch ends or a step sent a request.
    pub(crate) fn new(
        devices: &DataDevices,
        last_input: LastInput,
        wake: Box<dyn Fn() + Send + Sync>,
    ) -> Rc<Self> {
        let drag = Rc::new(Self {
            state: RefCell::default(),
            writers: pipe::Writers::new(MAX_TRANSFERS),
            fetch_message: Arc::new(FetchMessage {
                wake,
                mailbox: Mutex::default(),
            }),
            wires: RefCell::default(),
            source_wires: RefCell::default(),
            deliveries: RefCell::default(),
            session: RefCell::new(None),
            last_input,
            devices: devices.clone(),
        });
        let weak: rc::Weak<Self> = Rc::downgrade(&drag);
        let listener: rc::Weak<dyn DragListener> = weak;
        devices.listen_drags(listener);
        drag
    }

    /// Do what a step left, with nothing of the state held; a panic of the
    /// window's handler is handed back once the step's completions are made.
    fn try_finish(&self, after: After) -> Result<(), CaughtPanic> {
        for offer in after.ended {
            offer.end();
        }
        if after.sent {
            (self.fetch_message.wake)();
        }
        // A request accepted before the handler failed is still answered.
        let mut failure = FirstPanic::new();
        for warning in after.warnings {
            failure.contain(|| match warning {
                FetchWarning::NoPipe(error) => {
                    tracing::warn!(%error, "no pipe for a drop's transfer");
                }
                FetchWarning::NoThread(error) => {
                    tracing::warn!(%error, "no thread for a drop's transfer");
                }
            });
        }
        failure.contain(|| {
            if let Some((window, event)) = after.dispatch {
                let delivery = self.deliveries.borrow().get(&window).cloned();
                if let Some(delivery) = delivery {
                    delivery.dispatch_input(PlatformInput::DragDrop(event));
                }
            }
        });
        complete_all(&mut failure, after.completions);
        failure.into_caught().map_or(Ok(()), Err)
    }

    fn finish(&self, after: After) {
        if let Err(failure) = self.try_finish(after) {
            failure.raise();
        }
    }

    /// Answer the source of the drag over `id` from what the feedback is now,
    /// unless the drag left it or dropped.
    fn answer(&self, id: DataTransferId) {
        let mut state = self.state.borrow_mut();
        let hovering = state
            .hover
            .as_ref()
            .is_some_and(|hover| matches!(hover.over, Over::Offer(over) if over == id));
        if let Some(offer) = state.offers.get_mut(&id).filter(|_| hovering) {
            offer.send_answer();
        }
    }

    /// One recorded wire of `seat`'s device.
    fn wire(&self, seat: WlSeat, wire: DragWire) {
        match wire {
            DragWire::Enter {
                serial,
                surface,
                x,
                y,
                offer,
            } => self.enter(seat, serial, &surface, Point::new(x, y), offer),
            DragWire::Motion { x, y } => self.motion(&seat, Point::new(x, y)),
            DragWire::Leave => self.leave(&seat),
            DragWire::Drop => self.drop_on(&seat),
        }
    }

    /// A drag entered `surface` at `position`; one that never left is left
    /// first.
    fn enter(
        &self,
        seat: WlSeat,
        serial: u32,
        surface: &WlSurface,
        position: Point<f64>,
        offer: Option<WlDataOffer>,
    ) {
        let mut after = After::default();
        let entered = {
            let mut state = self.state.borrow_mut();
            state.end_hover(&mut after);
            let shown = state.shown_on(surface);
            // An offer told nothing yet offers no type and permits copy.
            let (names, source_actions) = offer
                .as_ref()
                .and_then(|offer| {
                    self.devices
                        .told(offer, |told| (told.types().to_vec(), told.source_actions()))
                })
                .unwrap_or_default();
            if let (Some((window, corner)), Some(proxy)) = (shown, offer.clone()) {
                let position = position + corner;
                let named: Vec<(usize, &str)> = names
                    .iter()
                    .enumerate()
                    .map(|(index, name)| (index, name.as_str()))
                    .collect();
                let types: Arc<[(String, Kind)]> = representations(&named)
                    .into_iter()
                    .map(|(index, kind)| (names[index].clone(), kind))
                    .collect();
                let described: Arc<[RepresentationDescriptor]> = types
                    .iter()
                    .map(|(_, kind)| RepresentationDescriptor {
                        format: kind.format(),
                        declared_len: None,
                    })
                    .collect();
                let allowed = allowed_by(source_actions);
                let id = state.table.mint(Arc::clone(&described));
                state.offers.insert(
                    id,
                    Offer {
                        proxy,
                        window,
                        serial,
                        types,
                        feedback: DropFeedback::default(),
                        allowed,
                        position,
                        answered: None,
                        dropped: None,
                        taken: false,
                    },
                );
                state.hover = Some(Hover {
                    surface: surface.clone(),
                    seat,
                    over: Over::Offer(id),
                });
                after.dispatch = Some((
                    window,
                    DragDropEvent::Entered {
                        offer: DataTransferOffer::new(id, described),
                        allowed,
                        position: Some(position),
                    },
                ));
                Some(id)
            } else {
                state.hover = Some(Hover {
                    surface: surface.clone(),
                    seat,
                    over: Over::Nothing(offer),
                });
                None
            }
        };
        self.answer_after(entered, after);
    }

    /// The pointer moved to `position` over the surface the drag entered.
    fn motion(&self, seat: &WlSeat, position: Point<f64>) {
        let mut after = After::default();
        let moved = {
            let mut state = self.state.borrow_mut();
            // A popup may have moved under the drag.
            let shown = (state.hover.as_ref()).and_then(|hover| state.shown_on(&hover.surface));
            let position = position + shown.map_or(Offset::ZERO, |(_, corner)| corner);
            state.hovering(seat).map(|(id, offer)| {
                offer.allowed = allowed_by(
                    self.devices
                        .told(&offer.proxy, OfferTold::source_actions)
                        .flatten(),
                );
                offer.position = position;
                after.dispatch = Some((
                    offer.window,
                    DragDropEvent::Moved {
                        id,
                        allowed: offer.allowed,
                        position,
                    },
                ));
                id
            })
        };
        self.answer_after(moved, after);
    }

    /// Tell the window what `after` holds, then answer the source of `id`
    /// from the feedback cached after; a handler that panicked gave none,
    /// and the source still hears what is cached before the panic goes on.
    fn answer_after(&self, id: Option<DataTransferId>, after: After) {
        let dispatched = self.try_finish(after);
        if let Some(id) = id {
            self.answer(id);
        }
        if let Err(failure) = dispatched {
            failure.raise();
        }
    }

    /// The drag left the surface it entered, or its source gave up.
    fn leave(&self, seat: &WlSeat) {
        let mut after = After::default();
        {
            let mut state = self.state.borrow_mut();
            if state
                .hover
                .as_ref()
                .is_some_and(|hover| hover.seat == *seat)
            {
                state.end_hover(&mut after);
            }
        }
        self.finish(after);
    }

    /// The user dropped: the window hears `Dropped` with the action the
    /// compositor chose, when the cached feedback accepts it, or `Exited`.
    fn drop_on(&self, seat: &WlSeat) {
        let mut after = After::default();
        let dropped = {
            let mut state = self.state.borrow_mut();
            let accepted = state.hovering(seat).and_then(|(id, offer)| {
                let (action, _) = offer.answer();
                let action = action?;
                let chosen = if offer.proxy.version() >= ACTIONS_VERSION {
                    // The compositor's choice among what the source permits
                    // and the window was told it accepts.
                    let chosen = self
                        .devices
                        .told(&offer.proxy, OfferTold::action)
                        .flatten()?;
                    transfer_actions(chosen)
                } else {
                    action
                };
                (chosen == action
                    && offer
                        .answered
                        .as_ref()
                        .is_some_and(|(_, mime)| mime.is_some()))
                .then_some((id, action))
            });
            if let Some((id, action)) = accepted {
                state.hover = None;
                let offer = state
                    .offers
                    .get_mut(&id)
                    .expect("BUG: a hovering offer is live");
                offer.dropped = Some(action);
                after.dispatch = Some((
                    offer.window,
                    DragDropEvent::Dropped {
                        id,
                        action,
                        position: Some(offer.position),
                    },
                ));
                Some(id)
            } else {
                if state
                    .hover
                    .as_ref()
                    .is_some_and(|hover| hover.seat == *seat)
                {
                    state.end_hover(&mut after);
                }
                None
            }
        };
        let dispatched = self.try_finish(after);
        if let (Err(_), Some(id)) = (&dispatched, dropped) {
            // A handler that panicked as it heard the drop will not conclude
            // it: the source hears it not taken.
            self.abandon_drop(id);
        }
        if let Err(failure) = dispatched {
            failure.raise();
        }
    }

    /// A drag of a seat whose data device went is over: the compositor tells
    /// it no more, its `leave` included, so the window hears it leave.
    fn leave_with_the_seat(&self) {
        let gone = {
            let state = self.state.borrow();
            let hover = state.hover.as_ref();
            hover
                .map(|hover| hover.seat.clone())
                .filter(|seat| !self.devices.serves(seat))
        };
        if let Some(seat) = gone {
            self.leave(&seat);
        }
    }

    /// Retire the dropped offer `id` the window will not conclude, and
    /// destroy it unfinished; an offer the window concluded already is gone.
    /// A failure on the way is discarded under containment: no caller resumes it.
    fn abandon_drop(&self, id: DataTransferId) {
        let mut after = After::default();
        {
            let mut state = self.state.borrow_mut();
            if state
                .offers
                .get(&id)
                .is_some_and(|offer| offer.dropped.is_some())
                && let Some(offer) = state.retire(id, &mut after)
            {
                after.ended.push(offer);
            }
        }
        if let Err(failure) = self.try_finish(after) {
            drop(failure);
        }
    }
}

/// Answer every request a step accepted, each in its own containment: a waker
/// that panics leaves the rest answered. `failure` keeps the first panic, a
/// handler's included, and a later one is discarded under containment
/// (ADR-0281).
fn complete_all(
    failure: &mut FirstPanic,
    completions: Vec<(TransferCompleter, Result<TransferPayload, TransferError>)>,
) {
    for (completer, result) in completions {
        failure.contain(move || completer.complete(result));
    }
}

/// What a fetch of `kind` read comes to, held to `limit`: measured before
/// it is made, which can take more than the bytes read.
fn outcome(
    kind: &Kind,
    limit: u64,
    bytes: Result<Vec<u8>, PipeError>,
) -> Result<TransferPayload, TransferError> {
    match bytes {
        Ok(bytes) => {
            too_large(kind.decoded_len(&bytes), limit).map_or_else(|| Ok(kind.payload(bytes)), Err)
        }
        Err(PipeError::TooLarge { read }) => {
            Err(too_large(read, limit).unwrap_or(TransferError::SourceGone))
        }
        Err(PipeError::Timeout) => Err(TransferError::TimedOut),
        Err(PipeError::Failed) => Err(TransferError::SourceGone),
    }
}

impl SeatDrag {
    /// Answer the requests whose fetches ended since the last turn, unless
    /// their offers retired first, and start the waiting ones their places
    /// free.
    fn deliver_fetches(&self) {
        let done = self.fetch_message.take();
        if done.is_empty() {
            return;
        }
        let mut after = After::default();
        {
            let mut state = self.state.borrow_mut();
            for (ticket, outcome) in done {
                let Some(at) = state
                    .fetches
                    .iter()
                    .position(|fetch| fetch.ticket == ticket)
                else {
                    continue;
                };
                let fetch = state.fetches.swap_remove(at);
                if let Some(completer) = fetch.completer {
                    after.completions.push((completer, outcome));
                }
            }
            self.start_waiting(&mut state, &mut after);
        }
        self.finish(after);
    }
}

impl WaylandDrag for SeatDrag {
    fn attach(&self, window: DragWindow) {
        self.deliveries
            .borrow_mut()
            .insert(window.id, window.delivery);
        self.state
            .borrow_mut()
            .windows
            .push((window.id, window.surface));
    }

    fn detach(&self, id: WindowId) {
        let mut after = After::default();
        let removed = {
            let mut state = self.state.borrow_mut();
            let Some(at) = state.windows.iter().position(|(window, _)| *window == id) else {
                return;
            };
            let removed = state.windows.remove(at);
            state.popups.retain(|popup| popup.window != id);
            // The drag over it ends with nothing to tell, its offer kept
            // until the drag leaves; a drop it took stays until its target
            // concludes it.
            let over = state.hover.as_ref().and_then(|hover| match hover.over {
                Over::Offer(over) => Some(over),
                Over::Nothing(_) => None,
            });
            if let Some(over) = over
                && state
                    .offers
                    .get(&over)
                    .is_some_and(|offer| offer.window == id)
            {
                state.over_nothing(over, &mut after);
            }
            removed
        };
        let delivery = self.deliveries.borrow_mut().remove(&id);
        drop((removed, delivery));
        self.window_closed(id);
        self.finish(after);
    }

    fn popup_placed(&self, window: WindowId, surface: &WlSurface, corner: (f64, f64)) {
        let mut state = self.state.borrow_mut();
        // Code of others that ran since the place was read may have closed the window.
        if !state.windows.iter().any(|(id, _)| *id == window) {
            return;
        }
        let corner = Offset::new(corner.0, corner.1);
        let mut popups = state.popups.iter_mut();
        match popups.find(|popup| popup.surface == *surface) {
            Some(popup) => popup.corner = corner,
            None => state.popups.push(PopupPlace {
                surface: surface.clone(),
                window,
                corner,
            }),
        }
    }

    fn popup_gone(&self, surface: &WlSurface) {
        let mut after = After::default();
        {
            let mut state = self.state.borrow_mut();
            state.popups.retain(|popup| popup.surface != *surface);
            let over = (state.hover.as_ref()).and_then(|hover| match hover.over {
                Over::Offer(over) if hover.surface == *surface => Some(over),
                _ => None,
            });
            let window = over.and_then(|over| Some((over, state.offers.get(&over)?.window)));
            if let Some((id, window)) = window {
                state.over_nothing(id, &mut after);
                after.dispatch = Some((window, DragDropEvent::Exited { id }));
            }
        }
        self.finish(after);
    }

    /// The fetches' outcomes, then the wires the devices recorded, the end of
    /// a drag whose seat went, and the wires of the session's source, each in
    /// its own containment: a handler or waker
    /// that panics leaves the rest delivered, and the first panic goes on
    /// once they are.
    fn deliver(&self) {
        let mut failure = FirstPanic::new();
        failure.contain(|| self.deliver_fetches());
        loop {
            let next = self.wires.borrow_mut().pop_front();
            let Some((seat, wire)) = next else {
                break;
            };
            failure.contain(|| self.wire(seat, wire));
        }
        failure.contain(|| self.leave_with_the_seat());
        failure.contain(|| self.deliver_sources());
        failure.resume();
    }

    fn source(self: Rc<Self>, window: WindowId) -> Option<Rc<dyn PlatformDragSource>> {
        if !self.devices.starts_drags() {
            return None;
        }
        Some(Rc::new(source::WindowDragSource { drag: self, window }))
    }

    fn release(&self) {
        let mut after = After::default();
        let windows = {
            let mut state = self.state.borrow_mut();
            if let Some(hover) = state.hover.take()
                && let Over::Nothing(Some(offer)) = hover.over
            {
                offer.destroy();
            }
            let ids: Vec<DataTransferId> = state.offers.keys().copied().collect();
            for id in ids {
                if let Some(offer) = state.retire(id, &mut after) {
                    after.ended.push(offer);
                }
            }
            state.popups.clear();
            std::mem::take(&mut state.windows)
        };
        // A drag that entered after the last turn ends with the loop: its
        // offer is destroyed, which cancels its source.
        let wires = std::mem::take(&mut *self.wires.borrow_mut());
        for (_, wire) in wires {
            if let DragWire::Enter {
                offer: Some(offer), ..
            } = wire
            {
                offer.destroy();
            }
        }
        // Each request was answered as its offer retired: the outcomes posted
        // are dropped here, and one posted from now on as it comes.
        let unanswered = self.fetch_message.close();
        let deliveries = std::mem::take(&mut *self.deliveries.borrow_mut());
        drop((windows, deliveries, unanswered));
        self.release_session();
        if let Err(failure) = self.try_finish(after) {
            drop(failure);
        }
    }
}

impl DragTransport for SeatDrag {
    fn request(
        &self,
        id: DataTransferId,
        representation: RepresentationIndex,
        limits: TransferLimits,
    ) -> TransferRequest {
        let mut after = After::default();
        let request = {
            let mut state = self.state.borrow_mut();
            let Some(offer) = state.offers.get(&id) else {
                return TransferRequest::ready(Err(TransferError::StaleOffer(id)));
            };
            let Some((mime, kind)) = offer.types.get(usize::from(representation.0)).cloned() else {
                return TransferRequest::ready(Err(TransferError::UnknownRepresentation {
                    id,
                    index: representation,
                }));
            };
            // Prune cancelled waiters before enforcing `MAX_WAITING_TRANSFERS`, dropping
            // cancelled completers after the borrow ends (ADR-0287).
            let mut pruned_completers = Vec::new();
            let mut kept = std::collections::VecDeque::with_capacity(state.waiting.len());
            while let Some(representation_request) = state.waiting.pop_front() {
                if representation_request.completer.is_cancelled() {
                    pruned_completers.push(representation_request.completer);
                } else {
                    kept.push_back(representation_request);
                }
            }
            state.waiting = kept;
            let busy = state.waiting.len() >= MAX_WAITING_TRANSFERS;
            let request = if busy {
                TransferRequest::ready(Err(TransferError::Busy))
            } else {
                let (request, completer) = TransferRequest::pending();
                state.waiting.push_back(RepresentationRequest {
                    id,
                    mime,
                    kind,
                    limit: limits.max_bytes,
                    completer,
                });
                self.start_waiting(&mut state, &mut after);
                request
            };
            drop(state);
            drop(pruned_completers);
            request
        };
        self.finish(after);
        request
    }

    fn update_drop_feedback(&self, id: DataTransferId, feedback: DropFeedback) {
        let changed = {
            let mut state = self.state.borrow_mut();
            state
                .offers
                .get_mut(&id)
                .filter(|offer| offer.dropped.is_none())
                .map(|offer| offer.feedback = feedback)
                .is_some()
        };
        if changed {
            // Nothing asks again: the source hears the change now.
            self.answer(id);
            (self.fetch_message.wake)();
        }
    }

    fn conclude_drop(&self, id: DataTransferId, conclusion: DropConclusion) {
        let mut after = After::default();
        {
            let mut state = self.state.borrow_mut();
            if let Some(mut offer) = state.retire(id, &mut after) {
                // Finishing an offer that never dropped is an error of the protocol.
                let dropped = offer.dropped.is_some();
                offer.taken = dropped && conclusion == DropConclusion::Taken;
                match state.hover.as_mut() {
                    // Concluded while it hovers: refused from now on, its
                    // offer kept until the drag leaves.
                    Some(hover) if matches!(hover.over, Over::Offer(over) if over == id) => {
                        hover.over = Over::Nothing(Some(offer.proxy));
                    }
                    _ => {
                        after.ended.push(offer);
                        after.sent = true;
                    }
                }
            }
        }
        self.finish(after);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Copy and move cross both ways; ask and link name no action of the
    /// other side.
    #[test]
    fn actions_map_both_ways() {
        assert_eq!(
            transfer_actions(DndAction::Copy | DndAction::Move | DndAction::Ask),
            TransferActions::COPY | TransferActions::MOVE
        );
        assert_eq!(transfer_actions(DndAction::Ask), TransferActions::empty());
        for action in [TransferActions::COPY, TransferActions::MOVE] {
            assert_eq!(transfer_actions(dnd_action(Some(action))), action);
        }
        assert_eq!(dnd_action(Some(TransferActions::LINK)), DndAction::empty());
        assert_eq!(dnd_action(None), DndAction::empty());
    }

    /// A panic payload that counts its drops.
    struct Counted {
        first: bool,
        drops: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl Drop for Counted {
        fn drop(&mut self) {
            self.drops.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// Requests whose wakers panic leave the rest answered. The first panic is
    /// kept and a later one is destroyed under containment, not leaked.
    #[test]
    fn a_waker_that_panics_leaves_the_rest_answered_and_a_later_panic_destroyed() {
        use std::future::Future as _;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::task::{Context, Poll, Waker};

        let drops = Arc::new(AtomicUsize::new(0));
        let failing = |first| {
            let drops = Arc::clone(&drops);
            // The payload is a [`Counted`], so the test sees which panic was kept.
            flui_foundation::testing::CountingWaker::calling(move || {
                std::panic::panic_any(Counted {
                    first,
                    drops: Arc::clone(&drops),
                })
            })
            .shared()
            .waker()
        };
        let wakers = [failing(true), Waker::noop().clone(), failing(false)];
        let mut requests = Vec::new();
        let mut completions = Vec::new();
        for waker in &wakers {
            let (mut request, completer) = TransferRequest::pending();
            assert!(
                std::pin::Pin::new(&mut request)
                    .poll(&mut Context::from_waker(waker))
                    .is_pending()
            );
            requests.push(request);
            completions.push((completer, Err(TransferError::SourceGone)));
        }
        drop(wakers);

        let mut failure = FirstPanic::new();
        complete_all(&mut failure, completions);

        assert_eq!(
            drops.load(Ordering::SeqCst),
            1,
            "the later panic's payload was destroyed"
        );
        let kept = failure.into_payload().expect("the first panic is kept");
        assert!(
            kept.downcast_ref::<Counted>()
                .is_some_and(|payload| payload.first),
            "the kept panic is the first"
        );
        flui_foundation::panic::discard_payload(kept);
        for request in &mut requests {
            assert!(
                matches!(
                    std::pin::Pin::new(request).poll(&mut Context::from_waker(Waker::noop())),
                    Poll::Ready(Err(TransferError::SourceGone))
                ),
                "every request is answered"
            );
        }
    }
}
