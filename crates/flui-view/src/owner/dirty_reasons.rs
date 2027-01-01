//! Why each queued element is owed a build: one entry an element, reached by its slot.
//!
//! The absorb and the pop consult this for every woken reader, so an entry is found without
//! hashing: up to [`LINEAR_LIMIT`] entries by a scan, more through a [`SlotIndex`], which compares
//! the whole key at the slot (ADR-0549 §1). The index has a position for every slot up to the
//! highest one queued, so a click that queues a few elements of a large tree makes none.
//!
//! A slot holds one entry: an element that takes the slot of one that left while queued replaces
//! that one's entry, and the queue's entry of the element that left then finds no reasons, which
//! the pop reads as an element that is gone.

use flui_foundation::{ElementId, RebuildReasons, SlotIndex};

/// The most entries a scan looks through before the index is made.
const LINEAR_LIMIT: usize = 32;

/// The reasons of the elements the build owner has queued.
#[derive(Debug, Default)]
pub(crate) struct DirtyReasons {
    entries: Vec<(ElementId, RebuildReasons)>,
    /// Holds no room until the entries first pass [`LINEAR_LIMIT`]; from then until memory
    /// pressure it lists every entry.
    index: SlotIndex<ElementId>,
}

impl DirtyReasons {
    fn key_of(entry: &(ElementId, RebuildReasons)) -> ElementId {
        entry.0
    }

    /// Whether the index lists the entries. Without it they are scanned.
    #[inline]
    fn is_indexed(&self) -> bool {
        self.index.capacity() > 0
    }

    /// Where the entry of `id` is.
    #[inline]
    fn position(&self, id: ElementId) -> Option<usize> {
        if self.is_indexed() {
            self.index.find(&self.entries, id, Self::key_of)
        } else {
            self.entries.iter().position(|entry| entry.0 == id)
        }
    }

    /// Where the entry of the slot of `id` is, whatever its generation.
    #[inline]
    fn occupant(&self, id: ElementId) -> Option<usize> {
        if self.is_indexed() {
            self.index.occupant(&self.entries, id, Self::key_of)
        } else {
            self.entries
                .iter()
                .position(|entry| entry.0.index() == id.index())
        }
    }

    /// The reasons `id` is queued for.
    #[inline]
    pub(crate) fn get(&self, id: ElementId) -> Option<RebuildReasons> {
        self.position(id).map(|position| self.entries[position].1)
    }

    /// The reasons `id` is queued for, to add to.
    #[inline]
    pub(crate) fn get_mut(&mut self, id: ElementId) -> Option<&mut RebuildReasons> {
        self.position(id)
            .map(|position| &mut self.entries[position].1)
    }

    /// Whether `id` is queued.
    #[inline]
    pub(crate) fn contains(&self, id: ElementId) -> bool {
        self.position(id).is_some()
    }

    /// Adds `reasons` to the entry of `id`. Returns whether the entry is new: the caller then
    /// queues the element. An id older than the element that holds its slot now takes no entry
    /// and is not queued (as [`Self::insert`]).
    #[inline]
    pub(crate) fn add(&mut self, id: ElementId, reasons: RebuildReasons) -> bool {
        if let Some(existing) = self.get_mut(id) {
            existing.merge(reasons);
            return false;
        }
        self.insert(id, reasons)
    }

    /// Gives `id`, which is not queued, the entry `reasons`, and returns whether it did. The
    /// entry of an element that held the same slot under an older generation, which has left, is
    /// replaced. An id older than the slot's entry is of an element that has left: it takes none,
    /// and the entry of the element that holds the slot now stays.
    #[inline]
    pub(crate) fn insert(&mut self, id: ElementId, reasons: RebuildReasons) -> bool {
        if let Some(position) = self.occupant(id) {
            let existing = self.entries[position].0;
            if existing.seal() != id.seal() || existing.name().count() > id.name().count() {
                return false;
            }
            self.entries[position] = (id, reasons);
            return true;
        }
        if self.is_indexed() {
            self.index.insert(id, self.entries.len());
            self.entries.push((id, reasons));
        } else {
            self.entries.push((id, reasons));
            if self.entries.len() > LINEAR_LIMIT {
                self.index.reindex(self.entries.iter().map(|(id, _)| *id));
            }
        }
        true
    }

    /// Takes the entry of `id` out.
    #[inline]
    pub(crate) fn remove(&mut self, id: ElementId) -> Option<RebuildReasons> {
        let (_, reasons) = if self.is_indexed() {
            self.index
                .swap_remove(&mut self.entries, id, Self::key_of)?
        } else {
            let position = self.position(id)?;
            self.entries.swap_remove(position)
        };
        Some(reasons)
    }

    /// How many elements are queued.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    /// Forgets every entry, in the time of the entries held.
    #[cfg(test)]
    pub(crate) fn clear(&mut self) {
        self.index
            .remove_all(self.entries.iter().map(|(id, _)| *id));
        self.entries.clear();
    }

    /// Gives back the room beyond the entries held (memory pressure), and the whole index where
    /// a scan serves them.
    pub(crate) fn shrink_to_fit(&mut self) {
        self.entries.shrink_to_fit();
        if self.entries.len() <= LINEAR_LIMIT {
            self.index = SlotIndex::default();
        } else {
            self.index.shrink();
        }
    }

    /// The bytes the entries and the index hold, used or not.
    pub(crate) fn room_bytes(&self) -> usize {
        self.entries.capacity() * size_of::<(ElementId, RebuildReasons)>()
            + self.index.capacity() * size_of::<u32>()
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::RebuildReason;

    use super::*;

    fn reasons(reason: RebuildReason) -> RebuildReasons {
        RebuildReasons::from_reason(reason)
    }

    #[test]
    fn an_element_is_found_by_its_whole_key_and_not_by_its_slot_alone() {
        let mut table = DirtyReasons::default();
        let first = ElementId::new(3);
        assert!(table.add(first, reasons(RebuildReason::StateChange)));
        assert!(!table.add(first, reasons(RebuildReason::SignalChange)));
        let both = table.get(first).expect("queued");
        assert!(
            both.contains(RebuildReason::StateChange) && both.contains(RebuildReason::SignalChange)
        );

        // The slot of `first`, under another count.
        let next = ElementId::fixture(
            first.index(),
            first.name().count().next().expect("a second count"),
        );
        assert_eq!(table.get(next), None);
        assert!(table.add(next, reasons(RebuildReason::ParentUpdate)));
        assert_eq!(
            table.get(first),
            None,
            "the slot's entry went to the element that took it"
        );
        assert_eq!(table.len(), 1);
        assert_eq!(
            table.remove(next),
            Some(reasons(RebuildReason::ParentUpdate))
        );
        assert!(!table.contains(next));
    }

    /// An id older than the element that holds its slot is of an element that has left: it takes
    /// no entry, and the entry of the element queued at that slot stays.
    #[test]
    fn an_id_older_than_the_queued_occupant_of_its_slot_leaves_its_entry() {
        let mut table = DirtyReasons::default();
        let left = ElementId::new(5);
        let now = ElementId::fixture(
            left.index(),
            left.name().count().next().expect("a second count"),
        );
        assert!(table.add(now, reasons(RebuildReason::StateChange)));
        assert!(!table.add(left, reasons(RebuildReason::ParentUpdate)));
        assert!(!table.insert(left, reasons(RebuildReason::ParentUpdate)));
        assert_eq!(table.get(now), Some(reasons(RebuildReason::StateChange)));
        assert_eq!(table.get(left), None);
        assert_eq!(table.len(), 1);
    }

    /// Every operation answers alike on both sides of the limit, and on the way back.
    #[test]
    fn a_few_elements_of_a_large_tree_are_queued_without_an_index() {
        const HIGH: usize = 1_000_000;
        let of = |offset: usize| ElementId::new(HIGH + offset);
        let mut table = DirtyReasons::default();
        for offset in 0..LINEAR_LIMIT {
            assert!(table.insert(of(offset), reasons(RebuildReason::StateChange)));
        }
        assert!(
            table.room_bytes() < 4 * LINEAR_LIMIT * size_of::<(ElementId, RebuildReasons)>(),
            "no room for the slots below"
        );

        assert!(table.insert(of(LINEAR_LIMIT), reasons(RebuildReason::StateChange)));
        assert!(
            table.room_bytes() > HIGH,
            "past the limit the slots are listed"
        );
        assert!(table.remove(of(3)).is_some());
        assert!(!table.add(of(4), reasons(RebuildReason::SignalChange)));
        for offset in 0..=LINEAR_LIMIT {
            assert_eq!(table.contains(of(offset)), offset != 3, "{offset}");
        }

        table.shrink_to_fit();
        assert!(table.room_bytes() < HIGH, "a scan serves what is left");
        assert!(table.remove(of(4)).is_some());
        for offset in 0..=LINEAR_LIMIT {
            assert_eq!(
                table.contains(of(offset)),
                ![3, 4].contains(&offset),
                "{offset}"
            );
        }
    }

    #[test]
    fn a_removal_keeps_every_other_entry_findable() {
        let mut table = DirtyReasons::default();
        let ids: Vec<_> = (1..=8).map(ElementId::new).collect();
        for &id in &ids {
            assert!(table.insert(id, reasons(RebuildReason::StateChange)));
        }
        for &id in &[ids[0], ids[7], ids[3]] {
            assert!(table.remove(id).is_some());
        }
        for (at, &id) in ids.iter().enumerate() {
            assert_eq!(table.contains(id), ![0, 7, 3].contains(&at), "{id:?}");
        }
        table.clear();
        assert!(ids.iter().all(|&id| !table.contains(id)));
        table.shrink_to_fit();
        assert_eq!(table.room_bytes(), 0);
    }
}
