//! What a node lists below it, its children's part in the order of their reading ranks (ADR-0575).

use flui_foundation::ShortSort as _;
use flui_foundation::arena::{FrameArena, FrameVec};
use smallvec::SmallVec;

/// A list of fragments that knows where the contribution of each child starts, and its rank.
///
/// It records nothing until a child has a rank other than 0, so a node whose children are read as
/// they are declared, nearly every one, pays a comparison for each.
#[derive(Debug)]
pub(super) struct RankedFragments<'f, T> {
    list: FrameVec<'f, T>,
    /// Where the children's part starts; what is before it stays in front.
    first: usize,
    /// The start of each run of one rank. The first is at `first`.
    starts: SmallVec<[(i32, usize); 8]>,
}

impl<'f, T> RankedFragments<'f, T> {
    pub(super) fn new_in(arena: &'f FrameArena) -> Self {
        Self {
            list: Vec::new_in(arena),
            first: 0,
            starts: SmallVec::new(),
        }
    }

    /// What is listed from here on is the children's, at rank 0 until [`Self::start`] says another.
    pub(super) fn start_children(&mut self) {
        self.first = self.list.len();
        self.starts.clear();
    }

    /// What is listed from here on has `rank`.
    pub(super) fn start(&mut self, rank: i32) {
        if self.starts.is_empty() {
            if rank == 0 {
                return;
            }
            self.starts.push((0, self.first));
        }
        self.starts.push((rank, self.list.len()));
    }

    pub(super) fn push(&mut self, fragment: T) {
        self.list.push(fragment);
    }

    /// All that is listed so far, in the order it came.
    pub(super) fn as_slice(&self) -> &[T] {
        &self.list
    }

    /// Lists `fragments`, with room for `more` after them.
    pub(super) fn append(&mut self, fragments: FrameVec<'f, T>, more: usize) {
        if fragments.is_empty() {
            // A child that contributes nothing leaves the list as it is: a node whose children
            // list nothing allocates nothing.
        } else if self.list.capacity() == 0 {
            // The first child that contributes hands its list over whole. It is the arena's
            // last block, so it grows in place; each later child's list then sits above it,
            // is emptied into it and freed as the last block, and the arena reuses that
            // memory for the next child.
            self.list = fragments;
            self.list.reserve(more);
        } else {
            self.list.reserve(fragments.len() + more);
            self.list.extend(fragments);
        }
    }

    /// Drops all that is listed so far. What follows has rank 0 until [`Self::start`].
    pub(super) fn clear(&mut self) {
        self.list.clear();
        self.start_children();
    }

    /// Ends the children's part and puts it in the order of the ranks; what has the same rank stays
    /// as it was listed.
    pub(super) fn order_children(&mut self, scratch: &FrameArena) {
        if self.starts.is_empty() {
            return;
        }
        let first = self.first;
        let ends = self.starts.iter().skip(1).map(|&(_, at)| at);
        let mut runs: SmallVec<[(i32, std::ops::Range<usize>); 8]> = self
            .starts
            .iter()
            .zip(ends.chain([self.list.len()]))
            .map(|(&(rank, start), end)| (rank, start - first..end - first))
            .collect();
        runs.sort_short_by_key(|&(rank, _)| rank);
        let mut slots: FrameVec<'_, Option<T>> =
            Vec::with_capacity_in(self.list.len() - first, scratch);
        while self.list.len() > first {
            slots.push(self.list.pop());
        }
        slots.reverse();
        // Popping keeps the capacity of the list, so this refills it in place.
        for (_, run) in runs {
            self.list
                .extend(slots[run].iter_mut().filter_map(Option::take));
        }
        self.start_children();
    }

    pub(super) fn into_list(self) -> FrameVec<'f, T> {
        self.list
    }
}
