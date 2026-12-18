//! Stack-allocated, fixed-capacity LRU cache for small GPU resource sets
//! (bind-group ping-pong pairs, Early-Z depth buffers, multi-viewport 3D
//! attachments). Zero heap allocations; most-recently-used entry sits at index `0`.

/// Fixed-capacity LRU cache storing up to `N` `(K, V)` pairs inline.
pub(crate) struct SmallLru<K, V, const N: usize> {
    slots: [Option<(K, V)>; N],
}

impl<K, V, const N: usize> Default for SmallLru<K, V, N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K, V, const N: usize> SmallLru<K, V, N> {
    /// Creates an empty cache with no heap allocation.
    #[must_use]
    pub(crate) const fn new() -> Self {
        const {
            assert!(N > 0, "SmallLru capacity must be at least 1");
        }
        Self {
            slots: [const { None }; N],
        }
    }

    /// Returns the cached value for `key` (promoting it to MRU slot `0`), or
    /// inserts `(to_key(), make())` at slot `0`, evicting the LRU slot if full.
    pub(crate) fn get_or_insert_with<Q: ?Sized>(
        &mut self,
        key: &Q,
        to_key: impl FnOnce() -> K,
        make: impl FnOnce() -> V,
    ) -> &mut V
    where
        K: PartialEq<Q>,
    {
        if let Some(idx) = self
            .slots
            .iter()
            .position(|s| s.as_ref().is_some_and(|(k, _)| *k == *key))
        {
            self.slots[..=idx].rotate_right(1);
            return &mut self.slots[0]
                .as_mut()
                .expect("BUG: hit slot rotated to index 0")
                .1;
        }
        let entry = (to_key(), make());
        self.slots.rotate_right(1);
        self.slots[0] = Some(entry);
        &mut self.slots[0]
            .as_mut()
            .expect("BUG: inserted entry at index 0")
            .1
    }

    /// Fallible variant of [`Self::get_or_insert_with`]: if `make` returns
    /// `Err`, existing cache entries remain untouched.
    pub(crate) fn try_get_or_insert_with<Q: ?Sized, E>(
        &mut self,
        key: &Q,
        to_key: impl FnOnce() -> K,
        make: impl FnOnce() -> Result<V, E>,
    ) -> Result<&mut V, E>
    where
        K: PartialEq<Q>,
    {
        if let Some(idx) = self
            .slots
            .iter()
            .position(|s| s.as_ref().is_some_and(|(k, _)| *k == *key))
        {
            self.slots[..=idx].rotate_right(1);
            return Ok(&mut self.slots[0]
                .as_mut()
                .expect("BUG: hit slot rotated to index 0")
                .1);
        }
        let value = make()?;
        let entry = (to_key(), value);
        self.slots.rotate_right(1);
        self.slots[0] = Some(entry);
        Ok(&mut self.slots[0]
            .as_mut()
            .expect("BUG: inserted entry at index 0")
            .1)
    }

    /// Returns the cached value for `key`, promoting it to MRU slot `0`, or
    /// `None` when the cache does not hold it.
    pub(crate) fn get<Q: ?Sized>(&mut self, key: &Q) -> Option<&mut V>
    where
        K: PartialEq<Q>,
    {
        let idx = self
            .slots
            .iter()
            .position(|s| s.as_ref().is_some_and(|(k, _)| *k == *key))?;
        self.slots[..=idx].rotate_right(1);
        self.slots[0].as_mut().map(|(_, value)| value)
    }

    /// Stores `value` under `key` at MRU slot `0`, replacing the value `key`
    /// held, or else evicting the LRU slot if full.
    pub(crate) fn insert(&mut self, key: K, value: V)
    where
        K: PartialEq,
    {
        let end = self
            .slots
            .iter()
            .position(|s| s.as_ref().is_some_and(|(k, _)| *k == key))
            .unwrap_or(N - 1);
        self.slots[..=end].rotate_right(1);
        self.slots[0] = Some((key, value));
    }

    /// Retains only entries for which `keep` returns `true`, preserving MRU
    /// order and compacting kept entries to the front. Returns `true` if any
    /// entry was removed.
    pub(crate) fn retain(&mut self, mut keep: impl FnMut(&K, &V) -> bool) -> bool {
        let mut write = 0;
        let mut removed = false;
        for read in 0..N {
            let Some((k, v)) = self.slots[read].take() else {
                continue;
            };
            if keep(&k, &v) {
                self.slots[write] = Some((k, v));
                write += 1;
            } else {
                removed = true;
            }
        }
        removed
    }

    /// The cached entries, most recently used first.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.slots.iter().flatten().map(|(k, v)| (k, v))
    }

    /// Drops all cached entries.
    pub(crate) fn clear(&mut self) {
        for slot in &mut self.slots {
            *slot = None;
        }
    }

    /// Returns `true` if the cache holds no entries.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn is_empty(&self) -> bool {
        self.slots[0].is_none()
    }

    /// Returns the number of cached entries.
    pub(crate) fn len(&self) -> usize {
        self.slots.iter().filter(|s| s.is_some()).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn promotes_hits_evicts_lru_and_compacts_on_retain() {
        let mut lru: SmallLru<u32, &'static str, 3> = SmallLru::new();
        assert_eq!(*lru.get_or_insert_with(&1, || 1, || "a"), "a");
        assert_eq!(*lru.get_or_insert_with(&2, || 2, || "b"), "b");
        assert_eq!(*lru.get_or_insert_with(&3, || 3, || "c"), "c");
        // Access 1 so order becomes [1, 3, 2]; inserting 4 must evict 2.
        assert_eq!(*lru.get_or_insert_with(&1, || 1, || "unused"), "a");
        assert_eq!(*lru.get_or_insert_with(&4, || 4, || "d"), "d");

        let mut created_two = false;
        let _ = lru.get_or_insert_with(
            &2,
            || 2,
            || {
                created_two = true;
                "b2"
            },
        );
        assert!(created_two, "entry 2 was LRU and must have been evicted");

        // Fallible miss leaves existing entries untouched.
        let err: Result<&mut &str, &str> = lru.try_get_or_insert_with(&99, || 99, || Err("fail"));
        assert_eq!(err, Err("fail"));

        // Order [2, 4, 1]: a lookup promotes 1, so an insert evicts 4, and
        // an insert of a held key replaces its value and evicts nothing.
        assert_eq!(lru.get(&3), None);
        assert_eq!(lru.get(&1).copied(), Some("a"));
        lru.insert(5, "e");
        assert_eq!(lru.get(&4), None);
        lru.insert(1, "a2");
        assert_eq!(lru.get(&1).copied(), Some("a2"));
        assert_eq!(lru.get(&2).copied(), Some("b2"));
        assert_eq!(lru.get(&5).copied(), Some("e"));

        assert!(lru.retain(|k, _| *k == 2));
        assert!(!lru.retain(|k, _| *k == 2));
        lru.clear();
        assert!(lru.slots.iter().all(Option::is_none));
    }
}
