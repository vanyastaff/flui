//! Positions in a list of children, indexed by the hash of their view key.
//!
//! A reconcile looks a new child's key up among the old children, and two
//! distinct keys may share a `u64` hash, so a hash names a bucket of
//! candidates that `ViewKey::key_eq` decides between. Small child lists
//! (`<= INLINE_CAP`) scan an inline `(hash, position)` buffer without touching
//! the heap or SipHash; larger lists thread buckets through one compact `u32`
//! link array alongside a `HashMap`, and scratch buffers reuse their capacity
//! across reconciles.
//!
//! A bucket keeps its positions in the order they were inserted: of two
//! children with equal keys, the first claims first.

use smallvec::SmallVec;

const INLINE_CAP: usize = 8;
const KEPT_CAPACITY: usize = 512;

/// The first and last position of one hash's chain (`8 B`).
#[derive(Clone, Copy, Debug)]
struct Chain {
    first: u32,
    last: u32,
}

/// Compact `4 B` chain link for positions `< u32::MAX - 1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Link(u32);

impl Link {
    const OUT: Self = Self(u32::MAX);
    const LAST: Self = Self(u32::MAX - 1);

    #[inline]
    fn next_of(position: u32) -> Self {
        debug_assert!(position < Self::LAST.0);
        Self(position)
    }

    #[inline]
    fn next(self) -> Option<usize> {
        (self.0 < Self::LAST.0).then_some(self.0 as usize)
    }
}

const _: () = assert!(std::mem::size_of::<Link>() == 4);
const _: () = assert!(std::mem::size_of::<Chain>() == 8);

/// Positions `0..len` bucketed by key hash, each bucket in insertion order.
#[derive(Debug)]
#[expect(
    clippy::disallowed_types,
    reason = "indexed by view keys, whose hashes an application derives from its own data, so the table keeps SipHash's random seed against chosen collisions"
)]
pub(crate) struct KeyHashIndex {
    /// Inline `(hash, position)` pairs when `len <= INLINE_CAP`.
    inline: SmallVec<[(u64, u32); INLINE_CAP]>,
    /// Bitmask of inserted positions when `len <= INLINE_CAP`.
    inline_occupied: u64,
    /// Each hash's chain when `len > INLINE_CAP`.
    chains: std::collections::HashMap<u64, Chain>,
    /// `links[position]`: where `position` stands in its hash's chain when `len > INLINE_CAP`.
    /// Empty until the first insert, so a list without keys allocates nothing.
    links: Vec<Link>,
    /// The number of positions the index covers.
    len: usize,
}

impl Default for KeyHashIndex {
    fn default() -> Self {
        Self::over(0)
    }
}

impl KeyHashIndex {
    /// An empty index over positions `0..len`.
    #[expect(
        clippy::disallowed_types,
        reason = "the table `KeyHashIndex` documents: view-key hashes keep SipHash's seed"
    )]
    pub(crate) fn over(len: usize) -> Self {
        Self {
            inline: SmallVec::new(),
            inline_occupied: 0,
            chains: std::collections::HashMap::new(),
            links: Vec::new(),
            len,
        }
    }

    /// Resets this index to cover positions `0..len`, retaining existing heap capacity.
    pub(crate) fn reset_for(&mut self, len: usize) {
        self.inline.clear();
        self.inline_occupied = 0;
        self.chains.clear();
        self.links.clear();
        self.len = len;
    }

    /// Clears entries and releases capacity beyond [`KEPT_CAPACITY`] before returning to a tree
    /// or lazy-host scratch slot.
    #[expect(
        clippy::disallowed_types,
        reason = "resets the SipHash-seeded table when a burst outgrew `KEPT_CAPACITY`"
    )]
    pub(crate) fn recycle(&mut self) {
        self.inline.clear();
        self.inline_occupied = 0;
        self.len = 0;
        if self.links.capacity() > KEPT_CAPACITY || self.chains.capacity() > KEPT_CAPACITY {
            self.links = Vec::new();
            self.chains = std::collections::HashMap::new();
        } else {
            self.links.clear();
            self.chains.clear();
        }
    }

    /// Ready this index for a fresh pass over `0..len`, keeping its allocated
    /// buckets and link buffer. A keyless pass leaves both empty and touches no
    /// memory.
    pub(crate) fn prepare(&mut self, len: usize) {
        self.reset_for(len);
    }

    /// Empty the index after a pass, shrinking buffers above `kept_capacity` so
    /// a single large list does not hold its peak forever.
    pub(crate) fn reset(&mut self, kept_capacity: usize) {
        self.inline.clear();
        self.inline_occupied = 0;
        self.chains.clear();
        if self.chains.capacity() > kept_capacity {
            self.chains.shrink_to(kept_capacity);
        }
        self.links.clear();
        self.links.shrink_to(kept_capacity);
        self.len = 0;
    }

    /// Free every buffer held by the index under memory pressure.
    pub(crate) fn release_room(&mut self) {
        *self = Self::over(0);
    }

    /// Append `position` to the bucket of `hash`.
    ///
    /// # Panics
    ///
    /// When `position` is outside the index or already in it.
    pub(crate) fn insert(&mut self, hash: u64, position: usize) {
        assert!(
            position < self.len,
            "BUG: a key index position lies inside the list it indexes"
        );
        let pos_u32 = u32::try_from(position)
            .ok()
            .filter(|&p| p < Link::LAST.0)
            .expect("BUG: a key index covers fewer than u32::MAX - 1 children");
        if self.len <= INLINE_CAP {
            let bit = 1_u64 << position;
            assert!(
                (self.inline_occupied & bit) == 0,
                "BUG: a position enters a key index once"
            );
            self.inline_occupied |= bit;
            self.inline.push((hash, pos_u32));
            return;
        }
        if self.links.is_empty() {
            // A list that holds one key usually keys every child: room for
            // all of them up front, rather than a rehash at each doubling.
            self.links.resize(self.len, Link::OUT);
            self.chains.reserve(self.len);
        }
        let link = &mut self.links[position];
        assert_eq!(*link, Link::OUT, "BUG: a position enters a key index once");
        *link = Link::LAST;
        match self.chains.get_mut(&hash) {
            Some(chain) => {
                self.links[chain.last as usize] = Link::next_of(pos_u32);
                chain.last = pos_u32;
            }
            None => {
                self.chains.insert(
                    hash,
                    Chain {
                        first: pos_u32,
                        last: pos_u32,
                    },
                );
            }
        }
    }

    /// The positions in the bucket of `hash`, in insertion order.
    pub(crate) fn candidates(&self, hash: u64) -> impl Iterator<Item = usize> + '_ {
        let inline_mode = self.len <= INLINE_CAP;
        let inline_iter = inline_mode.then(|| {
            self.inline
                .iter()
                .filter(move |&&(h, _)| h == hash)
                .map(|&(_, pos)| pos as usize)
        });
        let chain_first = (!inline_mode)
            .then(|| self.chains.get(&hash).map(|chain| chain.first as usize))
            .flatten();
        let chain_iter =
            std::iter::successors(chain_first, move |&position| self.links[position].next());
        inline_iter.into_iter().flatten().chain(chain_iter)
    }

    /// Take the first position in the bucket of `hash` that `accepts`, and
    /// remove it from the index so no later lookup finds it.
    ///
    /// `accepts` may run user code (a key's `key_eq`); the index changes only
    /// after it returns `true`, so a panic in it leaves the index whole.
    pub(crate) fn claim(
        &mut self,
        hash: u64,
        mut accepts: impl FnMut(usize) -> bool,
    ) -> Option<usize> {
        if self.len <= INLINE_CAP {
            for idx in 0..self.inline.len() {
                let (h, pos_u32) = self.inline[idx];
                let position = pos_u32 as usize;
                if h == hash && accepts(position) {
                    self.inline.remove(idx);
                    self.inline_occupied &= !(1_u64 << position);
                    return Some(position);
                }
            }
            return None;
        }
        let chain = *self.chains.get(&hash)?;
        let mut before: Option<u32> = None;
        let mut current = Some(chain.first as usize);
        while let Some(position) = current {
            let after = self.links[position];
            if accepts(position) {
                self.links[position] = Link::OUT;
                match (before, after.next()) {
                    (None, None) => {
                        self.chains.remove(&hash);
                    }
                    (None, Some(next)) => {
                        #[expect(
                            clippy::cast_possible_truncation,
                            reason = "next came from Link(u32)"
                        )]
                        let first = next as u32;
                        self.chains.insert(
                            hash,
                            Chain {
                                first,
                                last: chain.last,
                            },
                        );
                    }
                    (Some(before_u32), next) => {
                        self.links[before_u32 as usize] = after;
                        if next.is_none() {
                            self.chains.insert(
                                hash,
                                Chain {
                                    first: chain.first,
                                    last: before_u32,
                                },
                            );
                        }
                    }
                }
                return Some(position);
            }
            #[expect(
                clippy::cast_possible_truncation,
                reason = "position came from Chain/Link u32"
            )]
            {
                before = Some(position as u32);
            }
            current = after.next();
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::KeyHashIndex;

    fn bucket(index: &KeyHashIndex, hash: u64) -> Vec<usize> {
        index.candidates(hash).collect::<Vec<usize>>()
    }

    /// A bucket answers in insertion order, a claim takes the first accepted
    /// position from the head, the middle or the tail, and a claimed position
    /// is never found again but may enter again; a bucket emptied by claims
    /// is gone.
    #[test]
    fn a_bucket_keeps_insertion_order_through_claims() {
        let mut index = KeyHashIndex::over(8);
        for position in [5, 1, 7, 3] {
            index.insert(9, position);
        }
        index.insert(4, 2);
        assert_eq!(bucket(&index, 9), [5, 1, 7, 3]);
        assert_eq!(bucket(&index, 4), [2]);
        assert_eq!(bucket(&index, 6), Vec::<usize>::new());

        assert_eq!(index.claim(9, |position| position == 7), Some(7));
        assert_eq!(bucket(&index, 9), [5, 1, 3]);
        assert_eq!(index.claim(9, |_| true), Some(5));
        assert_eq!(bucket(&index, 9), [1, 3]);
        assert_eq!(index.claim(9, |position| position == 3), Some(3));
        assert_eq!(bucket(&index, 9), [1]);
        index.insert(9, 3);
        assert_eq!(bucket(&index, 9), [1, 3], "the tail moved back to 1");
        assert_eq!(index.claim(9, |_| false), None);
        assert_eq!(index.claim(9, |_| true), Some(1));
        assert_eq!(index.claim(9, |_| true), Some(3));
        assert_eq!(bucket(&index, 9), Vec::<usize>::new());
        assert_eq!(index.claim(9, |_| true), None);
        assert_eq!(index.claim(4, |_| true), Some(2));
    }

    /// A position inserted twice would close its chain into a cycle: refused.
    #[test]
    #[should_panic(expected = "BUG: a position enters a key index once")]
    fn a_position_enters_once() {
        let mut index = KeyHashIndex::over(2);
        index.insert(1, 0);
        index.insert(2, 0);
    }

    /// Reusing an index across passes keeps its allocated buffers without
    /// carrying chains over, shrinks buffers past the kept bound, and drops
    /// every allocation on release.
    #[test]
    fn prepare_and_reset_reuse_room_until_released() {
        let mut index = KeyHashIndex::default();
        index.prepare(16);
        assert_eq!(
            index.links.capacity(),
            0,
            "a keyless pass allocates no links"
        );
        assert_eq!(
            index.chains.capacity(),
            0,
            "a keyless pass allocates no chains"
        );

        index.prepare(32);
        for pos in 0..32 {
            index.insert((pos % 5) as u64, pos);
        }
        assert_eq!(bucket(&index, 2), [2, 7, 12, 17, 22, 27]);
        assert_eq!(index.claim(2, |pos| pos == 12), Some(12));
        let links_room = index.links.capacity();
        let chains_room = index.chains.capacity();
        assert!(links_room >= 32);
        assert!(chains_room >= 32);

        index.reset(64);
        assert_eq!(bucket(&index, 2), Vec::<usize>::new());
        assert_eq!(index.links.capacity(), links_room);
        assert_eq!(index.chains.capacity(), chains_room);

        index.prepare(32);
        for pos in (0..32).rev() {
            index.insert((pos % 5) as u64, pos);
        }
        assert_eq!(bucket(&index, 2), [27, 22, 17, 12, 7, 2]);
        assert_eq!(index.links.capacity(), links_room);
        assert_eq!(index.chains.capacity(), chains_room);

        index.reset(4);
        assert!(index.links.capacity() < links_room);

        index.release_room();
        assert_eq!(index.links.capacity(), 0);
        assert_eq!(index.chains.capacity(), 0);
    }

    #[test]
    fn large_hash_mode_and_recycle_keep_insertion_order_through_claims() {
        let mut index = KeyHashIndex::over(20);
        for position in [18, 3, 14, 9, 1] {
            index.insert(42, position);
        }
        index.insert(7, 11);
        assert_eq!(bucket(&index, 42), [18, 3, 14, 9, 1]);
        assert_eq!(bucket(&index, 7), [11]);

        assert_eq!(index.claim(42, |p| p == 14), Some(14));
        assert_eq!(bucket(&index, 42), [18, 3, 9, 1]);
        assert_eq!(index.claim(42, |p| p == 1), Some(1));
        index.insert(42, 1);
        assert_eq!(bucket(&index, 42), [18, 3, 9, 1]);

        index.recycle();
        index.reset_for(4);
        index.insert(99, 2);
        index.insert(99, 0);
        assert_eq!(bucket(&index, 99), [2, 0]);
        assert_eq!(index.claim(99, |_| true), Some(2));
        assert_eq!(index.claim(99, |_| true), Some(0));
        assert_eq!(index.claim(99, |_| true), None);
    }
}
