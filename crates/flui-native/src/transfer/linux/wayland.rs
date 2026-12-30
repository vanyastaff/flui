//! The seats' data devices: `wl_data_device_manager` and one
//! `wl_data_device` on each seat the input holds, shared by every kind of
//! transfer that goes through them (the clipboard's selection, a drag).
//!
//! A client gets a seat's selection and its drags on one data device per
//! seat: Weston tells a drag only to the first device a client made on the
//! seat. So the devices belong to no feature: the loop binds the manager as
//! the compositor announces it, keeps a device on each seat the input holds
//! and lets them go as it ends, and the features reach the devices through
//! [`DataDevices`].
//!
//! - **A seat's selection** reaches its device as a data offer named by
//!   `selection`, sent before the keyboard enters one of the client's
//!   surfaces and whenever it changes while the keyboard is in one. The
//!   device keeps the last, and every [`DeviceListener`] hears that one
//!   arrived.
//! - **A drag** over one of the client's surfaces reaches the seat's device as
//!   `enter` with its offer, then `motion`, and `leave` or `drop`. The
//!   [`DragListener`] hears each, and the offer of an `enter` is its own
//!   from then on; with no listener the offer is let go of at `leave` or
//!   `drop`.
//! - **A drag the client starts** goes from a seat's device under the
//!   serial of the pointer grab its origin surface holds
//!   ([`DataDevices::start_drag`]).
//!
//! An offer is an object the compositor makes the client hold: a device
//! introduces it (`data_offer`) before the event that says what it is. Each
//! device keeps the one it introduced last until a `selection` or an `enter`
//! names it, and destroys it when it introduces the next or goes
//! ([`DeviceOffers`]), so a compositor introducing offers it never names
//! leaves one a device. An offer an event names on a device already let go
//! of is destroyed as it comes.
//!
//! The dispatch records what the compositor said and runs no handler; a
//! listener hears it with nothing of the devices held.

use std::any::Any;
use std::cell::RefCell;
use std::rc::{self, Rc};

use wayland_client::protocol::wl_data_device::{self, WlDataDevice};
use wayland_client::protocol::wl_data_device_manager::{self, DndAction, WlDataDeviceManager};
use wayland_client::protocol::wl_data_offer::{self, WlDataOffer};
use wayland_client::protocol::wl_data_source::WlDataSource;
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, event_created_child};

use crate::host::{MAX_OFFERED_TYPES, MAX_TYPE_LEN};
use crate::owner::linux::wayland::WaylandState;

pub(crate) mod pipe;

/// The newest `wl_data_device_manager`: version 3 adds the drag actions,
/// version 2 lets a device be released.
const MANAGER_VERSION: u32 = 3;

/// What a feature hears of the devices.
pub(crate) trait DeviceListener {
    /// A seat's device was told a selection offer: another client's, or the
    /// application's own as the compositor holds it.
    fn selection_arrived(&self);
}

/// What a seat's device was told of a drag over one of the client's
/// surfaces.
#[derive(Debug)]
pub(crate) enum DragWire {
    /// The drag entered `surface` at (`x`, `y`), surface-local, under
    /// `serial`, offering `offer`: the listener's from now on, `None` for a
    /// drag that offers nothing.
    Enter {
        serial: u32,
        surface: WlSurface,
        x: f64,
        y: f64,
        offer: Option<WlDataOffer>,
    },
    /// The pointer moved to (`x`, `y`) on the surface entered.
    Motion { x: f64, y: f64 },
    /// The drag left the surface, or its source gave up.
    Leave,
    /// The user dropped on the surface entered.
    Drop,
}

/// What the drag feature hears of the devices: called by a dispatch on the
/// owner thread, with nothing of the devices held. It records what it hears
/// and runs no handler.
pub(crate) trait DragListener: Any {
    /// `seat`'s device was told `wire`.
    fn dragged(&self, seat: &WlSeat, wire: DragWire);
}

/// The seats' data devices, as the loop and the features reach them. Cloned
/// handles reach the same devices. See the module docs.
#[derive(Clone)]
pub(crate) struct DataDevices {
    shared: Rc<Shared>,
}

/// What the devices hold, owner-local. A listener is called with no cell of
/// it borrowed. The selection's listeners are the clipboard's owner-local
/// state, and the drag's listener the drag itself; the devices hold each
/// weakly.
struct Shared {
    state: RefCell<State>,
    listeners: RefCell<Vec<rc::Weak<dyn DeviceListener>>>,
    /// The drag feature, which takes the offers of the drags.
    drags: RefCell<Option<rc::Weak<dyn DragListener>>>,
}

#[derive(Default)]
struct State {
    /// `wl_data_device_manager`, by its global's name.
    manager: Option<(u32, WlDataDeviceManager)>,
    /// The queue the devices, their offers and the features' sources report
    /// to.
    queue: Option<QueueHandle<WaylandState>>,
    devices: Vec<SeatDevice>,
    /// What the compositor told of the offers of the devices and the drags.
    told: ToldOffers<WlDataOffer>,
}

/// The offers one device holds: the one it introduced last that no event
/// named yet, the seat's selection, and a drag's. Every offer a device
/// introduces is in one of the three or handed back to be destroyed, so the
/// device holds three at most whatever the compositor sends.
#[derive(Debug)]
pub(crate) struct DeviceOffers<Offer> {
    /// The offer introduced last (`data_offer`) and named by no event yet.
    introduced: Option<Offer>,
    /// The offer of the seat's selection; `None` when it holds none.
    selection: Option<Offer>,
    /// The offer of a drag over one of the client's surfaces, held here only
    /// while no [`DragListener`] takes it.
    dragged: Option<Offer>,
}

impl<Offer> Default for DeviceOffers<Offer> {
    fn default() -> Self {
        Self {
            introduced: None,
            selection: None,
            dragged: None,
        }
    }
}

impl<Offer: PartialEq> DeviceOffers<Offer> {
    /// The device introduced `offer`. Hands back the one it introduced
    /// before, which no event named and none will: to be destroyed.
    #[must_use]
    pub(crate) fn introduce(&mut self, offer: Offer) -> Option<Offer> {
        self.introduced.replace(offer)
    }

    /// An event named `offer`, which is something from now on: no longer
    /// the one waiting for its name.
    pub(crate) fn name(&mut self, offer: &Offer) {
        if self.introduced.as_ref() == Some(offer) {
            self.introduced = None;
        }
    }

    /// The seat's selection is `offer` now. Hands back the selection it
    /// replaces, to be destroyed, unless it is still held.
    #[must_use]
    pub(crate) fn select(&mut self, offer: Option<Offer>) -> Option<Offer> {
        if let Some(offer) = &offer {
            self.name(offer);
        }
        let replaced = std::mem::replace(&mut self.selection, offer);
        self.unless_held(replaced)
    }

    /// A drag entered offering `offer`, which no listener takes. Hands back
    /// the drag's offer it replaces, to be destroyed, unless it is still
    /// held.
    #[must_use]
    pub(crate) fn drag(&mut self, offer: Option<Offer>) -> Option<Offer> {
        if let Some(offer) = &offer {
            self.name(offer);
        }
        let replaced = std::mem::replace(&mut self.dragged, offer);
        self.unless_held(replaced)
    }

    /// The drag left or dropped. Hands back its offer, to be destroyed,
    /// unless it is the selection's too.
    #[must_use]
    pub(crate) fn end_drag(&mut self) -> Option<Offer> {
        let ended = self.dragged.take();
        self.unless_held(ended)
    }

    /// The offer of the seat's selection; `None` when it holds none.
    pub(crate) const fn selection(&self) -> Option<&Offer> {
        self.selection.as_ref()
    }

    /// Every offer held, each once, as the device goes: to be destroyed.
    pub(crate) fn into_held(self) -> impl Iterator<Item = Offer> {
        let Self {
            introduced,
            selection,
            dragged,
        } = self;
        let dragged = dragged.filter(|offer| Some(offer) != selection.as_ref());
        [introduced, selection, dragged].into_iter().flatten()
    }

    /// `replaced` unless an event named it again as what is held now.
    fn unless_held(&self, replaced: Option<Offer>) -> Option<Offer> {
        replaced.filter(|offer| {
            Some(offer) != self.selection.as_ref() && Some(offer) != self.dragged.as_ref()
        })
    }
}

/// One seat's data device and the offers it holds.
struct SeatDevice {
    seat: WlSeat,
    device: WlDataDevice,
    offers: DeviceOffers<WlDataOffer>,
}

impl SeatDevice {
    fn release(self) {
        for offer in self.offers.into_held() {
            offer.destroy();
        }
        // `release` exists from version 2; below it the proxy is just
        // dropped.
        if self.device.version() >= 2 {
            self.device.release();
        }
    }
}

/// A seat's selection as a feature reads it.
pub(crate) struct SeatSelection {
    /// The seat.
    pub(crate) seat: WlSeat,
    /// The offer of its selection; `None` when it holds none.
    pub(crate) offer: Option<WlDataOffer>,
}

impl DataDevices {
    /// The devices of a loop on the calling thread, with no global bound
    /// yet.
    pub(crate) fn new() -> Self {
        Self {
            shared: Rc::new(Shared {
                state: RefCell::default(),
                listeners: RefCell::default(),
                drags: RefCell::default(),
            }),
        }
    }

    /// `listener` hears what the devices are told from now on, while it
    /// lives.
    pub(crate) fn listen(&self, listener: rc::Weak<dyn DeviceListener>) {
        self.shared.listeners.borrow_mut().push(listener);
    }

    /// `listener` hears the drags over the client's surfaces from now on,
    /// while it lives, and takes their offers.
    pub(crate) fn listen_drags(&self, listener: rc::Weak<dyn DragListener>) {
        *self.shared.drags.borrow_mut() = Some(listener);
    }

    /// The drag listener, while it lives: what the dispatch of a drag's
    /// objects records into.
    pub(crate) fn drags(&self) -> Option<Rc<dyn DragListener>> {
        self.shared
            .drags
            .borrow()
            .as_ref()
            .and_then(rc::Weak::upgrade)
    }

    /// The compositor announced global `name`: bind it if it is the data
    /// device manager.
    pub(crate) fn global(
        &self,
        registry: &WlRegistry,
        name: u32,
        interface: &str,
        version: u32,
        queue: &QueueHandle<WaylandState>,
    ) {
        if interface != WlDataDeviceManager::interface().name {
            return;
        }
        let mut state = self.shared.state.borrow_mut();
        // A second announcement would bind an object nothing destroys.
        if state.manager.is_some() {
            return;
        }
        let manager = registry.bind::<WlDataDeviceManager, (), WaylandState>(
            name,
            version.min(MANAGER_VERSION),
            queue,
            (),
        );
        state.manager = Some((name, manager));
        state.queue = Some(queue.clone());
    }

    /// The compositor removed global `name`: the devices go with the
    /// manager.
    pub(crate) fn global_removed(&self, name: u32) {
        let gone = {
            let mut state = self.shared.state.borrow_mut();
            if state
                .manager
                .as_ref()
                .is_some_and(|(held, _)| *held == name)
            {
                state.manager = None;
                std::mem::take(&mut state.devices)
            } else {
                Vec::new()
            }
        };
        gone.into_iter().for_each(SeatDevice::release);
    }

    /// The seats the input holds now: each has a data device, and a seat
    /// gone lets go of its own.
    pub(crate) fn seats(&self, seats: &[WlSeat]) {
        let gone = {
            let mut state = self.shared.state.borrow_mut();
            let (kept, gone) = std::mem::take(&mut state.devices)
                .into_iter()
                .partition(|device| seats.contains(&device.seat));
            state.devices = kept;
            if let (Some((_, manager)), Some(queue)) = (&state.manager, &state.queue) {
                let manager = manager.clone();
                let queue = queue.clone();
                for seat in seats {
                    if state.devices.iter().any(|device| device.seat == *seat) {
                        continue;
                    }
                    let device = manager.get_data_device(seat, &queue, ());
                    state.devices.push(SeatDevice {
                        seat: seat.clone(),
                        device,
                        offers: DeviceOffers::default(),
                    });
                }
            }
            gone
        };
        gone.into_iter().for_each(SeatDevice::release);
    }

    /// The loop ends: let go of the devices and the offers they hold.
    pub(crate) fn release(&self) {
        let State { devices, .. } = std::mem::take(&mut *self.shared.state.borrow_mut());
        devices.into_iter().for_each(SeatDevice::release);
    }

    /// The selection a read reads: `seat`'s, or else the first seat's that
    /// holds one; `None` with no device.
    pub(crate) fn selection(&self, seat: Option<&WlSeat>) -> Option<SeatSelection> {
        let state = self.shared.state.borrow();
        let device = state
            .devices
            .iter()
            .find(|device| Some(&device.seat) == seat)
            .or_else(|| {
                state
                    .devices
                    .iter()
                    .find(|device| device.offers.selection().is_some())
            })?;
        Some(SeatSelection {
            seat: device.seat.clone(),
            offer: device.offers.selection().cloned(),
        })
    }

    /// The offer of `seat`'s selection; `None` when it holds none. For a
    /// test.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn selection_of(&self, seat: &WlSeat) -> Option<WlDataOffer> {
        let state = self.shared.state.borrow();
        state
            .devices
            .iter()
            .find(|device| device.seat == *seat)?
            .offers
            .selection()
            .cloned()
    }

    /// Whether `seat` has a data device, on which a drag of it is told: not
    /// once the seat went, or the manager did.
    pub(crate) fn serves(&self, seat: &WlSeat) -> bool {
        let state = self.shared.state.borrow();
        state.devices.iter().any(|device| device.seat == *seat)
    }

    /// Whether a source made here hears the drop and the finish, so a drag
    /// session it carries can end: the manager is bound at version 3.
    pub(crate) fn starts_drags(&self) -> bool {
        self.shared
            .state
            .borrow()
            .manager
            .as_ref()
            .is_some_and(|(_, manager)| manager.version() >= MANAGER_VERSION)
    }

    /// A data source reporting to the loop's queue with `data`; `None`
    /// before the manager is bound.
    pub(crate) fn create_source<U>(&self, data: U) -> Option<WlDataSource>
    where
        U: Send + Sync + 'static,
        WaylandState: Dispatch<WlDataSource, U>,
    {
        let state = self.shared.state.borrow();
        let (_, manager) = state.manager.as_ref()?;
        Some(manager.create_data_source(state.queue.as_ref()?, data))
    }

    /// Set `source` as `seat`'s selection under the input `serial`; `false`
    /// when the seat has no device.
    pub(crate) fn set_selection(&self, seat: &WlSeat, source: &WlDataSource, serial: u32) -> bool {
        let state = self.shared.state.borrow();
        let Some(device) = state.devices.iter().find(|device| device.seat == *seat) else {
            return false;
        };
        device.device.set_selection(Some(source), serial);
        true
    }

    /// Start a drag of `source` from `origin` on `seat`, under the serial of
    /// the grab `origin` holds; `false` when the seat has no device.
    pub(crate) fn start_drag(
        &self,
        seat: &WlSeat,
        source: &WlDataSource,
        origin: &WlSurface,
        serial: u32,
    ) -> bool {
        let state = self.shared.state.borrow();
        let Some(device) = state.devices.iter().find(|device| device.seat == *seat) else {
            return false;
        };
        device.device.start_drag(Some(source), origin, None, serial);
        true
    }

    /// The queue the devices report to, once the manager is bound.
    pub(crate) fn queue(&self) -> Option<QueueHandle<WaylandState>> {
        self.shared.state.borrow().queue.clone()
    }

    /// Run `f` with what the compositor told of `offer`; `None` for an offer
    /// it told nothing of.
    pub(crate) fn told<R>(
        &self,
        offer: &WlDataOffer,
        f: impl FnOnce(&OfferTold) -> R,
    ) -> Option<R> {
        self.shared.state.borrow().told.get(offer).map(f)
    }

    /// Record with `f` what the compositor told of `offer`.
    fn tell(&self, offer: &WlDataOffer, f: impl FnOnce(&mut OfferTold)) {
        self.shared.state.borrow_mut().told.tell(offer, f);
    }
}

// ---- The dispatch of the devices' objects on the owner's queue: each
// records what the compositor said, and runs no handler.

/// A data offer's user data, none of its state: what the compositor told of
/// the offer is kept on the owner thread in a [`ToldOffers`], the data
/// devices' for a `wl_data_offer` and the primary selection's for its offers.
pub(crate) struct OfferData;

/// A protocol object that can tell whether it is still alive: a destroyed
/// proxy is not.
pub(crate) trait LiveObject: Clone + PartialEq {
    fn is_live(&self) -> bool;
}

impl<P: Proxy + PartialEq> LiveObject for P {
    fn is_live(&self) -> bool {
        self.is_alive()
    }
}

/// What the compositor told of the offers of one kind, owner-local: an
/// offer's user data hold none of it, since `wayland-client` requires them
/// to be `Send + Sync`. The offers destroyed since an offer was first told of
/// are dropped as the next one is, so the table holds at most the offers
/// alive at that moment and the new one.
#[derive(Debug)]
pub(crate) struct ToldOffers<Offer> {
    told: Vec<(Offer, OfferTold)>,
}

impl<Offer> Default for ToldOffers<Offer> {
    fn default() -> Self {
        Self { told: Vec::new() }
    }
}

impl<Offer: LiveObject> ToldOffers<Offer> {
    /// What the compositor told of `offer`; `None` for an offer it told
    /// nothing of.
    pub(crate) fn get(&self, offer: &Offer) -> Option<&OfferTold> {
        self.told
            .iter()
            .find(|(held, _)| held == offer)
            .map(|(_, told)| told)
    }

    /// Record with `f` what the compositor told of `offer`. The first event
    /// of an offer drops the record of every offer destroyed since.
    pub(crate) fn tell(&mut self, offer: &Offer, f: impl FnOnce(&mut OfferTold)) {
        if !self.told.iter().any(|(held, _)| held == offer) {
            self.told.retain(|(held, _)| held.is_live());
            self.told.push((offer.clone(), OfferTold::default()));
        }
        if let Some((_, told)) = self.told.iter_mut().find(|(held, _)| held == offer) {
            f(told);
        }
    }
}

/// What the compositor told of one offer.
#[derive(Debug, Default)]
pub(crate) struct OfferTold {
    /// Each type offered, once, in the order first offered, of the first
    /// [`MAX_OFFERED_TYPES`] `offer` events, none longer than
    /// [`MAX_TYPE_LEN`]: the types every host's drag reads of its source.
    types: Vec<String>,
    /// How many `offer` events were read, up to [`MAX_OFFERED_TYPES`]: a
    /// repeated or over-long name counts, as it does in an X11 type list.
    read: usize,
    /// The actions a drag's source permits (`source_actions`, version 3);
    /// `None` before the compositor told them.
    source_actions: Option<DndAction>,
    /// The action the compositor chose for a drag (`action`, version 3);
    /// `None` before it chose one.
    action: Option<DndAction>,
}

impl OfferTold {
    /// Record an `offer` event: one of the first [`MAX_OFFERED_TYPES`] keeps
    /// its type when it is no longer than [`MAX_TYPE_LEN`] and not offered
    /// before; every later one is ignored.
    pub(crate) fn offer(&mut self, mime_type: String) {
        if self.read == MAX_OFFERED_TYPES {
            return;
        }
        self.read += 1;
        if mime_type.len() <= MAX_TYPE_LEN && !self.types.contains(&mime_type) {
            self.types.push(mime_type);
        }
    }

    /// The types offered, in the order first offered.
    pub(crate) fn types(&self) -> &[String] {
        &self.types
    }

    /// The actions a drag's source permits; `None` before the compositor
    /// told them, as below version 3 it never does.
    pub(crate) fn source_actions(&self) -> Option<DndAction> {
        self.source_actions
    }

    /// The action the compositor chose for a drag; `None` before it chose
    /// one, as below version 3 it never does.
    pub(crate) fn action(&self) -> Option<DndAction> {
        self.action
    }
}

/// The actions `bits` name; bits no action has are dropped.
fn actions(bits: u32) -> DndAction {
    DndAction::from_bits_truncate(bits)
}

impl Dispatch<WlDataDeviceManager, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &WlDataDeviceManager,
        _: wl_data_device_manager::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // The manager has no events.
    }
}

/// A data device has no user data: its dispatch reaches the devices through
/// the state of the queue it runs on, which holds the loop's one
/// [`DataDevices`], the one that made it.
impl Dispatch<WlDataDevice, ()> for WaylandState {
    fn event(
        wayland: &mut Self,
        device: &WlDataDevice,
        event: wl_data_device::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let shared = Rc::clone(&wayland.devices.shared);
        let drags = wayland.devices.drags();
        let wire = match (&drags, event) {
            (
                Some(_),
                wl_data_device::Event::Enter {
                    serial,
                    surface,
                    x,
                    y,
                    id,
                },
            ) => Ok(DragWire::Enter {
                serial,
                surface,
                x,
                y,
                offer: id,
            }),
            (Some(_), wl_data_device::Event::Motion { x, y, .. }) => Ok(DragWire::Motion { x, y }),
            (Some(_), wl_data_device::Event::Leave) => Ok(DragWire::Leave),
            (Some(_), wl_data_device::Event::Drop) => Ok(DragWire::Drop),
            (_, event) => Err(event),
        };
        let event = match wire {
            Ok(wire) => {
                let seat = {
                    let mut state = shared.state.borrow_mut();
                    state
                        .devices
                        .iter_mut()
                        .find(|held| held.device == *device)
                        .map(|held| {
                            // The listener's from here: the device waits on no
                            // name for it.
                            if let DragWire::Enter {
                                offer: Some(offer), ..
                            } = &wire
                            {
                                held.offers.name(offer);
                            }
                            held.seat.clone()
                        })
                };
                match (drags, seat) {
                    // Heard with nothing of the devices held.
                    (Some(drags), Some(seat)) => drags.dragged(&seat, wire),
                    // A device let go of: its drag's offer goes with it.
                    (_, _) => {
                        if let DragWire::Enter {
                            offer: Some(offer), ..
                        } = wire
                        {
                            offer.destroy();
                        }
                    }
                }
                return;
            }
            Err(event) => event,
        };
        let selection = matches!(&event, wl_data_device::Event::Selection { id: Some(_) });
        let unheld = {
            let mut state = shared.state.borrow_mut();
            if let Some(held) = state.devices.iter_mut().find(|held| held.device == *device) {
                match event {
                    wl_data_device::Event::DataOffer { id } => held.offers.introduce(id),
                    wl_data_device::Event::Selection { id } => held.offers.select(id),
                    wl_data_device::Event::Enter { id, .. } => held.offers.drag(id),
                    wl_data_device::Event::Leave | wl_data_device::Event::Drop => {
                        held.offers.end_drag()
                    }
                    _ => None,
                }
            } else {
                // A device let go of holds nothing: the offer its event
                // brings goes as it comes.
                match event {
                    wl_data_device::Event::DataOffer { id } => Some(id),
                    wl_data_device::Event::Selection { id }
                    | wl_data_device::Event::Enter { id, .. } => id,
                    _ => None,
                }
            }
        };
        if let Some(offer) = unheld {
            offer.destroy();
        }
        if selection {
            // Heard with nothing of the devices held: a listener may read
            // them.
            let listeners = {
                let mut listeners = shared.listeners.borrow_mut();
                listeners.retain(|listener| listener.strong_count() > 0);
                listeners.clone()
            };
            for listener in listeners.iter().filter_map(rc::Weak::upgrade) {
                listener.selection_arrived();
            }
        }
    }

    event_created_child!(WaylandState, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, OfferData),
    ]);
}

impl Dispatch<WlDataOffer, OfferData> for WaylandState {
    fn event(
        wayland: &mut Self,
        offer: &WlDataOffer,
        event: wl_data_offer::Event,
        _: &OfferData,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let devices = &wayland.devices;
        match event {
            wl_data_offer::Event::Offer { mime_type } => {
                devices.tell(offer, |told| told.offer(mime_type));
            }
            wl_data_offer::Event::SourceActions { source_actions } => {
                let source_actions = actions(u32::from(source_actions));
                devices.tell(offer, |told| told.source_actions = Some(source_actions));
            }
            wl_data_offer::Event::Action { dnd_action } => {
                let action = actions(u32::from(dnd_action));
                devices.tell(offer, |told| told.action = Some(action));
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A compositor that introduces offer after offer and names none leaves
    /// a device one: each is handed back for its destruction as the next
    /// comes. An offer an event names is held as what the event says, and
    /// handed back when the next of its kind replaces it; one named again is
    /// the one held; and the device's end hands back all it holds, each
    /// once.
    #[test]
    fn a_device_holds_one_offer_no_event_named() {
        let mut offers = DeviceOffers::default();
        let mut destroyed = Vec::new();
        for offer in 0..10_000_u32 {
            destroyed.extend(offers.introduce(offer));
        }
        assert_eq!(destroyed, (0..9_999).collect::<Vec<u32>>());

        assert_eq!(offers.select(Some(9_999)), None, "the first selection");
        assert_eq!(offers.selection(), Some(&9_999));
        assert_eq!(
            offers.introduce(10_000),
            None,
            "a named offer waits no more"
        );
        assert_eq!(offers.select(Some(10_000)), Some(9_999), "the one replaced");
        assert_eq!(offers.select(Some(10_000)), None, "named again");

        assert_eq!(offers.introduce(10_001), None);
        assert_eq!(offers.drag(Some(10_001)), None);
        assert_eq!(offers.drag(Some(10_000)), Some(10_001), "a second enter");
        assert_eq!(offers.end_drag(), None, "the selection's offer stays");
        assert_eq!(offers.select(None), Some(10_000), "the selection cleared");

        assert_eq!(offers.introduce(1), None);
        assert_eq!(offers.introduce(2), Some(1));
        assert_eq!(offers.select(Some(3)), None);
        assert_eq!(offers.drag(Some(3)), None);
        assert_eq!(offers.into_held().collect::<Vec<u32>>(), [2, 3]);
    }

    /// An offer keeps each type once, in the order first offered, of the
    /// first [`MAX_OFFERED_TYPES`] `offer` events, none longer than
    /// [`MAX_TYPE_LEN`]: a repeated or over-long name counts toward them, and
    /// nothing past them is read, however many the owner sends.
    #[test]
    fn an_offer_keeps_each_type_once_and_no_more_than_its_bound() {
        let mut data = OfferTold::default();
        data.offer("text/plain;charset=UTF-8".to_owned());
        data.offer("x".repeat(MAX_TYPE_LEN + 1));
        data.offer("text/plain;charset=UTF-8".to_owned());
        data.offer("UTF8_STRING".to_owned());
        assert_eq!(
            data.types(),
            [
                "text/plain;charset=UTF-8".to_owned(),
                "UTF8_STRING".to_owned()
            ]
        );
        for n in 0..10_000 {
            data.offer(format!("application/x-{n}"));
        }
        assert_eq!(
            data.types().len(),
            2 + MAX_OFFERED_TYPES - 4,
            "the events past the first {MAX_OFFERED_TYPES} are not read"
        );
        assert_eq!(
            data.types().last().cloned(),
            Some(format!("application/x-{}", MAX_OFFERED_TYPES - 5))
        );
    }

    /// An offer a test makes: its id, and whether it is still alive.
    #[derive(Clone)]
    struct Live(u32, std::rc::Rc<std::cell::Cell<bool>>);

    impl PartialEq for Live {
        fn eq(&self, other: &Self) -> bool {
            self.0 == other.0
        }
    }

    impl LiveObject for Live {
        fn is_live(&self) -> bool {
            self.1.get()
        }
    }

    /// What the compositor told of an offer is kept per offer, and an offer
    /// destroyed since is dropped as the next is first told of: offers made
    /// and destroyed one after another leave in the table only the offers
    /// still alive, however many there were.
    #[test]
    fn told_offers_keep_each_offer_and_drop_the_destroyed() {
        let mut table = ToldOffers::default();
        let first = Live(0, std::rc::Rc::new(std::cell::Cell::new(true)));
        let second = Live(1, std::rc::Rc::new(std::cell::Cell::new(true)));
        table.tell(&first, |told| told.offer("UTF8_STRING".to_owned()));
        table.tell(&second, |told| told.source_actions = Some(DndAction::Move));
        table.tell(&first, |told| told.offer("text/plain".to_owned()));
        assert_eq!(
            table.get(&first).map(OfferTold::types),
            Some(&["UTF8_STRING".to_owned(), "text/plain".to_owned()][..])
        );
        assert_eq!(
            table.get(&second).and_then(OfferTold::source_actions),
            Some(DndAction::Move)
        );
        assert!(
            table.get(&Live(2, first.1.clone())).is_none(),
            "told nothing"
        );

        let mut previous = second;
        for id in 2..1_000 {
            previous.1.set(false);
            let offer = Live(id, std::rc::Rc::new(std::cell::Cell::new(true)));
            table.tell(&offer, |told| told.offer("UTF8_STRING".to_owned()));
            previous = offer;
        }
        // `first` is still alive, and each destroyed one went as the next came.
        assert_eq!(table.told.len(), 2);
        assert!(table.get(&first).is_some());
        assert!(table.get(&previous).is_some());
    }
}
