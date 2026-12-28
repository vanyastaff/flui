//! What the build owner gives back when the system asks for memory
//! (ADR-0237 decision 9).
//!
//! The dirty queue and its reasons keep the room their largest burst of marks
//! grew: a provider with thousands of dependents, or a reconcile that mounts
//! as many children. A subtree built for the first time adds nothing to them.
//! The ledger of inherited reads keeps the room of the largest page. Under
//! memory pressure that room is the easy memory, and the next burst grows it
//! back.

use flui_foundation::memory::MemoryPressureLevel;
use flui_foundation::{ElementId, RebuildReasons};

use super::BuildOwner;

impl BuildOwner {
    /// Gives back memory for `level`: the room the dirty queue and its
    /// reasons grew beyond the elements queued now, and the ledger of
    /// inherited reads and the reactive graph's ledger beyond the reads they
    /// hold, at every level, since a
    /// later burst rebuilds both. Queued elements stay queued, so the next
    /// build does what it would have done.
    pub fn reclaim(&mut self, _level: MemoryPressureLevel) {
        self.dirty_elements.release_room();
        self.dirty_reasons.shrink_to_fit();
        self.inherited_dependencies.release_room();
        self.reactive.release_room();
    }

    /// The bytes the dirty queue and its reasons hold, used or not. The
    /// reasons' table is counted by its entries; its control bytes are left
    /// out.
    #[must_use]
    pub fn dirty_queue_room_bytes(&self) -> usize {
        self.dirty_elements.room_bytes()
            + self.dirty_reasons.capacity() * std::mem::size_of::<(ElementId, RebuildReasons)>()
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::ElementId;
    use flui_foundation::memory::MemoryPressureLevel;

    use crate::context::DependentRecord;
    use crate::owner::{BuildOwner, RebuildReason};
    use crate::view::FieldSet;

    /// An owner whose queue held 1 000 elements and still holds `pending`.
    fn grown_owner(pending: usize) -> BuildOwner {
        let mut owner = BuildOwner::new();
        for raw in 1..=1_000 {
            owner.schedule_build_for(ElementId::new(raw), raw % 7, RebuildReason::StateChange);
        }
        // What a build pass leaves: the drained queue keeps its room.
        owner.dirty_elements.drain_entries().for_each(drop);
        owner.dirty_reasons.clear();
        for raw in 1..=pending {
            owner.schedule_build_for(ElementId::new(raw), 0, RebuildReason::StateChange);
        }
        owner
    }

    #[test]
    fn a_drained_queue_gives_back_its_room_at_every_level() {
        for level in [MemoryPressureLevel::Moderate, MemoryPressureLevel::Critical] {
            let mut owner = grown_owner(0);
            assert!(owner.dirty_queue_room_bytes() > 0);
            owner.reclaim(level);
            assert_eq!(owner.dirty_queue_room_bytes(), 0, "{level:?}");
            assert_eq!(owner.dirty_count(), 0);
        }
    }

    /// A page of 1 000 readers left and the shell above it still reads: the ledger keeps the
    /// shell's reads and gives back the page's.
    #[test]
    fn the_ledger_of_reads_gives_back_the_page_that_left() {
        let provider = ElementId::new(1);
        let shell = [ElementId::new(2), ElementId::new(3)];
        for level in [MemoryPressureLevel::Moderate, MemoryPressureLevel::Critical] {
            let mut owner = BuildOwner::new();
            for raw in (4..=1_003).chain([2, 3]) {
                owner.inherited_dependencies.record(&DependentRecord {
                    provider: Some(provider),
                    dependent: ElementId::new(raw),
                    depth: 1,
                    mask: FieldSet::ALL,
                    lifecycle: false,
                });
            }
            let page = owner.inherited_dependencies.room_bytes();
            for raw in 4..=1_003 {
                owner.inherited_dependencies.unmount(ElementId::new(raw));
            }
            owner.reclaim(level);
            let kept = owner.inherited_dependencies.room_bytes();
            assert!(kept * 100 < page, "{level:?}: {kept} of {page} bytes");
            assert_eq!(owner.inherited_dependents(provider), shell, "{level:?}");
        }
    }

    #[test]
    fn queued_elements_stay_queued_and_keep_their_reasons() {
        let mut owner = grown_owner(10);
        let grown = owner.dirty_queue_room_bytes();
        owner.reclaim(MemoryPressureLevel::Critical);
        assert!(owner.dirty_queue_room_bytes() < grown);
        // The heap shrinks to the 10 entries it holds; the reasons' table
        // keeps the buckets its 10 entries need.
        let entry =
            std::mem::size_of::<std::cmp::Reverse<crate::owner::dirty_queue::DirtyElement>>();
        let reason = std::mem::size_of::<(ElementId, flui_foundation::RebuildReasons)>();
        assert_eq!(
            owner.dirty_queue_room_bytes(),
            10 * entry + owner.dirty_reasons.capacity() * reason
        );
        assert_eq!(owner.dirty_count(), 10);
        assert_eq!(owner.dirty_reasons.len(), 10);
        for raw in 1..=10 {
            assert!(owner.dirty_reasons.contains_key(&ElementId::new(raw)));
        }
    }
}
