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
    ids::{InputSurface, PointerId},
};

/// Arena entries are keyed by contact, and a contact belongs to the surface
/// that admitted its Down. A generation held after its contact ended outlives
/// that key, so the driver also maps the sequences of other surfaces'
/// contacts to their surface: the arena keeps only a generation's opening
/// sequence, and a window contact pays nothing for the surface.
pub(super) struct ArenaDriver {
    arena: GestureArena,
    /// Generations a close detached while a dispatch was in flight; their
    /// members are rejected when the binding drains.
    withdrawn: RefCell<Vec<DetachedArenaBatch>>,
    /// The surface of each sequence of a contact outside the window that may open or still
    /// holds a generation: the sequence dispatched last, and those of live
    /// generations. Each new sequence first drops the entries no generation
    /// holds, so the map is bounded by the arena.
    surfaces: RefCell<FxHashMap<InputSequenceId, InputSurface>>,
}

impl ArenaDriver {
    pub(super) fn new(arena: GestureArena) -> Self {
        Self {
            arena,
            withdrawn: RefCell::new(Vec::new()),
            surfaces: RefCell::new(FxHashMap::default()),
        }
    }

    pub(super) fn arena(&self) -> &GestureArena {
        &self.arena
    }

    /// Record the surface of a contact about to be dispatched, so the
    /// generations its sequence opens end with that surface. A window contact
    /// records nothing.
    pub(super) fn note_contact(&self, sequence: InputSequenceId, surface: InputSurface) {
        if surface == InputSurface::Window {
            return;
        }
        let mut surfaces = self.surfaces.borrow_mut();
        if surfaces.get(&sequence) == Some(&surface) {
            return;
        }
        surfaces.retain(|held, _| self.arena.holds_opened_by(*held));
        surfaces.insert(sequence, surface);
    }

    /// Detach every generation a contact of `surface` opened, held ones
    /// included, and forget the surface's sequences.
    pub(super) fn detach_surface(&self, surface: InputSurface) -> DetachedArenaBatch {
        let batch = {
            let surfaces = self.surfaces.borrow();
            self.arena
                .detach_opened_by(|sequence| surfaces.get(&sequence) == Some(&surface))
        };
        self.surfaces
            .borrow_mut()
            .retain(|_, opened_on| *opened_on != surface);
        batch
    }

    /// The number of sequences mapped to a surface.
    #[cfg(test)]
    pub(super) fn surface_sequences(&self) -> usize {
        self.surfaces.borrow().len()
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
        self.arena.detach_active(pointer)
    }

    /// Park a batch already detached by a terminal path whose dispatch closed
    /// mid-flight, so [`Self::drain`] retires it in the close's mode instead
    /// of settling it on a closed binding.
    pub(super) fn defer_withdrawn(&self, batch: DetachedArenaBatch) {
        self.withdrawn.borrow_mut().push(batch);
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
