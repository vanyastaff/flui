//! The sealed key of a generational domain and its ledger (ADR-0565).
//!
//! A sealed key is `seal << 51 | count << 26 | slot` below [`DOMAIN_BIT`]:
//! the [`ArenaSeal`] its arena leased, the slot's [`Count`] and a 26-bit
//! slot. Two arenas live at once never hold one seal, and an arena leased on
//! a returned seal mints above every count the seal's earlier arenas wrote,
//! so equal sealed keys mean one arena, one slot and one occupant.
//!
//! [`SealedGenSlots`] keeps a [`Count`] per slot, the same bookkeeping as
//! [`GenSlots`](super::GenSlots), and resolves an id with one compare of the
//! stored count against the id's word with the ledger's seal XORed away: a
//! key of any other seal, the fixture seal 0 among them, keeps a bit above
//! the count and equals no stored count.
//!
//! [`DOMAIN_BIT`]: super::DOMAIN_BIT

use std::fmt;
use std::num::{NonZeroU16, NonZeroU32, NonZeroU64};

use super::seal_pool::{SealLease, SealRefused};
use super::{SlotCounter, SlotStep};
use crate::id::{GenId, SealedDomain};

/// The bits of a sealed key that hold its arena's seal.
pub const SEAL_BITS: u32 = 12;

/// The bits of a sealed key that hold its slot's count.
pub const COUNT_BITS: u32 = 25;

/// The bits of a sealed key that hold its slot.
pub const SEALED_SLOT_BITS: u32 = 63 - SEAL_BITS - COUNT_BITS;

const _: () = assert!(
    SEAL_BITS + COUNT_BITS + SEALED_SLOT_BITS == 63,
    "a sealed key fills the 63 bits below the domain bit"
);
const _: () = assert!(
    size_of::<Option<Count>>() == size_of::<u32>(),
    "an optional count keeps the 4-byte niche layout of NonZeroU32"
);

#[cfg(kani)]
mod proofs;

/// Where a key's seal starts.
pub(crate) const SEAL_SHIFT: u32 = COUNT_BITS + SEALED_SLOT_BITS;

/// The mask of a sealed key's slot.
pub(crate) const SEALED_SLOT_MASK: u64 = (1 << SEALED_SLOT_BITS) - 1;

/// The mask of a sealed key's count, once shifted down to bit 0.
const COUNT_MASK: u64 = (1 << COUNT_BITS) - 1;

/// The highest slot a sealed key carries.
pub(crate) const LAST_SEALED_SLOT: u32 = (1 << SEALED_SLOT_BITS) - 1;

/// The highest seal a table leases.
pub(crate) const LAST_SEAL: u16 = (1 << SEAL_BITS) - 1;

/// The seal of one arena of a sealed domain: `1..=4095`, leased from the
/// domain's table and returned when the arena drops. Seal 0 is never leased:
/// it is a fixture's. A seal compares and prints, and gives no number.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ArenaSeal(NonZeroU16);

impl ArenaSeal {
    /// The seal `raw` names, or `None` for 0 and past the seal's width.
    pub(crate) const fn new(raw: u16) -> Option<Self> {
        if raw > LAST_SEAL {
            return None;
        }
        match NonZeroU16::new(raw) {
            Some(raw) => Some(Self(raw)),
            None => None,
        }
    }

    /// The seal's value, inside the crate that packs it.
    pub(crate) const fn get(self) -> u16 {
        self.0.get()
    }
}

impl fmt::Display for ArenaSeal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

/// The count of one occupant of a sealed slot: 1-based, increasing, never
/// wrapped, at most [`Count::LAST`]. A [`SealedGenSlots`] mints it; a raw
/// value enters through `TryFrom<NonZeroU32>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Count(NonZeroU32);

/// A raw count a sealed key cannot carry: it is past [`Count::LAST`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("count {0} is past the {COUNT_BITS} bits a sealed key gives its count")]
pub struct CountPastItsWidth(pub NonZeroU32);

impl Count {
    /// A fresh seal's first count.
    pub const FIRST: Self = Self(NonZeroU32::MIN);

    /// The last count a sealed key carries; a slot at it closes at its release.
    pub const LAST: Self =
        Self(NonZeroU32::new((1 << COUNT_BITS) - 1).expect("BUG: the last count is non-zero"));

    /// The count's value.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0.get()
    }

    /// The count after this one, or `None` at [`Count::LAST`].
    #[must_use]
    pub const fn next(self) -> Option<Self> {
        if self.0.get() >= Self::LAST.0.get() {
            return None;
        }
        match self.0.checked_add(1) {
            Some(count) => Some(Self(count)),
            None => None,
        }
    }

    /// The count one above `floor`, which a lease taken at `floor` mints
    /// first: `floor` is below [`SPENT_FLOOR`](super::SPENT_FLOOR).
    pub(crate) const fn above(floor: u32) -> Self {
        match NonZeroU32::new(floor + 1) {
            Some(count) if count.get() <= Self::LAST.0.get() => Self(count),
            _ => panic!("BUG: a leased floor is below the spent floor, so one count is above it"),
        }
    }
}

impl TryFrom<NonZeroU32> for Count {
    type Error = CountPastItsWidth;

    fn try_from(raw: NonZeroU32) -> Result<Self, Self::Error> {
        if raw.get() > Self::LAST.0.get() {
            return Err(CountPastItsWidth(raw));
        }
        Ok(Self(raw))
    }
}

impl fmt::Display for Count {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

impl SlotStep for Count {
    fn step(self) -> Option<Self> {
        self.next()
    }
}

/// A seal and a count: what tells one occupant of a slot from every other in
/// the process, and what a table indexed by slot stores beside it. It
/// compares and prints, and gives no number.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct SealedCount(NonZeroU64);

impl SealedCount {
    /// `seal << COUNT_BITS | count`: non-zero because a count is.
    pub(crate) const fn new(seal: u16, count: Count) -> Self {
        let packed = ((seal as u64) << COUNT_BITS) | count.get() as u64;
        match NonZeroU64::new(packed) {
            Some(packed) => Self(packed),
            None => panic!("BUG: a count is non-zero"),
        }
    }

    /// This value with 16 bits of the table that stores it.
    #[must_use]
    pub const fn tagged(self, tag: u16) -> TaggedSealedCount {
        let packed = (self.0.get() << 16) | tag as u64;
        match NonZeroU64::new(packed) {
            Some(packed) => TaggedSealedCount(packed),
            None => panic!("BUG: a sealed count is non-zero"),
        }
    }

    const fn seal(self) -> u64 {
        self.0.get() >> COUNT_BITS
    }

    const fn count(self) -> u64 {
        self.0.get() & COUNT_MASK
    }
}

impl fmt::Debug for SealedCount {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SealedCount")
            .field("seal", &self.seal())
            .field("count", &self.count())
            .finish()
    }
}

/// A [`SealedCount`] and 16 bits its table keeps beside it, in one word:
/// 37 bits of seal and count above the 16 of the tag.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct TaggedSealedCount(NonZeroU64);

impl TaggedSealedCount {
    /// The seal and the count.
    #[must_use]
    pub const fn sealed_count(self) -> SealedCount {
        match NonZeroU64::new(self.0.get() >> 16) {
            Some(packed) => SealedCount(packed),
            None => panic!("BUG: a tagged sealed count holds a non-zero sealed count"),
        }
    }

    /// The table's 16 bits.
    #[must_use]
    pub const fn tag(self) -> u16 {
        (self.0.get() & 0xFFFF) as u16
    }

    /// The same seal and count with `tag` in place of the table's bits.
    #[must_use]
    pub const fn with_tag(self, tag: u16) -> Self {
        self.sealed_count().tagged(tag)
    }
}

impl fmt::Debug for TaggedSealedCount {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TaggedSealedCount")
            .field("sealed_count", &self.sealed_count())
            .field("tag", &self.tag())
            .finish()
    }
}

/// What names an occupant of a sealed slot outside its owner: the slot and
/// its count, with no seal. A platform's accessibility id, an agent's handle
/// and an inspector's link carry it; the owner it was sent from resolves it
/// back to its id. Its packed value is `count << 32 | slot`, which keeps
/// [`DOMAIN_BIT`](super::DOMAIN_BIT) clear.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct SlotName {
    slot: u32,
    count: Count,
}

impl SlotName {
    /// The name of `count` at `slot`, or `None` when `slot` is past the
    /// sealed key's slot width.
    #[must_use]
    pub const fn new(slot: u32, count: Count) -> Option<Self> {
        if slot > LAST_SEALED_SLOT {
            return None;
        }
        Some(Self { slot, count })
    }

    /// The slot.
    #[must_use]
    pub const fn slot(self) -> u32 {
        self.slot
    }

    /// The occupant's count.
    #[must_use]
    pub const fn count(self) -> Count {
        self.count
    }

    /// `count << 32 | slot`.
    #[must_use]
    pub const fn as_u64(self) -> u64 {
        ((self.count.get() as u64) << 32) | self.slot as u64
    }

    /// The name whose [`Self::as_u64`] is `packed`, or `None` for a value no
    /// name has: a zero count, a count past [`Count::LAST`] (which a value
    /// with [`DOMAIN_BIT`](super::DOMAIN_BIT) set is), or a slot past the
    /// sealed key's width.
    #[must_use]
    pub const fn from_u64(packed: u64) -> Option<Self> {
        let count = (packed >> 32) as u32;
        if count > Count::LAST.get() {
            return None;
        }
        let Some(count) = NonZeroU32::new(count) else {
            return None;
        };
        Self::new(packed as u32, Count(count))
    }
}

/// The next slot of a sealed ledger is past its key's slot width.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a sealed ledger holds at most 2^{SEALED_SLOT_BITS} slots")]
pub struct SlotsExhausted;

/// The step one release of a sealed slot commits, as
/// [`SealedGenSlots::peek`] minted it: neither `Copy` nor `Clone`, so it
/// commits once, and it carries the seal of the ledger that peeked it.
#[derive(Debug)]
pub struct SealedRelease {
    slot: u32,
    at: SealedCount,
    to: Count,
}

/// The slot counts of one arena of a sealed domain: the lease of its seal,
/// the seal in its place in a key, and a [`Count`] per slot.
///
/// It mints a fresh slot at the floor its lease was taken at plus one, steps
/// a slot by [`peek`](Self::peek) and [`commit`](Self::commit) as
/// [`GenSlots`](super::GenSlots) does, and resolves an id with
/// [`carries`](Self::carries). Each count it writes raises the floor its seal
/// returns with, so the next arena on the seal mints above it. It has no
/// `Drop` of its own: its lease returns the seal.
pub struct SealedGenSlots<T: SealedDomain> {
    /// The seal, shifted to its place in a key.
    seal_word: u64,
    counts: SlotCounter<Count>,
    lease: SealLease<T>,
}

impl<T: SealedDomain> fmt::Debug for SealedGenSlots<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SealedGenSlots")
            .field("seal", &self.lease.seal())
            .field("slots", &self.counts.len())
            .finish_non_exhaustive()
    }
}

impl<T: SealedDomain> SealedGenSlots<T> {
    /// A ledger on a seal of the domain's table.
    ///
    /// # Errors
    ///
    /// [`SealRefused`] when the table has no seal to lease.
    pub fn lease() -> Result<Self, SealRefused> {
        T::seals().take().map(Self::on_lease)
    }

    /// A ledger on a lease of a test's own table.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn on(lease: SealLease<T>) -> Self {
        Self::on_lease(lease)
    }

    fn on_lease(lease: SealLease<T>) -> Self {
        Self {
            seal_word: u64::from(lease.seal().get()) << SEAL_SHIFT,
            counts: SlotCounter::new(),
            lease,
        }
    }

    /// The [`ArenaSeal`] this ledger leased from its domain's table.
    #[inline]
    #[must_use]
    pub const fn arena_seal(&self) -> ArenaSeal {
        self.lease.seal()
    }

    fn seal(&self) -> u16 {
        self.lease.seal().get()
    }

    /// A new slot at the leased floor plus one.
    ///
    /// # Errors
    ///
    /// [`SlotsExhausted`] when the next slot is past the key's slot width.
    pub fn mint_fresh(&mut self) -> Result<GenId<T>, SlotsExhausted> {
        let slot = u32::try_from(self.counts.len())
            .ok()
            .filter(|&slot| slot <= LAST_SEALED_SLOT)
            .ok_or(SlotsExhausted)?;
        let first = self.lease.first_count();
        self.counts.push(first);
        self.lease.raise(first);
        Ok(GenId::sealed(self.seal(), first, slot))
    }

    /// Whether `id` names an occupied slot whose live count is `occupant`.
    ///
    /// `Some(count)` matches only when `id` carries this ledger's seal and
    /// `count`; `None` (a vacant or retired slot), a fixture id (seal 0) and an
    /// id of another seal match nothing
    /// (`[kani: holds_matches_only_the_live_occupant_of_this_seal]`).
    #[inline]
    #[must_use]
    pub fn holds(&self, occupant: Option<Count>, id: GenId<T>) -> bool {
        holds_under_seal(self.seal_word, occupant, id.word())
    }

    /// Whether the slot `id` names carries `id`'s seal and count: the compare
    /// of [`Self::holds`] against the count this ledger stores, for an arena
    /// that keeps no header of its own.
    #[inline]
    #[must_use]
    pub fn carries(&self, id: GenId<T>) -> bool {
        let slot = (id.word() & SEALED_SLOT_MASK) as u32;
        self.holds(self.counts.get(slot), id)
    }

    /// The count `id` carries under this ledger's seal, read from the id
    /// alone. For an id of this ledger it is the id's count, at least 1. The
    /// XOR clears this ledger's seal from the id's word and leaves a bit above
    /// the count for any other seal, seal 0 of a fixture id among them, so for
    /// such an id the value is above [`Count::LAST`] and never 0
    /// (`[kani: holds_matches_only_the_live_occupant_of_this_seal]`).
    #[inline]
    #[must_use]
    pub fn count_of(&self, id: GenId<T>) -> u64 {
        count_under_seal(self.seal_word, id.word())
    }

    /// The id of `slot` at the count the ledger carries for it, or `None`
    /// past the ledger's end.
    #[must_use]
    pub fn id_at(&self, slot: u32) -> Option<GenId<T>> {
        let count = self.counts.get(slot)?;
        Some(GenId::sealed(self.seal(), count, slot))
    }

    /// The step a release of `slot` commits, peeked before the release runs
    /// user code. `None` past the ledger's end, and at [`Count::LAST`]: the
    /// slot closes then, and every id of it keeps refusing.
    #[must_use]
    pub fn peek(&self, slot: u32) -> Option<SealedRelease> {
        let (at, to) = self.counts.peek(slot)?;
        Some(SealedRelease {
            slot,
            at: SealedCount::new(self.seal(), at),
            to,
        })
    }

    /// Applies a peeked step and raises the floor the seal returns with.
    ///
    /// # Panics
    ///
    /// In every build, before it writes, when `release` was not peeked from
    /// this ledger's slot at the count it carries now: a step of another
    /// ledger carries another seal or a count no slot of this one stores.
    pub fn commit(&mut self, release: SealedRelease) {
        let seal = self.seal();
        let live = self.counts.slot_mut(release.slot);
        assert!(
            SealedCount::new(seal, *live) == release.at,
            "BUG: a sealed step commits only into the ledger and the slot count that peeked it"
        );
        *live = release.to;
        self.lease.raise(release.to);
    }

    /// How many slots the ledger carries.
    #[must_use]
    pub fn slot_count(&self) -> usize {
        self.counts.len()
    }

    /// The id `name` names in this ledger: `name`'s slot carries its count.
    /// It reads the ledger alone; whether the slot is occupied is its
    /// arena's to say.
    #[must_use]
    pub fn named(&self, name: SlotName) -> Option<GenId<T>> {
        (self.counts.get(name.slot()) == Some(name.count()))
            .then(|| GenId::sealed(self.seal(), name.count(), name.slot()))
    }

    /// Writes `count` for `slot`, for a test that reaches a slot's last count
    /// without reciting its releases. Slots the ledger grows by carry the
    /// fresh first count.
    ///
    /// # Panics
    ///
    /// When `count` is at or below the floor the lease was taken at, which an
    /// earlier arena on the seal may have minted.
    #[cfg(any(test, feature = "testing"))]
    pub fn seed_count(&mut self, slot: u32, count: Count) {
        assert!(
            count.get() > self.lease.taken_at(),
            "a seeded count {count} is at or below the floor {} the seal was leased at, \
             which an earlier arena on the seal may have minted",
            self.lease.taken_at()
        );
        let first = self.lease.first_count();
        if slot as usize >= self.counts.len() {
            self.lease.raise(first);
        }
        self.counts.seed(slot, count, first);
        self.lease.raise(count);
    }
}

/// Pure 64-bit count extraction under `seal_word` (`seal << SEAL_SHIFT`).
#[inline]
const fn count_under_seal(seal_word: u64, id_word: u64) -> u64 {
    (id_word ^ seal_word) >> SEALED_SLOT_BITS
}

/// Pure 64-bit occupancy match under `seal_word`: `None` lowers to `0` through
/// [`Count`]'s `NonZeroU32` niche, so one integer compare rejects vacant slots,
/// retired slots, fixture ids and ids of every other seal.
#[inline]
const fn holds_under_seal(seal_word: u64, occupant: Option<Count>, id_word: u64) -> bool {
    let stored = match occupant {
        Some(count) => count.get() as u64,
        None => 0,
    };
    stored == count_under_seal(seal_word, id_word)
}
