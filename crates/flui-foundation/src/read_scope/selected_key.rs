//! [`SelectedKey<K>`]: which one of many keyed things is selected, read by each of them as a
//! yes or no (ADR-0640 §4).
//!
//! A row that reads a signal of the selected key is woken by every change of the selection,
//! though only the row that was selected and the one that is now show anything new. This handle
//! spreads the keys over the 64 bits an edge of the ledger already carries: a row reads the bit
//! of its own key, a change marks the bits of the old key and the new one, and about one row of
//! 32 is woken. There is no table of keys, so nothing grows with the rows.

use std::cell::Cell;
use std::fmt;
use std::hash::{BuildHasher, Hash};
use std::marker::PhantomData;

use rustc_hash::FxBuildHasher;

use super::observable::Whole;
use super::{FieldSet, Lens, ReadGraph, ReadScope, SignalError, SignalSlot, read_typed};

/// The key that is selected among many, or none. Each row asks [`is`](Self::is) for its own key
/// and is rebuilt when the answer may have changed, not at every change of the selection.
///
/// `Copy`, `!Send`. Made by `ctx.selected_key(..)` in `flui-view`.
pub struct SelectedKey<K: 'static> {
    slot: SignalSlot,
    _key: PhantomData<fn() -> K>,
    /// Runtime-affine, like the graph itself.
    _local: PhantomData<*const ()>,
}

impl<K: 'static> Clone for SelectedKey<K> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<K: 'static> Copy for SelectedKey<K> {}

impl<K: 'static> PartialEq for SelectedKey<K> {
    fn eq(&self, other: &Self) -> bool {
        self.slot == other.slot
    }
}
impl<K: 'static> Eq for SelectedKey<K> {}

impl<K: 'static> fmt::Debug for SelectedKey<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SelectedKey")
            .field("slot", &self.slot)
            .finish()
    }
}

impl<K: Hash + Eq + 'static> SelectedKey<K> {
    /// A typed handle over `slot`, for the graph that minted `slot` with an `Option<K>`.
    #[doc(hidden)]
    #[must_use]
    pub const fn from_slot(slot: SignalSlot) -> Self {
        Self {
            slot,
            _key: PhantomData,
            _local: PhantomData,
        }
    }

    /// The arena slot behind this handle.
    #[must_use]
    pub const fn slot(self) -> SignalSlot {
        self.slot
    }

    /// The bit of the source that `key` falls on.
    #[doc(hidden)]
    #[must_use]
    pub fn bit_of(key: &K) -> FieldSet {
        // The top bits of a product spread keys that count up evenly.
        let spread = FxBuildHasher
            .hash_one(key)
            .wrapping_mul(0x9E37_79B9_7F4A_7C15);
        FieldSet::bit((spread >> 58) as u32)
    }

    /// Whether `key` is the selected one; during `build` the building element depends on the
    /// answer for this key.
    ///
    /// # Errors
    ///
    /// As [`Signal::try_with`](super::Signal::try_with).
    pub fn try_is<S: ReadScope + ?Sized>(self, ctx: &S, key: &K) -> Result<bool, SignalError> {
        let scope = ctx.scope();
        let fields = Cell::new(Self::bit_of(key));
        read_typed(
            Lens::erased(Whole::<Option<K>>::PROJECTION, &fields),
            scope.graph,
            scope.sink,
            self.slot,
            |selected| selected.as_ref() == Some(key),
        )
    }

    /// [`SelectedKey::try_is`].
    ///
    /// # Panics
    ///
    /// As [`Signal::with`](super::Signal::with).
    #[must_use]
    pub fn is<S: ReadScope + ?Sized>(self, ctx: &S, key: &K) -> bool {
        match self.try_is(ctx, key) {
            Ok(selected) => selected,
            Err(error) => panic!("SelectedKey::is: {error} (use try_is for a fallible read)"),
        }
    }

    /// The selected key; during `build` the building element depends on every change of it.
    ///
    /// # Errors
    ///
    /// As [`Signal::try_with`](super::Signal::try_with).
    pub fn try_get<S: ReadScope + ?Sized>(self, ctx: &S) -> Result<Option<K>, SignalError>
    where
        K: Clone,
    {
        let scope = ctx.scope();
        let fields = Cell::new(FieldSet::ALL);
        read_typed(
            Lens::whole(&fields),
            scope.graph,
            scope.sink,
            self.slot,
            Option::<K>::clone,
        )
    }

    /// [`SelectedKey::try_get`].
    ///
    /// # Panics
    ///
    /// As [`Signal::with`](super::Signal::with).
    #[must_use]
    pub fn get<S: ReadScope + ?Sized>(self, ctx: &S) -> Option<K>
    where
        K: Clone,
    {
        match self.try_get(ctx) {
            Ok(selected) => selected,
            Err(error) => panic!("SelectedKey::get: {error} (use try_get for a fallible read)"),
        }
    }

    /// The selected key, without subscribing anyone.
    ///
    /// # Errors
    ///
    /// As [`Signal::try_with`](super::Signal::try_with).
    pub fn peek(self, graph: &dyn ReadGraph) -> Result<Option<K>, SignalError>
    where
        K: Clone,
    {
        let fields = Cell::new(FieldSet::ALL);
        read_typed(
            Lens::whole(&fields),
            graph,
            None,
            self.slot,
            Option::<K>::clone,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::SelectedKey;

    #[test]
    fn keys_that_count_up_spread_evenly_over_the_bits() {
        let mut keys_on = [0_u32; 64];
        for key in 0..6400_u64 {
            keys_on[SelectedKey::<u64>::bit_of(&key).bits().trailing_zeros() as usize] += 1;
        }

        let (fewest, most) = (keys_on.iter().min(), keys_on.iter().max());
        assert!(
            fewest >= Some(&80) && most <= Some(&120),
            "100 keys a bit are even; got from {fewest:?} to {most:?}"
        );
    }
}
