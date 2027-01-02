//! Exhaustive 64-bit bit-vector proofs for sealed keys, [`SlotName`] and
//! [`SealedGenSlots::holds`], checked by `cargo kani -p flui-foundation`.

use std::num::NonZeroU32;

use super::{
    Count, LAST_SEAL, LAST_SEALED_SLOT, SEAL_SHIFT, SealedCount, SlotName, count_under_seal,
    holds_under_seal,
};
use crate::generation::DOMAIN_BIT;
use crate::id::GenId;
use crate::markers::Render;

fn any_count() -> Count {
    let raw: u32 = kani::any();
    kani::assume(raw >= 1 && raw <= Count::LAST.get());
    Count::try_from(NonZeroU32::new(raw).expect("non-zero")).expect("within count width")
}

/// Across every valid ledger seal (`1..=LAST_SEAL`), optional occupant (`None` or
/// `1..=Count::LAST`), and candidate `RenderId` (minted under any seal or built as a
/// seal-0 fixture), `holds_under_seal` accepts if and only if the slot is occupied at
/// the id's exact count and the id carries the ledger's exact seal.
#[kani::proof]
fn holds_matches_only_the_live_occupant_of_this_seal() {
    let ledger_seal: u16 = kani::any();
    kani::assume(ledger_seal >= 1 && ledger_seal <= LAST_SEAL);
    let seal_word = u64::from(ledger_seal) << SEAL_SHIFT;

    let occupant: Option<Count> = if kani::any() { Some(any_count()) } else { None };

    let id_seal: u16 = kani::any();
    kani::assume(id_seal <= LAST_SEAL);
    let id_count = any_count();
    let id_slot: u32 = kani::any();
    kani::assume(id_slot <= LAST_SEALED_SLOT);

    let id: GenId<Render> = if id_seal == 0 {
        GenId::fixture(id_slot, id_count)
    } else {
        GenId::sealed(id_seal, id_count, id_slot)
    };

    let extracted = count_under_seal(seal_word, id.word());
    if id_seal == ledger_seal {
        assert!(extracted == u64::from(id_count.get()));
    } else {
        assert!(extracted > u64::from(Count::LAST.get()));
        assert!(extracted != 0);
    }

    let matched = holds_under_seal(seal_word, occupant, id.word());
    let expected = id_seal == ledger_seal && occupant == Some(id_count);
    assert!(matched == expected);
}

/// Across all `2^64` packed words, `SlotName::from_u64` accepts iff `DOMAIN_BIT` is
/// clear, the upper 32 bits name a valid `Count` (`1..=Count::LAST`), and the lower 32
/// bits fit in `SEALED_SLOT_BITS`; every accepted word round-trips through `as_u64`.
#[kani::proof]
fn slot_name_roundtrips_and_refuses_every_invalid_word() {
    let raw: u64 = kani::any();
    let decoded = SlotName::from_u64(raw);

    let upper = (raw >> 32) as u32;
    let lower = raw as u32;
    let valid = (raw & DOMAIN_BIT) == 0
        && upper >= 1
        && upper <= Count::LAST.get()
        && lower <= LAST_SEALED_SLOT;

    assert!(decoded.is_some() == valid);
    if let Some(name) = decoded {
        assert!(name.as_u64() == raw);
        assert!(name.slot() == lower);
        assert!(name.count().get() == upper);
    }
}

/// Packing a `(seal, count)` into `SealedCount` and attaching or replacing a 16-bit
/// table tag preserves all three fields without bit collision across their full widths.
#[kani::proof]
fn tagged_sealed_count_preserves_seal_count_and_tag() {
    let seal: u16 = kani::any();
    kani::assume(seal <= LAST_SEAL);
    let count = any_count();
    let tag1: u16 = kani::any();
    let tag2: u16 = kani::any();

    let base = SealedCount::new(seal, count);
    assert!(base.seal() == u64::from(seal));
    assert!(base.count() == u64::from(count.get()));

    let tagged = base.tagged(tag1);
    assert!(tagged.sealed_count() == base);
    assert!(tagged.tag() == tag1);

    let retagged = tagged.with_tag(tag2);
    assert!(retagged.sealed_count() == base);
    assert!(retagged.tag() == tag2);
}
