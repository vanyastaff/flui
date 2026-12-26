//! The table a lazy sliver's layout pass reads a child's slot from: [`KeySlots`], from the key
//! its host stamped on the child to the dense slot the child sits in.
//!
//! The pairs lie in one buffer, ascending by key, so a lookup is a binary search over a few
//! cache lines and the buffer keeps its capacity from pass to pass.

use std::ops::Range;

use flui_foundation::Variable;
use flui_rendering::context::SliverLayoutContext;
use flui_rendering::lazy::LazyKey;
use flui_rendering::parent_data::LazyParentData;

/// The slot of each attached child by its key, rebuilt from the children's parent data in every
/// pass.
#[derive(Debug, Clone)]
pub(super) struct KeySlots<K> {
    /// Ascending by key, one entry for a key.
    entries: Vec<(K, usize)>,
}

impl<K: LazyKey> KeySlots<K> {
    pub(super) const fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// Reads the key of every attached child of `ctx`, in `O(k log k)` for `k` children and in
    /// `O(k)` where they lie in key order, as a host leaves them.
    pub(super) fn rebuild<PD>(&mut self, ctx: &SliverLayoutContext<'_, Variable, PD>)
    where
        PD: LazyParentData<Key = K> + Default,
    {
        self.entries.clear();
        self.entries.reserve(ctx.child_count());
        self.entries
            .extend((0..ctx.child_count()).filter_map(|slot| {
                let data = ctx.child_parent_data(slot)?;
                Some((data.key(), slot))
            }));
        if !self.entries.is_sorted_by_key(|&(key, _)| key) {
            self.entries.sort_unstable_by_key(|&(key, _)| key);
        }
        // Two children under one key would leave one of them unpositioned and painted at a stale
        // offset. The host's map holds a key once, and its stamps follow the map.
        debug_assert!(
            self.entries.is_sorted_by(|a, b| a.0 < b.0),
            "BUG: a lazy sliver has two attached children stamped with one key: {:?}",
            self.entries,
        );
    }

    /// The slot of the child at `key`.
    #[inline]
    pub(super) fn get(&self, key: K) -> Option<usize> {
        self.entries
            .binary_search_by_key(&key, |&(held, _)| held)
            .ok()
            .map(|at| self.entries[at].1)
    }
}

impl KeySlots<usize> {
    /// The least index in `range` that has a child.
    #[inline]
    pub(super) fn first_in(&self, range: Range<usize>) -> Option<usize> {
        let at = self
            .entries
            .partition_point(|&(index, _)| index < range.start);
        self.entries
            .get(at)
            .map(|&(index, _)| index)
            .filter(|&index| index < range.end)
    }
}
