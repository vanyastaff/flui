//! Generational node-slot bookkeeping for one scene lineage.

use flui_foundation::generation::GenSlots;

use super::super::id::{NodeKey, SceneNodeId};
use super::SceneError;

/// Where a slot's generation stands in the owner's ledger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SlotState {
    /// No live id: in the free list, or closed for good.
    Free,
    /// Issued by the open writer; the node exists once a `Publish` of the
    /// patch creates it.
    Minted,
    /// Held by the current version.
    Live,
}

/// Owner-side bookkeeping of node slots, for one lineage.
#[derive(Debug, Default)]
pub(super) struct Slots {
    pub(super) generations: GenSlots,
    pub(super) state: Vec<SlotState>,
    /// Released slots with a next generation, taken before a fresh one.
    pub(super) free: Vec<u32>,
    /// The slots the open writer minted.
    pub(super) minted: Vec<u32>,
}

impl Slots {
    pub(super) fn mint(&mut self) -> NodeKey {
        while let Some(slot) = self.free.pop() {
            // A slot whose generation space is spent closes and stays Free.
            if let Some(release) = self.generations.peek(slot) {
                self.generations.commit(release);
                return self.issue(slot);
            }
        }
        let slot = u32::try_from(self.generations.slot_count())
            .expect("BUG: a scene holds at most 2^32 node slots");
        self.generations.mint_fresh();
        self.state.push(SlotState::Free);
        self.issue(slot)
    }

    fn issue(&mut self, slot: u32) -> NodeKey {
        self.state[slot as usize] = SlotState::Minted;
        self.minted.push(slot);
        NodeKey::new(
            slot,
            self.generations
                .generation(slot)
                .expect("BUG: an issued slot is carried"),
        )
    }

    /// Whether `id`, already of this lineage, is the live generation of its
    /// slot, and in which state.
    pub(super) fn resolve(&self, id: SceneNodeId) -> Result<SlotState, SceneError> {
        let key = id.key();
        let live = self
            .generations
            .generation(key.slot())
            .ok_or(SceneError::UnknownNode(id))?;
        if key.generation() > live {
            return Err(SceneError::UnknownNode(id));
        }
        if key.generation() < live {
            return Err(SceneError::StaleNode(id));
        }
        match self.state[key.slot() as usize] {
            SlotState::Free => Err(SceneError::StaleNode(id)),
            state => Ok(state),
        }
    }

    /// Returns every slot the writer minted and no version holds: those ids
    /// are spent, and the slot's next id takes the next generation.
    pub(super) fn release_unused(&mut self) {
        for slot in self.minted.drain(..) {
            let state = &mut self.state[slot as usize];
            if *state == SlotState::Minted {
                *state = SlotState::Free;
                self.free.push(slot);
            }
        }
    }
}
