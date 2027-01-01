//! Side tables addressed by a generational key's slot: membership and
//! position without hashing, cleared in the time of what they hold.
//!
//! A per-frame set over tree nodes (the dirty queues, the elements built this
//! frame) is filled from a handful of nodes and cleared every frame. A hash
//! table is the wrong shape for that: its `clear` walks every bucket it ever
//! grew, so after a mount that dirtied the whole tree, each later frame pays
//! for the whole tree again. These types index a dense `Vec` by the key's
//! slot instead, and their `clear` touches only the entries they hold, so a
//! frame that marks four nodes costs four nodes on a tree of any size.
//!
//! The slot is only the address: every lookup compares the full key, slot
//! and generation, so a stale key whose slot was reused is not a member
//! (ADR-0313). The table grows to the highest slot it has seen and keeps
//! that capacity, one `u32` per slot.

use std::marker::PhantomData;

use crate::id::{GenDomain, GenId};

/// A generational key whose slot index can address a dense side table.
///
/// The slot alone is not an identity: a side table keyed by it stores the
/// full key beside the slot and compares it on every lookup.
pub trait SlotKey: Copy + Eq {
    /// The 0-based slot this key's arena stores it in.
    fn slot(self) -> usize;
}

impl<T: GenDomain> SlotKey for GenId<T> {
    #[inline]
    fn slot(self) -> usize {
        self.index() as usize
    }
}

/// Where each key sits in an ordered list its owner keeps: slot → position.
///
/// The owner holds the entries (and so the full keys); this index holds only
/// positions and is consulted through [`Self::find`], which confirms the
/// entry at the stored position carries the asked key. Every reorder or
/// removal in the owner's list is followed by [`Self::reindex`].
#[derive(Debug)]
pub struct SlotIndex<K> {
    /// `position + 1` per slot; 0 is "not listed".
    positions: Vec<u32>,
    _key: PhantomData<fn() -> K>,
}

impl<K> Default for SlotIndex<K> {
    fn default() -> Self {
        Self {
            positions: Vec::new(),
            _key: PhantomData,
        }
    }
}

impl<K: SlotKey> SlotIndex<K> {
    /// The position of `key` in `entries`, or `None` when it is not listed.
    ///
    /// `key_of` reads an entry's key; the entry at the stored position must
    /// carry `key` itself, so a key of the same slot and an older or newer
    /// generation is not found.
    #[inline]
    pub fn find<E>(&self, entries: &[E], key: K, key_of: impl Fn(&E) -> K) -> Option<usize> {
        self.occupant(entries, key, &key_of)
            .filter(|&position| key_of(&entries[position]) == key)
    }

    /// The position of the entry that holds `key`'s slot, whatever its
    /// generation, or `None` when the slot holds none.
    ///
    /// A list holds at most one key per slot. An owner that adds `key` and
    /// finds an occupant of another generation replaces it: the arena reused
    /// the slot, so the occupant's node is gone and its entry is stale.
    #[inline]
    pub fn occupant<E>(&self, entries: &[E], key: K, key_of: impl Fn(&E) -> K) -> Option<usize> {
        let stored = *self.positions.get(key.slot())?;
        let position = usize::try_from(stored).ok()?.checked_sub(1)?;
        entries
            .get(position)
            .filter(|entry| key_of(entry).slot() == key.slot())
            .map(|_| position)
    }

    /// Records that `key` sits at `position`, replacing whatever its slot
    /// recorded.
    ///
    /// # Panics
    ///
    /// Panics when `position` does not fit the index's `u32` positions: a
    /// list of more than `u32::MAX - 1` entries.
    #[inline]
    pub fn insert(&mut self, key: K, position: usize) {
        let slot = key.slot();
        if slot >= self.positions.len() {
            self.positions.resize(slot + 1, 0);
        }
        self.positions[slot] = position
            .checked_add(1)
            .and_then(|stored| u32::try_from(stored).ok())
            .expect("BUG: a slot-indexed list holds fewer than u32::MAX entries");
    }

    /// Forgets the position recorded for `key`'s slot.
    #[inline]
    pub fn remove(&mut self, key: K) {
        if let Some(stored) = self.positions.get_mut(key.slot()) {
            *stored = 0;
        }
    }

    /// Forgets every key in `keys`: the owner's list is about to be cleared.
    ///
    /// Costs the length of `keys`, not the index's capacity.
    #[inline]
    pub fn remove_all(&mut self, keys: impl IntoIterator<Item = K>) {
        for key in keys {
            self.remove(key);
        }
    }

    /// Records the position of every key in `keys`, in order: the owner's
    /// list was reordered. The caller first passes the keys it removed to
    /// [`Self::remove_all`].
    #[inline]
    pub fn reindex(&mut self, keys: impl IntoIterator<Item = K>) {
        for (position, key) in keys.into_iter().enumerate() {
            self.insert(key, position);
        }
    }

    /// Gives back the room past the highest slot still listed, and any spare
    /// capacity: the list it indexes shrank after a burst (memory pressure).
    /// Every key still listed stays findable; a later insert regrows it.
    pub fn shrink(&mut self) {
        let listed = self
            .positions
            .iter()
            .rposition(|&stored| stored != 0)
            .map_or(0, |slot| slot + 1);
        self.positions.truncate(listed);
        self.positions.shrink_to_fit();
    }

    /// The slots this index has room for without growing.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.positions.capacity()
    }

    /// Removes the entry that carries `key` and returns it, moving the last
    /// entry into its place and keeping this index in step; `None` when
    /// `key` is not listed. Costs O(1), and changes the list's order, which
    /// an owner that sorts before it reads, or keeps no order, allows.
    ///
    /// `key_of` is read before anything moves, so a `key_of` that panics
    /// leaves the list and the index as they were.
    pub fn swap_remove<E>(
        &mut self,
        entries: &mut Vec<E>,
        key: K,
        key_of: impl Fn(&E) -> K,
    ) -> Option<E> {
        let position = self.find(entries, key, &key_of)?;
        let moved = entries
            .last()
            .filter(|_| position + 1 < entries.len())
            .map(&key_of);
        self.remove(key);
        if let Some(moved) = moved {
            self.insert(moved, position);
        }
        Some(entries.swap_remove(position))
    }

    /// Keeps the entries of `entries` for which `keep` returns `true`, in
    /// order, and keeps this index in step.
    ///
    /// `keep`, `key_of` and an entry's `Drop` are the caller's code and may
    /// panic. Every step leaves each entry still in `entries` at the position
    /// this index records, and an entry leaves the list and the index
    /// together, so a panic that is caught leaves the surviving entries
    /// reordered and every one of them findable.
    pub fn retain<E>(
        &mut self,
        entries: &mut Vec<E>,
        key_of: impl Fn(&E) -> K,
        mut keep: impl FnMut(&E) -> bool,
    ) {
        let mut kept = 0;
        for read in 0..entries.len() {
            if !keep(&entries[read]) {
                continue;
            }
            if kept != read {
                // Both keys are read before anything moves, so a `key_of`
                // that panics leaves the list and the index as they were.
                let rejected = key_of(&entries[kept]);
                let retained = key_of(&entries[read]);
                entries.swap(kept, read);
                self.insert(rejected, read);
                self.insert(retained, kept);
            }
            kept += 1;
        }
        // One entry at a time from the end: an entry leaves the index and the
        // list together, so a panic in `key_of` or in an entry's `Drop`
        // leaves every entry still listed findable.
        while entries.len() > kept {
            let Some(last) = entries.last() else { break };
            self.remove(key_of(last));
            drop(entries.pop());
        }
    }

    /// Whether no dense slot table has been allocated yet.
    #[inline]
    pub(crate) fn is_unallocated(&self) -> bool {
        self.positions.is_empty()
    }
}

/// Maximum number of keys [`SlotSet`] scans linearly before allocating a dense
/// [`SlotIndex`]. Keeps sparse sets holding a handful of high-slot keys (for
/// example, a single newly mounted element in a large tree) from allocating a
/// `Vec<u32>` sized to the whole tree.
const SLOT_SET_LINEAR_LIMIT: usize = 32;

/// An insertion-ordered set of keys: O(1) insert and membership once indexed,
/// a linear scan with no dense slot table while it holds 32 keys or fewer,
/// and a `clear` that costs the keys it holds.
#[derive(Debug)]
pub struct SlotSet<K> {
    keys: Vec<K>,
    index: SlotIndex<K>,
}

impl<K> Default for SlotSet<K> {
    fn default() -> Self {
        Self {
            keys: Vec::new(),
            index: SlotIndex::default(),
        }
    }
}

impl<K: SlotKey> SlotSet<K> {
    /// An empty set.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds `key`; `true` when it was not a member.
    ///
    /// A member of the same slot and another generation is replaced: the
    /// arena reused the slot, so that key is stale.
    #[inline]
    pub fn insert(&mut self, key: K) -> bool {
        if self.index.is_unallocated() {
            let slot = key.slot();
            if let Some(existing) = self.keys.iter_mut().find(|k| k.slot() == slot) {
                if *existing == key {
                    return false;
                }
                *existing = key;
                return true;
            }
            self.keys.push(key);
            if self.keys.len() > SLOT_SET_LINEAR_LIMIT {
                self.index.reindex(self.keys.iter().copied());
            }
            return true;
        }
        match self.index.occupant(&self.keys, key, |k| *k) {
            Some(position) if self.keys[position] == key => false,
            Some(position) => {
                self.keys[position] = key;
                true
            }
            None => {
                self.index.insert(key, self.keys.len());
                self.keys.push(key);
                true
            }
        }
    }

    /// Whether `key` is a member.
    #[inline]
    #[must_use]
    pub fn contains(&self, key: K) -> bool {
        if self.index.is_unallocated() {
            return self.keys.contains(&key);
        }
        self.index.find(&self.keys, key, |k| *k).is_some()
    }

    /// Removes `key`; `true` when it was a member.
    pub fn remove(&mut self, key: K) -> bool {
        if self.index.is_unallocated() {
            let Some(position) = self.keys.iter().position(|&k| k == key) else {
                return false;
            };
            self.keys.swap_remove(position);
            return true;
        }
        self.index
            .swap_remove(&mut self.keys, key, |k| *k)
            .is_some()
    }

    /// The number of members.
    #[inline]
    #[must_use]
    pub fn len(&self) -> usize {
        self.keys.len()
    }

    /// Whether the set is empty.
    #[inline]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// The members, in insertion order (a `remove` moves the last member
    /// into the removed one's place).
    #[inline]
    #[must_use]
    pub fn as_slice(&self) -> &[K] {
        &self.keys
    }

    /// The members and the slots this set has room for without growing, added
    /// up: 0 once it holds no memory.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.keys.capacity() + self.index.capacity()
    }

    /// Removes every member, keeping capacity. Costs the members it held.
    #[inline]
    pub fn clear(&mut self) {
        if !self.index.is_unallocated() {
            self.index.remove_all(self.keys.iter().copied());
        }
        self.keys.clear();
    }

    /// Gives back the room past the members still in the set, and any spare
    /// capacity (memory pressure). When the remaining members fit within the
    /// linear scan limit, drops the dense slot index altogether and returns to
    /// linear mode until the set crosses that limit again.
    pub fn shrink(&mut self) {
        self.keys.shrink_to_fit();
        if self.keys.len() <= SLOT_SET_LINEAR_LIMIT {
            self.index = SlotIndex::default();
        } else {
            self.index.shrink();
        }
    }
}

impl<K: SlotKey> FromIterator<K> for SlotSet<K> {
    fn from_iter<I: IntoIterator<Item = K>>(keys: I) -> Self {
        let mut set = Self::new();
        for key in keys {
            set.insert(key);
        }
        set
    }
}

#[cfg(test)]
mod tests {
    use super::{SLOT_SET_LINEAR_LIMIT, SlotSet};
    use crate::id::ElementId;

    #[test]
    fn sparse_high_slot_inserts_stay_linear_until_threshold() {
        let mut set = SlotSet::<ElementId>::new();
        for offset in 0..SLOT_SET_LINEAR_LIMIT {
            let id = ElementId::new(100_000 + offset);
            assert!(set.insert(id));
            assert!(!set.insert(id));
            assert!(set.contains(id));
        }
        assert!(
            set.index.is_unallocated(),
            "a sparse set up to SLOT_SET_LINEAR_LIMIT must not allocate a dense slot table"
        );
        let promoted = ElementId::new(100_000 + SLOT_SET_LINEAR_LIMIT);
        assert!(set.insert(promoted));
        assert!(
            !set.index.is_unallocated(),
            "crossing SLOT_SET_LINEAR_LIMIT promotes to the dense slot index"
        );
        assert!(set.contains(promoted));
        assert!(set.remove(ElementId::new(100_000)));
        assert!(!set.contains(ElementId::new(100_000)));
        set.clear();
        assert!(set.is_empty());
    }
}
