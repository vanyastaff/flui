//! Reusable sorted `(logical_index, dense_slot)` index for sliver layout passes.
//!
//! Stores `(logical_index, dense_slot)` pairs in a contiguous sorted
//! `Vec<(usize, usize)>` that retains capacity across `.clear()` and answers
//! point lookups and ordered range queries in `O(log K)` over L1-cached pairs.

use std::ops::Range;

#[derive(Debug, Default, Clone)]
pub(super) struct LogicalSlotMap {
    entries: Vec<(usize, usize)>,
}

impl LogicalSlotMap {
    pub(super) const fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
    }

    /// Inserts `(logical, slot)`, maintaining ascending `logical` order, and
    /// returns the previous slot if `logical` was already present.
    pub(super) fn insert(&mut self, logical: usize, slot: usize) -> Option<usize> {
        if self
            .entries
            .last()
            .is_none_or(|&(last_logical, _)| last_logical < logical)
        {
            self.entries.push((logical, slot));
            return None;
        }
        match self.entries.binary_search_by_key(&logical, |&(k, _)| k) {
            Ok(pos) => Some(std::mem::replace(&mut self.entries[pos].1, slot)),
            Err(pos) => {
                self.entries.insert(pos, (logical, slot));
                None
            }
        }
    }

    #[inline]
    pub(super) fn get(&self, logical: usize) -> Option<usize> {
        self.entries
            .binary_search_by_key(&logical, |&(k, _)| k)
            .ok()
            .map(|pos| self.entries[pos].1)
    }

    #[inline]
    pub(super) fn first_in(&self, range: Range<usize>) -> Option<usize> {
        let pos = self.entries.partition_point(|&(k, _)| k < range.start);
        self.entries
            .get(pos)
            .filter(|&&(k, _)| k < range.end)
            .map(|&(k, _)| k)
    }
}
