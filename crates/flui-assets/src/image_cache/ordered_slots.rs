//! A bounded set of slots, each freed one handed to the waiter of the higher
//! level admitted earliest.
//!
//! A cache keeps two: load slots, which a load reserves at admission
//! ([`OrderedSlots::reserve`], [`OrderedSlots::reserve_start`]) and holds
//! from before its read until its decode returns, and decode slots, which it
//! holds while it decodes. Loads reach each queue in whatever order their
//! earlier steps finish; [`OrderedSlots`] orders the waiters by level, then by
//! admission instead (ADR-0431).
//!
//! The levels are two: a load with a visible vote ([`Rank::is_visible`]) waits
//! ahead of every prefetch load, whatever their admission order. A load's
//! level is read from its [`Rank`] under the queue's lock, both when it joins
//! the queue and in [`OrderedSlots::reprioritize`], so a vote changed while
//! the load waits moves it however the two calls interleave: the later read
//! sees the later vote.
//!
//! The queue is work-conserving: it orders only loads that are waiting. A free
//! slot goes to whoever asks while no one waits, so a load still fetching its
//! bytes reserves no decode slot, and a ready load admitted after it decodes
//! first rather than leaving the decoder idle behind a slow response. A slot
//! already held is never taken back: a prefetch load that holds one keeps it.
//!
//! A waiter is either a channel its task awaits, or a [`Start`] the queue
//! calls with the slot: a load queued that way holds no task anywhere until
//! its slot is free, so a lane's admission window is never spent on a load
//! that only waits.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_foundation::sync::CrossThreadMutex;
use tokio::sync::oneshot;

/// A load's place in admission order: lower is earlier. Each load takes its
/// own, so a queue holds at most one waiter per order.
pub(crate) type AdmissionOrder = u64;

/// What a queued waiter does with its slot once the queue reaches it: starts
/// its load, which keeps the slot, or hands the slot back unused when the
/// load was abandoned while it waited.
pub(crate) type Start = Box<dyn FnOnce(Slot) -> Option<Slot> + Send>;

/// How many of a load's subscribers ask for it as visible: a load with one or
/// more waits at the visible level of both slot queues.
///
/// Written under the lock of the priority that casts each vote, read under a
/// queue's lock; the queue reads it again in
/// [`reprioritize`](OrderedSlots::reprioritize) after every change.
#[derive(Debug, Default)]
pub(crate) struct Rank {
    visible: AtomicUsize,
}

impl Rank {
    /// Counts one more visible vote.
    pub(crate) fn raise(&self) {
        self.visible.fetch_add(1, Ordering::AcqRel);
    }

    /// Takes one visible vote back.
    pub(crate) fn lower(&self) {
        let previous = self.visible.fetch_sub(1, Ordering::AcqRel);
        debug_assert!(previous > 0, "BUG: a rank lowered below no votes");
    }

    /// Whether any subscriber asks for the load as visible.
    pub(crate) fn is_visible(&self) -> bool {
        self.visible.load(Ordering::Acquire) > 0
    }
}

/// Hands out at most `slots` [`Slot`]s: a free one to any caller while none
/// waits, each freed one to the earliest-admitted waiter of the visible level,
/// else of the prefetch level.
pub(crate) struct OrderedSlots {
    state: CrossThreadMutex<QueueState>,
}

struct QueueState {
    free: usize,
    /// Waiters of loads with a visible vote, by admission order.
    visible: BTreeMap<AdmissionOrder, Grant>,
    /// Waiters of loads with none, by admission order.
    prefetch: BTreeMap<AdmissionOrder, Grant>,
}

impl QueueState {
    fn is_empty(&self) -> bool {
        self.visible.is_empty() && self.prefetch.is_empty()
    }

    /// Queues `grant` at the level `rank` reads now.
    fn push(&mut self, order: AdmissionOrder, rank: &Rank, grant: Grant) {
        let level = if rank.is_visible() {
            &mut self.visible
        } else {
            &mut self.prefetch
        };
        let replaced = level.insert(order, grant);
        assert!(
            replaced.is_none(),
            "BUG: a load joined one slot queue twice under one admission order"
        );
    }

    /// The waiter served next: the earliest of the visible level, else of the
    /// prefetch level.
    fn pop(&mut self) -> Option<Grant> {
        self.visible
            .pop_first()
            .or_else(|| self.prefetch.pop_first())
            .map(|(_, grant)| grant)
    }
}

/// How a waiter takes its slot.
enum Grant {
    /// Sent to the task that awaits it.
    Send(oneshot::Sender<Slot>),
    /// Handed to a start, on the thread that freed the slot.
    Start(Start),
}

/// One slot held; dropping it frees the slot for the next
/// waiter.
pub(crate) struct Slot {
    queue: Option<Arc<OrderedSlots>>,
}

impl Drop for Slot {
    fn drop(&mut self) {
        if let Some(queue) = self.queue.take() {
            OrderedSlots::release(&queue);
        }
    }
}

/// A slot taken, or a place held in the queue for one. Dropping it gives the
/// slot back or gives up the place.
pub(crate) enum Reservation {
    Granted(Slot),
    Queued(oneshot::Receiver<Slot>),
}

impl Reservation {
    /// The slot, once the queue reaches this reservation, or `None` if the
    /// reservation was cancelled before a slot was granted.
    pub(crate) async fn granted(self) -> Option<Slot> {
        match self {
            Self::Granted(slot) => Some(slot),
            Self::Queued(rx) => rx.await.ok(),
        }
    }
}

impl OrderedSlots {
    pub(crate) fn new(slots: usize) -> Self {
        Self {
            state: CrossThreadMutex::new(QueueState {
                free: slots,
                visible: BTreeMap::new(),
                prefetch: BTreeMap::new(),
            }),
        }
    }

    /// Waits for a slot, behind every waiter of a higher level and every
    /// waiter of its level admitted before `order`; `None` if cancelled first.
    pub(crate) async fn acquire(
        self: &Arc<Self>,
        order: AdmissionOrder,
        rank: &Rank,
    ) -> Option<Slot> {
        self.reserve(order, rank).granted().await
    }

    /// Takes a free slot, or a place in the queue, now, on the calling
    /// thread. A caller that reserves at admission, under the lock that
    /// assigns `order`, holds its place however late its task first runs.
    pub(crate) fn reserve(self: &Arc<Self>, order: AdmissionOrder, rank: &Rank) -> Reservation {
        let mut state = self.state.lock();
        if let Some(slot) = self.take_free(&mut state) {
            return Reservation::Granted(slot);
        }
        let (tx, rx) = oneshot::channel();
        state.push(order, rank, Grant::Send(tx));
        Reservation::Queued(rx)
    }

    /// Takes a free slot and hands `start` back with it for the caller to
    /// run once it holds no lock, or queues `start` to be called with the
    /// slot freed for it.
    pub(crate) fn reserve_start(
        self: &Arc<Self>,
        order: AdmissionOrder,
        rank: &Rank,
        start: Start,
    ) -> Option<(Slot, Start)> {
        let mut state = self.state.lock();
        if let Some(slot) = self.take_free(&mut state) {
            return Some((slot, start));
        }
        state.push(order, rank, Grant::Start(start));
        None
    }

    /// Moves the waiter of `order`, if it waits, to the level `rank` reads
    /// now. Called after every change of `rank`; a load not waiting here
    /// reads `rank` when it joins.
    pub(crate) fn reprioritize(&self, order: AdmissionOrder, rank: &Rank) {
        let mut state = self.state.lock();
        let state = &mut *state;
        let (from, to) = if rank.is_visible() {
            (&mut state.prefetch, &mut state.visible)
        } else {
            (&mut state.visible, &mut state.prefetch)
        };
        if let Some(grant) = from.remove(&order) {
            to.insert(order, grant);
        }
    }

    /// Removes the queued waiter of `order`, if it has not been granted a slot
    /// yet, and drops its grant outside the queue's lock.
    pub(crate) fn cancel(&self, order: AdmissionOrder) {
        let removed = {
            let mut state = self.state.lock();
            state
                .visible
                .remove(&order)
                .or_else(|| state.prefetch.remove(&order))
        };
        drop(removed);
    }

    #[cfg(test)]
    pub(crate) fn queued_len(&self) -> usize {
        let state = self.state.lock();
        state.visible.len() + state.prefetch.len()
    }

    /// A free slot, while no one waits for one.
    fn take_free(self: &Arc<Self>, state: &mut QueueState) -> Option<Slot> {
        if state.free == 0 || !state.is_empty() {
            return None;
        }
        state.free -= 1;
        Some(Slot {
            queue: Some(Arc::clone(self)),
        })
    }

    /// Hands the freed slot to the first live waiter, or returns it.
    ///
    /// Runs inside [`Slot::drop`]: waiter hand-off panics are contained so an
    /// active unwind never double-panics (ADR-0281), and the first panic is
    /// resumed only when not already unwinding.
    fn release(queue: &Arc<Self>) {
        let mut first = flui_foundation::panic::FirstPanic::new();
        loop {
            let grant = {
                let mut state = queue.state.lock();
                let Some(grant) = state.pop() else {
                    state.free += 1;
                    break;
                };
                grant
            };
            let slot = Slot {
                queue: Some(Arc::clone(queue)),
            };
            // Handed over outside the lock: a start spawns its load, and a
            // waiter abandoned after the send drops the slot with its
            // channel, which releases it again.
            let outcome = first.contain(|| match grant {
                Grant::Send(tx) => tx.send(slot).err(),
                Grant::Start(start) => start(slot),
            });
            match outcome {
                // Abandoned before the hand-over: disarm the slot it refused
                // and try the next waiter.
                Some(Some(mut refused)) => refused.queue = None,
                // Handed over (`Some(None)`), or the grant panicked (`None`, so
                // any slot it still owned was dropped under containment).
                Some(None) | None => break,
            }
        }
        first.resume();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_contains_panicking_start_during_unwind_without_aborting() {
        let slots = Arc::new(OrderedSlots::new(1));
        let rank = Rank::default();
        rank.raise();

        let (held, _) = slots
            .reserve_start(1, &rank, Box::new(Some))
            .expect("first slot should be granted immediately");

        // Queue a waiter whose `start` callback panics when handed the slot.
        let queued = slots.reserve_start(
            2,
            &rank,
            Box::new(|_slot| {
                panic!("waiter start panicked");
            }),
        );
        assert!(queued.is_none());

        // Drop `held` while already unwinding: `OrderedSlots::release` must
        // contain the waiter panic instead of double-panicking and aborting.
        let unwind_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = held;
            panic!("outer unwind");
        }));
        assert!(unwind_result.is_err());

        // Capacity must still be intact for subsequent reservations.
        let recovered = slots.reserve_start(3, &rank, Box::new(Some));
        assert!(recovered.is_some());
    }
}
