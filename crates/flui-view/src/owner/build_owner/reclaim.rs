//! What the build owner gives back when the system asks for memory
//! (ADR-0237 decision 9).
//!
//! The dirty queue and its reasons keep the room their largest burst of marks
//! grew: a provider with thousands of dependents, or a reconcile that mounts
//! as many children. A subtree built for the first time adds nothing to them.
//! The reactive graph's ledger of reads keeps the room of the largest page. Under
//! memory pressure that room is the easy memory, and the next burst grows it
//! back.

use flui_foundation::memory::MemoryPressureLevel;

use super::BuildOwner;

impl BuildOwner {
    /// Gives back memory for `level`: the room the dirty queue and its
    /// reasons grew beyond the elements queued now, and the reactive graph's
    /// ledger beyond the reads it holds, at every level, since a later burst
    /// rebuilds both. Queued elements stay queued, so the next build does what
    /// it would have done.
    pub fn reclaim(&mut self, _level: MemoryPressureLevel) {
        self.dirty_elements.release_room();
        self.dirty_reasons.shrink_to_fit();
        self.pending_dependency_changes.shrink();
        if let Some(queues) = self.build_scope_queues.as_mut() {
            queues.scope_memo.release_room();
        }
        self.reactive.release_room();
        self.child_views_scratch = Vec::new();
    }

    /// The bytes the dirty queue and its reasons hold, used or not: the
    /// reasons' entries and the index of their slots.
    #[must_use]
    pub fn dirty_queue_room_bytes(&self) -> usize {
        self.dirty_elements.room_bytes() + self.dirty_reasons.room_bytes()
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::ElementId;
    use flui_foundation::memory::MemoryPressureLevel;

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
            let graph = owner.reactive.clone();
            let source = graph
                .publishing_source(provider)
                .expect("an open graph mints a source");
            for raw in (4..=1_003).chain([2, 3]) {
                let reader = ElementId::new(raw);
                let half = graph.build_half(reader);
                graph.look_up(reader, Some(source), FieldSet::ALL);
                half.end(true);
            }
            let page = graph.ledger_room_bytes();
            for raw in 4..=1_003 {
                graph.release_element(ElementId::new(raw));
            }
            owner.reclaim(level);
            let kept = graph.ledger_room_bytes();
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
        // The heap and the reasons shrink to the 10 entries they hold, which a scan finds
        // without an index.
        let entry =
            std::mem::size_of::<std::cmp::Reverse<crate::owner::dirty_queue::DirtyElement>>();
        let reason = std::mem::size_of::<(ElementId, flui_foundation::RebuildReasons)>();
        assert_eq!(owner.dirty_queue_room_bytes(), 10 * entry + 10 * reason);
        assert_eq!(owner.dirty_count(), 10);
        assert_eq!(owner.dirty_reasons.len(), 10);
        for raw in 1..=10 {
            assert!(owner.dirty_reasons.contains(ElementId::new(raw)));
        }
    }

    #[test]
    fn pending_dependency_changes_give_back_their_room_on_reclaim() {
        let mut owner = BuildOwner::new();
        for raw in 1..=100 {
            owner.pending_dependency_changes.insert(ElementId::new(raw));
        }
        owner.pending_dependency_changes.clear();
        assert!(owner.pending_dependency_changes.capacity() > 0);
        owner.reclaim(MemoryPressureLevel::Moderate);
        assert_eq!(owner.pending_dependency_changes.capacity(), 0);
    }
}
