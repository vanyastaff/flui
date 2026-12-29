//! The heap room of short lists that once outgrew their inline one.

use smallvec::SmallVec;

use super::scratch::KEPT_CAPACITY;

/// The most lists a [`SpilledPool`] keeps.
const KEPT_LISTS: usize = 256;

/// Emptied lists with room on the heap, for the next lists that outgrow their `N` inline entries:
/// at most [`KEPT_LISTS`] of them, none with room past [`KEPT_CAPACITY`].
///
/// A repaint replaces a node's list by a new one, so a list of more than `N` entries that is
/// painted every frame hands the room of the frame before last to this frame's.
#[derive(Debug)]
pub(super) struct SpilledPool<T, const N: usize>(Vec<SmallVec<[T; N]>>);

impl<T, const N: usize> Default for SpilledPool<T, N> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T, const N: usize> SpilledPool<T, N> {
    /// Adds `value` to `list`, which moves to a kept room when it outgrows its inline one.
    pub(super) fn push(&mut self, list: &mut SmallVec<[T; N]>, value: T) {
        if !list.spilled()
            && list.len() == list.inline_size()
            && let Some(mut roomy) = self.0.pop()
        {
            roomy.extend(list.drain(..));
            *list = roomy;
        }
        list.push(value);
    }

    /// An empty list, with a kept room if there is one.
    pub(super) fn take(&mut self) -> SmallVec<[T; N]> {
        self.0.pop().unwrap_or_default()
    }

    /// Keeps the room of `list`, emptied, if it has one on the heap and the pool has a place.
    pub(super) fn give_back(&mut self, mut list: SmallVec<[T; N]>) {
        if list.spilled() && list.capacity() <= KEPT_CAPACITY && self.0.len() < KEPT_LISTS {
            list.clear();
            self.0.push(list);
        }
    }
}

#[cfg(test)]
mod tests {
    use smallvec::SmallVec;

    use super::{KEPT_CAPACITY, KEPT_LISTS, SpilledPool};

    fn filled(pool: &mut SpilledPool<usize, 4>, len: usize) -> SmallVec<[usize; 4]> {
        let mut list = SmallVec::new();
        for value in 0..len {
            pool.push(&mut list, value);
        }
        list
    }

    /// A list that outgrows its inline room moves to one given back, entries and order kept; one
    /// that does not leaves it in the pool.
    #[test]
    fn a_long_list_takes_the_room_of_an_earlier_one() {
        let mut pool = SpilledPool::default();
        let first = filled(&mut pool, 13);
        let room = first.as_ptr();
        pool.give_back(first);
        assert!(!filled(&mut pool, 4).spilled());
        let second = filled(&mut pool, 13);
        assert_eq!(second.as_ptr(), room);
        assert!(second.iter().copied().eq(0..13));
    }

    /// The pool keeps no inline list, none past the bound on room, and no more than its share.
    #[test]
    fn a_pool_is_bounded() {
        let mut pool = SpilledPool::default();
        pool.give_back(filled(&mut SpilledPool::default(), 4));
        pool.give_back(SmallVec::with_capacity(KEPT_CAPACITY + 1));
        assert_eq!(pool.0.len(), 0);
        for _ in 0..=KEPT_LISTS {
            pool.give_back(SmallVec::with_capacity(8));
        }
        assert_eq!(pool.0.len(), KEPT_LISTS);
    }
}
