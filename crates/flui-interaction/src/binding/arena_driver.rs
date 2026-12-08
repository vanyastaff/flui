//! The binding-driven arena lifecycle: close on Down, sweep on Up, abandon on
//! Cancel, and a close that withdraws now and rejects members later.

use std::cell::RefCell;

use flui_foundation::InputSequenceId;
use rustc_hash::FxHashMap;

use crate::{
    close::CloseMode,
    events::PointerEvent,
    gesture::{
        ContestCancel,
        arena::{DetachedArenaBatch, GestureArena},
    },
    ids::{EmbeddedSurfaceId, InputSurface, PointerId},
};

/// Arena entries are keyed by contact, and a contact belongs to the surface
/// that admitted its Down. A generation held after its contact ended outlives
/// that key, so the driver also maps the sequences of embedded surfaces'
/// contacts to their surface: the arena keeps only a generation's opening
/// sequence, and a window contact pays nothing for the surface.
pub(super) struct ArenaDriver {
    arena: GestureArena,
    /// Generations a close detached while a dispatch was in flight; their
    /// members are rejected when the binding drains.
    withdrawn: RefCell<Vec<DetachedArenaBatch>>,
    /// The surface of each embedded contact's sequence that may open or still
    /// holds a generation: the sequence dispatched last, and those of live
    /// generations. Each new sequence first drops the entries no generation
    /// holds, so the map is bounded by the arena.
    embedded: RefCell<FxHashMap<InputSequenceId, EmbeddedSurfaceId>>,
}

impl ArenaDriver {
    pub(super) fn new(arena: GestureArena) -> Self {
        Self {
            arena,
            withdrawn: RefCell::new(Vec::new()),
            embedded: RefCell::new(FxHashMap::default()),
        }
    }

    pub(super) fn arena(&self) -> &GestureArena {
        &self.arena
    }

    /// Record the surface of a contact about to be dispatched, so the
    /// generations its sequence opens end with that surface. A window contact
    /// records nothing.
    pub(super) fn note_contact(&self, sequence: InputSequenceId, surface: InputSurface) {
        let InputSurface::Embedded(surface) = surface else {
            return;
        };
        let mut embedded = self.embedded.borrow_mut();
        if embedded.get(&sequence) == Some(&surface) {
            return;
        }
        embedded.retain(|held, _| self.arena.holds_opened_by(*held));
        embedded.insert(sequence, surface);
    }

    /// Detach every generation a contact of `surface` opened, held ones
    /// included, and forget the surface's sequences.
    pub(super) fn detach_surface(&self, surface: EmbeddedSurfaceId) -> DetachedArenaBatch {
        let batch = {
            let embedded = self.embedded.borrow();
            self.arena
                .detach_opened_by(|sequence| embedded.get(&sequence) == Some(&surface))
        };
        self.embedded
            .borrow_mut()
            .retain(|_, opened_on| *opened_on != surface);
        batch
    }

    /// The number of sequences mapped to an embedded surface.
    #[cfg(test)]
    pub(super) fn embedded_sequences(&self) -> usize {
        self.embedded.borrow().len()
    }

    /// Settle a terminal contact's detached generation: Up sweeps it, Cancel
    /// abandons it without granting a winner.
    pub(super) fn settle(&self, terminal: &PointerEvent, batch: DetachedArenaBatch) {
        match terminal {
            PointerEvent::Up(_) => self.arena.sweep_detached(batch),
            PointerEvent::Cancel(cancel) => {
                GestureArena::abandon_detached(batch, ContestCancel::Pointer(cancel.reason));
            }
            _ => unreachable!("BUG: a terminal sequence ends with Up or Cancel"),
        }
    }

    pub(super) fn detach(&self, pointer: PointerId) -> DetachedArenaBatch {
        self.arena.detach(pointer)
    }

    /// Revoke the owner's authority without running member code, so the rest
    /// of a dispatch in flight resolves nothing.
    pub(super) fn withdraw(&self) {
        let batches = self.arena.withdraw_owner();
        self.withdrawn.borrow_mut().extend(batches);
    }

    /// Reject the members of every withdrawn generation, or retain them under
    /// a preserving close.
    pub(super) fn drain(&self, mode: CloseMode) {
        let mut batches = self.withdrawn.take();
        batches.extend(self.arena.withdraw_owner());
        self.arena.retire_owner(batches, mode);
    }
}
