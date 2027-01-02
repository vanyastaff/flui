//! Frame-coalesced moves: one queued packet per pointer and surface.

use flui_foundation::ShortSort as _;
use rustc_hash::FxHashMap;
use std::cell::{Cell, RefCell};
use std::collections::hash_map::Entry;

use smallvec::SmallVec;

use super::pointer_sequences::PointerSequence;
use crate::{
    events::PointerEvent,
    ids::{InputSurface, PointerId},
    pointer::HitTestResult,
};

/// A contact move queues under the surface that admitted the contact; a hover
/// move under the surface that reported it.
pub(super) type MoveKey = (InputSurface, PointerId);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PendingMoveGeneration(u64);

/// One frame-coalesced move and the only routing state needed to deliver it.
///
/// Contact moves reuse the generation-checked route cached at pointer-down.
/// Hover moves have no contact sequence, so they retain the fresh hit-test
/// result produced for that move and are dispatched ephemerally at frame flush.
pub(super) enum PendingMove {
    Contact {
        event: PointerEvent,
        sequence: PointerSequence,
    },
    Hover {
        event: PointerEvent,
        hit_test: HitTestResult,
    },
}

/// Exact slot for a direct/coalesced move in the canonical pending map.
///
/// `pending: Some` is queued; a flush takes the payload and leaves
/// `pending: None` as its in-flight marker before invoking any user callback.
/// Re-entrant input replaces or removes that marker, making the detached
/// payload stale without a second epoch map.
pub(super) struct PendingMoveState {
    generation: PendingMoveGeneration,
    pub(super) pending: Option<PendingMove>,
}

impl PendingMoveState {
    pub(super) const fn queued(generation: PendingMoveGeneration, pending: PendingMove) -> Self {
        Self {
            generation,
            pending: Some(pending),
        }
    }

    const fn is_queued(&self) -> bool {
        self.pending.is_some()
    }

    fn is_in_flight(&self, expected: PendingMoveGeneration) -> bool {
        self.generation == expected && self.pending.is_none()
    }
}

/// A queued move taken out for delivery, leaving its in-flight marker behind.
pub(super) struct FrozenMove {
    pub(super) key: MoveKey,
    pub(super) generation: PendingMoveGeneration,
    pub(super) pending: PendingMove,
}

/// Result of committing a frame-coalesced move into [`MoveCoalescer`].
///
/// Any displaced or prior payload is returned so the caller drops or dispatches
/// it after releasing the map borrow.
pub(super) enum CoalesceOutcome {
    /// Folded into the existing queued move for the same key; the old shell
    /// holds no live history and only needs to be dropped outside the borrow.
    Coalesced(PendingMove),
    /// Inserted into a vacant slot or replaced a non-matching / in-flight slot.
    Replaced(Option<PendingMoveState>),
    /// Metadata differed from the queued move for the same key; the newer move
    /// is now committed and `prior` must be dispatched immediately.
    Mismatch { prior: PendingMoveState },
}

#[derive(Default)]
pub(super) struct MoveCoalescer {
    /// Only the latest move per pointer and surface is kept.
    pending: RefCell<FxHashMap<MoveKey, PendingMoveState>>,
    /// Number of entries in `pending` whose `pending` payload is `Some`.
    /// Maintained on every mutation so `has_queued` and `queued_count` are O(1)
    /// without borrowing the map.
    queued_count: Cell<usize>,
    /// Monotonic identity for direct/coalesced move slots. Unlike a pointer
    /// sequence, hover has no Down transaction, so it needs its own identity
    /// while moving through `Queued -> InFlight`.
    next_generation: Cell<u64>,
}

impl MoveCoalescer {
    pub(super) fn len(&self) -> usize {
        self.pending.borrow().len()
    }

    pub(super) fn has_queued(&self) -> bool {
        self.queued_count.get() != 0
    }

    pub(super) fn queued_count(&self) -> usize {
        self.queued_count.get()
    }

    pub(super) fn contains_pointer(&self, pointer: PointerId) -> bool {
        self.pending
            .borrow()
            .keys()
            .any(|(_, queued)| *queued == pointer)
    }

    /// Whether a flush round has taken this slot's payload and not yet retired it.
    pub(super) fn has_in_flight(&self, key: MoveKey) -> bool {
        self.pending
            .borrow()
            .get(&key)
            .is_some_and(|state| state.pending.is_none())
    }

    pub(super) fn allocate_generation(&self) -> PendingMoveGeneration {
        let generation = self
            .next_generation
            .get()
            .checked_add(1)
            .unwrap_or_else(|| panic!("BUG: pending move generation exhausted"));
        self.next_generation.set(generation);
        PendingMoveGeneration(generation)
    }

    /// Coalesce `pending` into the existing queued slot for `key` in-place
    /// when both carry compatible moves, or commit `pending` in a single map
    /// lookup. Displaced values are returned for drop/dispatch outside the
    /// borrow.
    pub(super) fn coalesce_or_replace(
        &self,
        key: MoveKey,
        generation: PendingMoveGeneration,
        mut pending: PendingMove,
    ) -> CoalesceOutcome {
        let mut moves = self.pending.borrow_mut();
        match moves.entry(key) {
            Entry::Vacant(slot) => {
                slot.insert(PendingMoveState::queued(generation, pending));
                self.queued_count.set(self.queued_count.get() + 1);
                CoalesceOutcome::Replaced(None)
            }
            Entry::Occupied(mut slot) => {
                let state = slot.get_mut();
                let coalesced = match (&mut state.pending, &mut pending) {
                    (
                        Some(PendingMove::Contact {
                            event: PointerEvent::Move(older),
                            sequence: old_seq,
                        }),
                        PendingMove::Contact {
                            event: PointerEvent::Move(newer),
                            sequence: new_seq,
                        },
                    ) if old_seq == new_seq => Some(newer.try_coalesce_from(older)),
                    (
                        Some(PendingMove::Hover {
                            event: PointerEvent::Move(older),
                            ..
                        }),
                        PendingMove::Hover {
                            event: PointerEvent::Move(newer),
                            ..
                        },
                    ) => Some(newer.try_coalesce_from(older)),
                    _ => None,
                };
                match coalesced {
                    Some(Ok(())) => {
                        state.generation = generation;
                        let old = state
                            .pending
                            .replace(pending)
                            .expect("BUG: coalesced slot had a queued payload");
                        CoalesceOutcome::Coalesced(old)
                    }
                    Some(Err(_)) => {
                        let prior =
                            std::mem::replace(state, PendingMoveState::queued(generation, pending));
                        CoalesceOutcome::Mismatch { prior }
                    }
                    None => {
                        let was_queued = state.is_queued();
                        let previous =
                            std::mem::replace(state, PendingMoveState::queued(generation, pending));
                        if !was_queued {
                            self.queued_count.set(self.queued_count.get() + 1);
                        }
                        CoalesceOutcome::Replaced(Some(previous))
                    }
                }
            }
        }
    }

    pub(super) fn remove(&self, key: MoveKey) -> Option<PendingMoveState> {
        let removed = self.pending.borrow_mut().remove(&key);
        if removed.as_ref().is_some_and(PendingMoveState::is_queued) {
            self.queued_count.set(self.queued_count.get() - 1);
        }
        removed
    }

    /// Remove every slot of `pointer`, on every surface.
    pub(super) fn remove_pointer(&self, pointer: PointerId) -> SmallVec<[PendingMoveState; 1]> {
        let mut removed: SmallVec<[(MoveKey, PendingMoveState); 1]> = self
            .pending
            .borrow_mut()
            .extract_if(|(_, queued), _| *queued == pointer)
            .collect();
        let removed_queued = removed
            .iter()
            .filter(|(_, state)| state.is_queued())
            .count();
        if removed_queued != 0 {
            self.queued_count
                .set(self.queued_count.get() - removed_queued);
        }
        removed.sort_short_by_key(|(key, _)| *key);
        removed.into_iter().map(|(_, state)| state).collect()
    }

    /// Remove the queued hover moves `leaving` selects, in key order: their
    /// pointer left before the frame that would deliver them. Contact moves
    /// and in-flight markers stay.
    pub(super) fn remove_queued_hovers(
        &self,
        leaving: impl Fn(MoveKey, &PointerEvent) -> bool,
    ) -> SmallVec<[HitTestResult; 1]> {
        let mut removed: SmallVec<[(MoveKey, PendingMoveState); 1]> = self
            .pending
            .borrow_mut()
            .extract_if(|key, state| {
                matches!(&state.pending, Some(PendingMove::Hover { event, .. }) if leaving(*key, event))
            })
            .collect();
        if !removed.is_empty() {
            self.queued_count
                .set(self.queued_count.get() - removed.len());
        }
        removed.sort_short_by_key(|(key, _)| *key);
        removed
            .into_iter()
            .filter_map(|(_, state)| match state.pending {
                Some(PendingMove::Hover { hit_test, .. }) => Some(hit_test),
                _ => None,
            })
            .collect()
    }

    /// Freeze the complete queued batch in key order before any user callback
    /// runs. Re-entrant moves replace their exact marker and therefore always
    /// belong to the next frame.
    pub(super) fn freeze(&self) -> SmallVec<[FrozenMove; 4]> {
        if self.queued_count.get() == 0 {
            return SmallVec::new();
        }
        let mut moves = self.pending.borrow_mut();
        let mut keys: SmallVec<[MoveKey; 4]> = moves
            .iter()
            .filter_map(|(&key, state)| state.is_queued().then_some(key))
            .collect();
        keys.sort_short();
        let frozen: SmallVec<[FrozenMove; 4]> = keys
            .into_iter()
            .filter_map(|key| {
                let entry = moves
                    .get_mut(&key)
                    .expect("BUG: snapshotted pending move remains present");
                let generation = entry.generation;
                entry.pending.take().map(|pending| FrozenMove {
                    key,
                    generation,
                    pending,
                })
            })
            .collect();
        self.queued_count.set(0);
        frozen
    }

    pub(super) fn is_in_flight(&self, key: MoveKey, generation: PendingMoveGeneration) -> bool {
        self.pending
            .borrow()
            .get(&key)
            .is_some_and(|state| state.is_in_flight(generation))
    }

    /// Retire a delivered slot unless reentrant input replaced it.
    pub(super) fn remove_if_in_flight(
        &self,
        key: MoveKey,
        generation: PendingMoveGeneration,
    ) -> Option<PendingMoveState> {
        let mut moves = self.pending.borrow_mut();
        if moves
            .get(&key)
            .is_some_and(|state| state.is_in_flight(generation))
        {
            moves.remove(&key)
        } else {
            None
        }
    }

    /// Yield every slot in key order; the map is empty before the caller
    /// retires any payload.
    pub(super) fn drain(&self) -> Vec<(MoveKey, PendingMoveState)> {
        let mut moves: Vec<_> = self.pending.take().into_iter().collect();
        self.queued_count.set(0);
        moves.sort_short_by_key(|(key, _)| *key);
        moves
    }
}
