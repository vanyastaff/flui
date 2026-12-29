//! A set of positions, one bit each.

use smallvec::SmallVec;

/// A set of positions among a content's effects or blocks. Up to 1024 of them,
/// the most blocks a spare content keeps room for, ask nothing of the heap.
pub(super) struct Marks(SmallVec<[u64; 16]>);

impl Marks {
    /// None of `count` positions.
    pub(super) fn over(count: usize) -> Self {
        Self(SmallVec::from_elem(0, count.div_ceil(64)))
    }

    /// Adds `at`; whether it was not in the set.
    pub(super) fn mark(&mut self, at: usize) -> bool {
        let fresh = !self.holds(at);
        self.0[at / 64] |= 1 << (at % 64);
        fresh
    }

    pub(super) fn holds(&self, at: usize) -> bool {
        self.0[at / 64] & (1 << (at % 64)) != 0
    }

    /// Takes the last position out of the set, and lets go of the words after it: only a position
    /// before it may be marked or asked about from then on.
    pub(super) fn take_last(&mut self) -> Option<usize> {
        while self.0.last() == Some(&0) {
            self.0.pop();
        }
        let word = self.0.len().checked_sub(1)?;
        // u32 to usize widens on every target FLUI builds for.
        let bit = self.0[word].ilog2() as usize;
        self.0[word] &= !(1 << bit);
        Some(word * 64 + bit)
    }
}
