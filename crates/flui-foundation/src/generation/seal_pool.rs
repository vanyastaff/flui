//! The table a sealed domain leases its arenas' seals from (ADR-0548 §3).
//!
//! One atomic per seal holds the floor its last arena returned it with and a
//! leased bit. A lease takes the free seal with the lowest floor, then the
//! lowest seal, by one compare-exchange; it returns with the highest count its
//! ledger wrote, in the one store that clears the leased bit. A seal returned
//! at or above [`SPENT_FLOOR`] is never leased again. No lock and no
//! allocation.

use std::fmt;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicU32, Ordering};

use super::sealed::{ArenaSeal, COUNT_BITS, Count, SEAL_BITS};
use crate::id::SealedDomain;

/// The floor at or above which a returned seal is spent: the last eighth of
/// a seal's counts. Every lease so gives each of its slots at least
/// `Count::LAST - SPENT_FLOOR + 1` ids.
pub const SPENT_FLOOR: u32 = 7 << (COUNT_BITS - 3);

const _: () = assert!(
    0 < SPENT_FLOOR && SPENT_FLOOR <= Count::LAST.get(),
    "a seal leased below its spent floor has a count to mint"
);

/// The bit of a table entry that says its seal is leased; the floor is below it.
const LEASED: u32 = 1 << 31;

const _: () = assert!(
    Count::LAST.get() < LEASED,
    "a floor fits its entry beside the leased bit"
);

/// The entries of a table: one per seal, seal 0 among them and never leased.
const SEALS: usize = 1 << SEAL_BITS;

/// Why a table leased no seal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a table has no seal to lease for one of two reasons, and a caller matches both"
)]
pub enum SealRefused {
    /// No seal is free and one is leased: an arena that drops may free one.
    #[error(
        "every one of the 4095 seals of the id domain is leased: at most 4095 of its arenas live at once"
    )]
    AllLeased,
    /// No seal is leased and none can be: nothing in this process frees one.
    #[error("every seal of the id domain is spent: this process creates no more of its arenas")]
    AllSpent,
}

/// The seal table of one sealed domain: a floor and a leased bit per seal.
/// `const`-constructed, so a domain's table is a zeroed `static`.
pub struct SealPool<T: SealedDomain> {
    entries: [AtomicU32; SEALS],
    _domain: PhantomData<fn() -> T>,
}

impl<T: SealedDomain> fmt::Debug for SealPool<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("SealPool").finish_non_exhaustive()
    }
}

impl<T: SealedDomain> SealPool<T> {
    /// A table whose every seal is free at floor 0.
    #[must_use]
    #[expect(
        clippy::new_without_default,
        reason = "a table is a `static`; a `Default` table would be a second one by accident"
    )]
    pub const fn new() -> Self {
        Self {
            entries: [const { AtomicU32::new(0) }; SEALS],
            _domain: PhantomData,
        }
    }

    /// A lease of this table, for a test that holds a table of its own.
    ///
    /// # Errors
    ///
    /// [`SealRefused`] when no seal is free.
    #[cfg(any(test, feature = "testing"))]
    pub fn lease(&'static self) -> Result<SealLease<T>, SealRefused> {
        self.take()
    }

    /// The free seal with the lowest floor, then the lowest seal, leased by
    /// one compare-exchange. A lost race scans again; each loss is another
    /// lease, so the loop ends.
    pub(crate) fn take(&'static self) -> Result<SealLease<T>, SealRefused> {
        loop {
            let mut best: Option<(u32, usize)> = None;
            let mut saw_leased = false;
            for (seal, entry) in self.entries.iter().enumerate().skip(1) {
                let entry = entry.load(Ordering::Acquire);
                if entry & LEASED != 0 {
                    saw_leased = true;
                } else if entry < SPENT_FLOOR && best.is_none_or(|(floor, _)| entry < floor) {
                    best = Some((entry, seal));
                }
            }
            let Some((floor, seal)) = best else {
                return Err(if saw_leased {
                    SealRefused::AllLeased
                } else {
                    SealRefused::AllSpent
                });
            };
            if self.entries[seal]
                .compare_exchange(floor, floor | LEASED, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                let seal = u16::try_from(seal)
                    .ok()
                    .and_then(ArenaSeal::new)
                    .expect("BUG: a table's entries past 0 are its seals");
                return Ok(SealLease {
                    pool: self,
                    seal,
                    taken_at: floor,
                    returns_with: floor,
                });
            }
        }
    }
}

/// One seal of a table, leased: the floor it was taken at and the floor it
/// returns with when it drops. `Send`, not `Clone`.
pub struct SealLease<T: SealedDomain> {
    pool: &'static SealPool<T>,
    seal: ArenaSeal,
    taken_at: u32,
    returns_with: u32,
}

impl<T: SealedDomain> fmt::Debug for SealLease<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SealLease")
            .field("seal", &self.seal)
            .field("taken_at", &self.taken_at)
            .field("returns_with", &self.returns_with)
            .finish_non_exhaustive()
    }
}

impl<T: SealedDomain> SealLease<T> {
    pub(crate) const fn seal(&self) -> ArenaSeal {
        self.seal
    }

    #[cfg(any(test, feature = "testing"))]
    pub(crate) const fn taken_at(&self) -> u32 {
        self.taken_at
    }

    /// The count a fresh slot of a ledger on this lease mints.
    pub(crate) const fn first_count(&self) -> Count {
        Count::above(self.taken_at)
    }

    /// Raises the floor the seal returns with to `count` when that is higher.
    pub(crate) fn raise(&mut self, count: Count) {
        self.returns_with = self.returns_with.max(count.get());
    }
}

impl<T: SealedDomain> Drop for SealLease<T> {
    fn drop(&mut self) {
        self.pool.entries[usize::from(self.seal.get())].store(self.returns_with, Ordering::Release);
    }
}
