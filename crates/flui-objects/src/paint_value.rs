//! The subscriptions through which a render object's [`PaintValue`]s mark it
//! for paint while it is attached and a value is live (ADR-0423 §3).

use std::{
    cell::RefCell,
    fmt,
    rc::{Rc, Weak},
};

use flui_foundation::{Listenable, ListenerCallback, panic::FirstPanic};
use flui_painting::PaintValue;
use flui_rendering::{RenderUpdateImpact, pipeline::LocalRenderInvalidationHandle};

use crate::subscription::RenderSubscription;

/// What `N` painted values of one render object mark it through: its
/// self-dirty handle while it is attached and, once a live value is
/// subscribed, one shared record of a relay and a subscription slot per
/// value.
///
/// The object stores its values as plain [`PaintValue`]s and gives each a
/// slot index, so an object whose values are all fixed holds a handle and an
/// empty pointer and asks the heap for nothing. The first live value makes the
/// record and its relay, which every live value's cell then lists: an object
/// asks the heap for those two whatever number of its values is live.
///
/// The relay marks the object only while the record lives, and
/// [`detach`](Self::detach) drops the record, so an entry a cell could not
/// withdraw stays silent once the object is detached. A
/// [`replace`](Self::replace) withdraws the replaced value's entry and leaves
/// the record to the others; an entry the old cell could not withdraw
/// repaints the attached object until it detaches.
pub(crate) struct PaintSubscriptions<const N: usize> {
    handle: Option<LocalRenderInvalidationHandle>,
    live: Option<Rc<LiveSlots<N>>>,
}

/// The relay the live values share and the subscription of each slot.
struct LiveSlots<const N: usize> {
    relay: ListenerCallback,
    slots: RefCell<[Option<RenderSubscription>; N]>,
}

impl<const N: usize> Default for PaintSubscriptions<N> {
    fn default() -> Self {
        Self {
            handle: None,
            live: None,
        }
    }
}

impl<const N: usize> fmt::Debug for PaintSubscriptions<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let subscribed = self.live.as_ref().map_or(0, |live| {
            live.slots
                .borrow()
                .iter()
                .filter(|slot| slot.is_some())
                .count()
        });
        f.debug_struct("PaintSubscriptions")
            .field("attached", &self.handle.is_some())
            .field("subscribed", &subscribed)
            .finish()
    }
}

impl<const N: usize> PaintSubscriptions<N> {
    /// Holds `handle` and subscribes each cell of `sources`, the cell
    /// at index `i` into slot `i`.
    pub(crate) fn attach(
        &mut self,
        handle: LocalRenderInvalidationHandle,
        sources: [Option<Rc<dyn Listenable>>; N],
        failure: &mut FirstPanic,
    ) {
        self.detach(failure);
        self.handle = Some(handle);
        for (slot, source) in sources.into_iter().enumerate() {
            self.subscribe(slot, source, failure);
        }
    }

    /// Withdraws every subscription, drops the record that gates the relay
    /// and drops the handle.
    pub(crate) fn detach(&mut self, failure: &mut FirstPanic) {
        self.handle = None;
        let Some(live) = self.live.take() else {
            return;
        };
        for slot in 0..N {
            let subscription = live.slots.borrow_mut()[slot].take();
            if let Some(subscription) = subscription {
                subscription.close(failure);
            }
        }
    }

    /// Replaces `current` with `value`: nothing when `value` paints from the
    /// same source (an equal fixed value or the same cell), otherwise slot
    /// `slot`'s subscription closes, the new value subscribes while the
    /// object is attached, and the object repaints.
    pub(crate) fn replace<T: Copy + PartialEq + 'static>(
        &mut self,
        slot: usize,
        current: &mut PaintValue<T>,
        value: PaintValue<T>,
    ) -> RenderUpdateImpact {
        if current.same_source(&value) {
            return RenderUpdateImpact::NONE;
        }
        let mut failure = FirstPanic::new();
        self.close(slot, &mut failure);
        *current = value;
        self.subscribe(slot, current.listenable(), &mut failure);
        failure.resume();
        RenderUpdateImpact::PAINT
    }

    /// Closes slot `slot`'s subscription, if any.
    fn close(&mut self, slot: usize, failure: &mut FirstPanic) {
        let Some(live) = &self.live else {
            return;
        };
        let subscription = live.slots.borrow_mut()[slot].take();
        if let Some(subscription) = subscription {
            subscription.close(failure);
        }
    }

    /// Subscribes `value` into slot `slot` when it is live and the object
    /// is attached; a fixed value asks nothing of the heap.
    fn subscribe(
        &mut self,
        slot: usize,
        source: Option<Rc<dyn Listenable>>,
        failure: &mut FirstPanic,
    ) {
        let Some(source) = source else {
            return;
        };
        let Some(handle) = &self.handle else {
            return;
        };
        let live = self.live.get_or_insert_with(|| {
            let mark = handle.clone();
            Rc::new_cyclic(|record: &Weak<LiveSlots<N>>| {
                let record = Weak::clone(record);
                LiveSlots {
                    relay: Rc::new(move || {
                        if record.strong_count() > 0 {
                            let _ = mark.request_update(RenderUpdateImpact::PAINT);
                        }
                    }),
                    slots: RefCell::new(std::array::from_fn(|_| None)),
                }
            })
        });
        let subscription =
            RenderSubscription::subscribe_relay(source, Rc::clone(&live.relay), failure);
        live.slots.borrow_mut()[slot] = subscription;
    }
}
