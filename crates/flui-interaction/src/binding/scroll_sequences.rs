//! Wheel and trackpad scroll latches: the first consumer of a source's
//! sequence on a surface keeps it until the sequence ends.

use rustc_hash::FxHashMap;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use flui_foundation::geometry::Point;
use flui_foundation::{IdMint, InputSequenceId};
use flui_platform::input::pointer::{ScrollEvent, ScrollPhase};

use super::{
    SignalSource, pointer_sequences::MAX_SIMULTANEOUS_POINTERS, scroll_contact::Arbitration,
};
use crate::{
    events::PointerSource, gesture::settings::LatchIdle, ids::InputSurface, pointer::ScrollRoute,
};

/// Rc identity is the admission authority: a reentrant Begin cannot be
/// overwritten by the Stop or terminal cleanup of an older scroll round.
/// No user callback or capture is owned by this record.
pub(super) struct ScrollSequence {
    /// The wheel or trackpad sequence this latch serves (ADR-0207 §4).
    pub(super) id: InputSequenceId,
    pub(super) route: RefCell<Option<ScrollRoute>>,
    /// The arena contact this sequence opened because feeds were on the hit
    /// path at its start (ADR-0251). Such a sequence never claims a route.
    pub(super) contact: RefCell<Option<ScrollContact>>,
    last_packet: Cell<flui_platform::EventTime>,
    /// How long the latch may idle after its last packet: the preset's
    /// phase-less or phased value (ADR-0209 §5).
    idle: Cell<std::time::Duration>,
}

impl ScrollSequence {
    /// When the latch lapses without another packet: its idle time after
    /// the last one, on the owner clock [`prepare`](ScrollSequences::prepare)
    /// reads. `None` only past the end of the event timeline.
    pub(super) fn lapses_at(&self) -> Option<flui_platform::EventTime> {
        self.last_packet.get().checked_add(self.idle.get())
    }
}

/// The arena contact a phased touchpad pan opened: the virtual pointer that
/// carries it and where its finger-displacement integral stands.
#[derive(Clone)]
pub(super) struct ScrollContact {
    pub(super) surface: InputSurface,
    pub(super) pointer: PointerSource,
    pub(super) position: Point<f64>,
    /// The scroll targets competing with the feeds, when there are any.
    pub(super) arbitration: Option<Rc<Arbitration>>,
}

pub(super) enum ScrollAdmission {
    Active(Rc<ScrollSequence>),
    Terminal(Option<Rc<ScrollSequence>>),
    Refused,
}

/// First consumptive scroll route per source and surface, bounded like
/// contact routes.
#[derive(Default)]
pub(super) struct ScrollSequences {
    latches: RefCell<FxHashMap<(InputSurface, SignalSource), Rc<ScrollSequence>>>,
    /// Sources whose momentum packets belong to a recognizer that took the
    /// touchpad pan: the platform keeps scrolling after the fingers lift, and
    /// the recognizer already ended with its own velocity (ADR-0251 §5). A
    /// pan with no momentum never clears its entry, so the list is bounded like
    /// the latches: the oldest drop yields to a newer one.
    momentum_dropped: RefCell<Vec<(InputSurface, SignalSource)>>,
}

impl ScrollSequences {
    /// Commit source admission (or terminal withdrawal) before hit testing and
    /// observers, which may reenter the binding.
    ///
    /// A latch idle past its deadline on the owner clock ends here: a
    /// phase-less wheel burst after the preset's contactless idle time, a
    /// phased one that never sent its end phase after the longer phased
    /// time. The next packet then mints a new sequence.
    pub(super) fn prepare(
        &self,
        surface: InputSurface,
        event: &ScrollEvent,
        now: flui_platform::EventTime,
        idle: LatchIdle,
        mint: &IdMint<InputSequenceId>,
        orphans: &mut Vec<ScrollContact>,
    ) -> ScrollAdmission {
        let key = (surface, SignalSource::from(event.pointer));
        let mut sequences = self.latches.borrow_mut();
        sequences.retain(|_, sequence| {
            let live =
                now.saturating_duration_since(sequence.last_packet.get()) < sequence.idle.get();
            if !live {
                orphans.extend(sequence.contact.take());
            }
            live
        });
        let idle = if event.phase.is_none() {
            idle.phase_less
        } else {
            idle.phased
        };
        if matches!(
            event.phase,
            Some(ScrollPhase::Ended | ScrollPhase::Cancelled | ScrollPhase::MomentumEnded)
        ) {
            // Withdrawal precedes terminal observers and consumer callbacks.
            return ScrollAdmission::Terminal(sequences.remove(&key));
        }
        if matches!(
            event.phase,
            Some(ScrollPhase::Began | ScrollPhase::MomentumBegan)
        ) && let Some(replaced) = sequences.remove(&key)
        {
            orphans.extend(replaced.contact.take());
        }
        if let Some(sequence) = sequences.get(&key) {
            sequence.last_packet.set(now);
            sequence.idle.set(idle);
            return ScrollAdmission::Active(Rc::clone(sequence));
        }
        if sequences.len() >= MAX_SIMULTANEOUS_POINTERS {
            // Refuse consumption rather than publish an unlatched gesture.
            // Its fresh observers still receive the packet.
            return ScrollAdmission::Refused;
        }
        let Ok(id) = mint.next() else {
            // An exhausted binding refuses new latches permanently.
            return ScrollAdmission::Refused;
        };
        let sequence = Rc::new(ScrollSequence {
            id,
            route: RefCell::new(None),
            contact: RefCell::new(None),
            last_packet: Cell::new(now),
            idle: Cell::new(idle),
        });
        sequences.insert(key, Rc::clone(&sequence));
        ScrollAdmission::Active(sequence)
    }

    /// Whether `event` goes on with a sequence that has its consumer, a route or a contact: it is
    /// that one's wherever the pointer is by `now`.
    pub(super) fn is_claimed(
        &self,
        surface: InputSurface,
        event: &ScrollEvent,
        now: flui_platform::EventTime,
    ) -> bool {
        if matches!(
            event.phase,
            Some(ScrollPhase::Began | ScrollPhase::MomentumBegan)
        ) {
            return false;
        }
        let key = (surface, SignalSource::from(event.pointer));
        self.latches.borrow().get(&key).is_some_and(|sequence| {
            now.saturating_duration_since(sequence.last_packet.get()) < sequence.idle.get()
                && (sequence.route.borrow().is_some() || sequence.contact.borrow().is_some())
        })
    }

    pub(super) fn is_current(
        &self,
        surface: InputSurface,
        pointer: PointerSource,
        sequence: &Rc<ScrollSequence>,
    ) -> bool {
        self.latches
            .borrow()
            .get(&(surface, SignalSource::from(pointer)))
            .is_some_and(|current| Rc::ptr_eq(current, sequence))
    }

    /// End `source`'s latch on every surface: the source cancelled or left. The
    /// contacts those latches opened are returned, so the caller cancels them.
    pub(super) fn withdraw_source(&self, source: SignalSource) -> Vec<ScrollContact> {
        let mut orphans = Vec::new();
        self.latches.borrow_mut().retain(|(_, latched), sequence| {
            let keep = *latched != source;
            if !keep {
                orphans.extend(sequence.contact.take());
            }
            keep
        });
        self.momentum_dropped
            .borrow_mut()
            .retain(|(_, dropped)| *dropped != source);
        orphans
    }

    /// End every latch on `surface`: the surface stopped showing what its
    /// latches were routed to. The contacts those latches opened are
    /// returned, so the caller cancels them.
    pub(super) fn withdraw_surface(&self, surface: InputSurface) -> Vec<ScrollContact> {
        let mut orphans = Vec::new();
        self.latches.borrow_mut().retain(|(on, _), sequence| {
            let keep = *on != surface;
            if !keep {
                orphans.extend(sequence.contact.take());
            }
            keep
        });
        self.momentum_dropped
            .borrow_mut()
            .retain(|(on, _)| *on != surface);
        orphans
    }

    /// Record that `source`'s momentum now belongs to nobody.
    pub(super) fn drop_momentum_of(&self, surface: InputSurface, pointer: PointerSource) {
        let key = (surface, SignalSource::from(pointer));
        let mut dropped = self.momentum_dropped.borrow_mut();
        dropped.retain(|held| *held != key);
        if dropped.len() >= MAX_SIMULTANEOUS_POINTERS {
            dropped.remove(0);
        }
        dropped.push(key);
    }

    /// Whether `event` is a momentum packet of a pan a recognizer took. Any
    /// other packet of the source, or the end of the momentum, ends the drop.
    pub(super) fn drops_momentum(&self, surface: InputSurface, event: &ScrollEvent) -> bool {
        let key = (surface, SignalSource::from(event.pointer));
        let mut dropped = self.momentum_dropped.borrow_mut();
        match event.phase {
            Some(ScrollPhase::MomentumBegan | ScrollPhase::MomentumChanged) => {
                dropped.contains(&key)
            }
            phase => {
                let held = dropped.len();
                dropped.retain(|held| *held != key);
                phase == Some(ScrollPhase::MomentumEnded) && dropped.len() != held
            }
        }
    }

    /// Release every latch, returning any open scroll-fed contacts so their
    /// proxy targets are unregistered from the interaction lane.
    #[must_use]
    pub(super) fn drain(&self) -> Vec<ScrollContact> {
        let latches = self.latches.take();
        self.momentum_dropped.take();
        latches
            .into_values()
            .filter_map(|sequence| sequence.contact.take())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use flui_platform::input::pointer::{PointerId, PointerKind};

    use super::*;

    fn source(id: u64) -> PointerSource {
        PointerSource::new(
            PointerId::try_from(id).expect("pointer"),
            PointerKind::Mouse,
        )
    }

    #[test]
    fn momentum_drops_are_bounded_and_keep_the_newest() {
        let sequences = ScrollSequences::default();
        for id in 1..=(MAX_SIMULTANEOUS_POINTERS as u64 * 2) {
            sequences.drop_momentum_of(InputSurface::Window, source(id));
        }
        assert_eq!(
            sequences.momentum_dropped.borrow().len(),
            MAX_SIMULTANEOUS_POINTERS
        );
        let newest = source(MAX_SIMULTANEOUS_POINTERS as u64 * 2);
        assert!(
            sequences
                .momentum_dropped
                .borrow()
                .contains(&(InputSurface::Window, SignalSource::from(newest)))
        );
    }
}
