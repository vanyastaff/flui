//! `Generation` and `GenSlots` — the slot generation policy (the packed
//! keys' ABA contract).

use flui_foundation::generation::GenSlots;
use std::num::NonZeroU32;

use flui_foundation::generation::{
    Count, DOMAIN_BIT, Generation, ReservedGenerationBit, SEALED_SLOT_BITS, SlotName,
};
use flui_foundation::{ElementId, PresentationId, RenderId};

/// The ledger's carry of `slot`, as the packed value.
fn carry(slots: &GenSlots, slot: u32) -> u32 {
    slots
        .generation(slot)
        .map(Generation::as_u32)
        .expect("the slot is in the bookkeeping")
}

#[test]
fn a_fresh_slot_starts_at_its_first_generation() {
    let mut slots = GenSlots::new();
    let first = slots.mint_fresh();
    assert_eq!(carry(&slots, 0), 1, "a fresh slot starts at its first");
    assert!(!first.is_last());
    assert!(
        first.next().is_some(),
        "a first generation has a release step"
    );
    assert_eq!(
        Generation::FIRST.as_nonzero().get(),
        1,
        "the first generation packs the value one"
    );
}

#[test]
fn a_recycled_slot_steps_to_the_generation_it_mints_next() {
    let mut slots = GenSlots::new();
    slots.mint_fresh();
    let minted = slots.mint_recycled(0);
    assert_eq!(minted.as_u32(), 2, "the recycled slot steps past its carry");
    assert_eq!(carry(&slots, 0), 2, "the ledger carries the committed step");
    // A handle that carried the slot's previous occupant no longer matches.
    assert_ne!(slots.generation(0), Some(Generation::FIRST));
}

#[test]
fn an_exhausted_slot_has_no_release_step_and_closes_forever() {
    let mut slots = GenSlots::new();
    slots.seed_generation(3, Generation::LAST.as_u32());
    assert!(
        slots.generation(3).is_some_and(Generation::is_last),
        "the seeded terminal generation is the slot's carry"
    );
    assert_eq!(
        slots.peek(3),
        None,
        "a slot at its last generation has no release to commit"
    );
    let mut slots = slots.clone();
    let refused = flui_foundation::panic::catch(|| {
        slots.mint_recycled(3);
    });
    assert!(
        refused.is_err(),
        "a closed slot is never claimed from circulation"
    );
    assert_eq!(
        slots.generation(3).map(Generation::as_u32),
        Some(Generation::LAST.as_u32()),
        "the closed slot keeps its final generation"
    );
}

#[test]
fn a_release_commit_applies_only_what_its_peek_minted() {
    let mut slots = GenSlots::new();
    let fresh = slots.mint_fresh();
    let release = slots.peek(0).expect("a fresh slot has a release step");
    slots.commit(release);
    assert_eq!(
        carry(&slots, 0),
        fresh.as_u32() + 1,
        "the commit applied the peeked step"
    );
    // A handle that carried the released occupant's generation no longer
    // matches the slot's live carry.
    let live = slots.generation(0).expect("a committed slot stays carried");
    assert_ne!(live, fresh);
}

#[test]
fn slots_the_bookkeeping_does_not_carry_yet_grow_in_as_fresh_firsts() {
    let mut slots = GenSlots::new();
    slots.seed_generation(2, 7);
    assert_eq!(carry(&slots, 2), 7);
    assert_eq!(carry(&slots, 0), 1, "the slots in between grow as fresh");
    assert_eq!(carry(&slots, 1), 1);
    assert_eq!(
        slots.generation(3),
        None,
        "the ledger carries exactly the slots it grew to"
    );
}

#[test]
fn the_last_generation_stops_below_the_reserved_domain_bit() {
    assert_eq!(Generation::LAST.as_u32(), 0x7FFF_FFFF);
    assert!(Generation::LAST.is_last());
    assert_eq!(Generation::LAST.next(), None, "no step past the last");
    let before_last = Generation::try_from(
        NonZeroU32::new(Generation::LAST.as_u32() - 1).expect("the value is non-zero"),
    )
    .expect("the generation before the last is admitted");
    assert!(!before_last.is_last());
    assert_eq!(before_last.next(), Some(Generation::LAST));

    let mut slots = GenSlots::new();
    slots.seed_generation(0, Generation::LAST.as_u32() - 1);
    assert_eq!(
        slots.mint_recycled(0),
        Generation::LAST,
        "the last recycle reaches LAST"
    );
    assert_eq!(slots.peek(0), None, "a slot at LAST closes at its release");
}

#[test]
fn a_raw_generation_that_sets_the_reserved_bit_is_refused() {
    let cases = [
        (Generation::LAST.as_u32(), true),
        (Generation::LAST.as_u32() + 1, false),
        (u32::MAX, false),
        (1, true),
    ];
    for (raw, admitted) in cases {
        let raw = NonZeroU32::new(raw).expect("the case is non-zero");
        let answer = Generation::try_from(raw);
        assert_eq!(answer.is_ok(), admitted, "raw generation {raw}");
        if !admitted {
            assert_eq!(answer, Err(ReservedGenerationBit(raw)));
        }
    }
}

#[test]
fn a_packed_key_never_carries_or_decodes_the_reserved_domain_bit() {
    let render = RenderId::fixture((1 << SEALED_SLOT_BITS) - 1, Count::LAST);
    let name = render.name();
    assert_eq!(name.as_u64() & DOMAIN_BIT, 0);
    assert_eq!(SlotName::from_u64(name.as_u64()), Some(name));
    assert_eq!(name.count(), Count::LAST);
    let element = ElementId::fixture((1 << SEALED_SLOT_BITS) - 1, Count::LAST);
    let element_name = element.name();
    assert_eq!(element_name.as_u64() & DOMAIN_BIT, 0);
    assert_eq!(
        SlotName::from_u64(element_name.as_u64()),
        Some(element_name)
    );
    assert_eq!(element_name.count(), Count::LAST);
    let presentation = PresentationId::new_gen(u32::MAX, Generation::LAST);
    assert_eq!(
        PresentationId::from_u64(presentation.as_u64()),
        Some(presentation)
    );

    assert_eq!(SlotName::from_u64(name.as_u64() | DOMAIN_BIT), None);
    assert_eq!(
        PresentationId::from_u64(presentation.as_u64() | DOMAIN_BIT),
        None
    );
    assert_eq!(
        SlotName::from_u64(DOMAIN_BIT | 1),
        None,
        "the domain bit alone is no count either"
    );
}

// ---------------------------------------------------------------------------
// The sealed key, its ledger and the seal table (ADR-0565). Each test declares
// its own table, a `static` inside the test function, so no two tests share one.
// ---------------------------------------------------------------------------

use flui_foundation::generation::{
    COUNT_BITS, SPENT_FLOOR, SealLease, SealPool, SealRefused, SealedGenSlots, SlotsExhausted,
};
use flui_foundation::markers::Render;

type Ledger = SealedGenSlots<Render>;

fn ledger_on(table: &'static SealPool<Render>) -> Ledger {
    Ledger::on(table.lease().expect("the table has a free seal"))
}

/// Every seal of `table` still free, held as bare leases, so the next lease after a return
/// takes the seal that came back.
fn hold_every_free_seal(table: &'static SealPool<Render>) -> Vec<SealLease<Render>> {
    std::iter::from_fn(|| table.lease().ok()).collect()
}

fn count(raw: u32) -> Count {
    Count::try_from(NonZeroU32::new(raw).expect("a count is not zero")).expect("within its width")
}

/// The count a ledger's fresh slot carries, read through its name.
fn first_count(ledger: &mut Ledger) -> Count {
    ledger
        .mint_fresh()
        .expect("a fresh ledger has slots")
        .name()
        .count()
}

/// `ledger`'s seal returns, and the next lease of `table` takes it again.
fn on_the_same_seal(table: &'static SealPool<Render>, ledger: Ledger) -> Ledger {
    let held = hold_every_free_seal(table);
    drop(ledger);
    let next = ledger_on(table);
    drop(held);
    next
}

#[test]
fn two_sealed_ledgers_never_mint_one_key() {
    static TABLE: SealPool<Render> = SealPool::new();
    let mut a = ledger_on(&TABLE);
    let mut b = ledger_on(&TABLE);
    let mut minted = std::collections::BTreeSet::new();
    for ledger in [&mut a, &mut b] {
        for _ in 0..8 {
            let id = ledger.mint_fresh().expect("a ledger has slots");
            assert!(minted.insert(id), "{id:?} was minted twice");
        }
        for slot in 0..8 {
            let release = ledger.peek(slot).expect("a first count steps");
            ledger.commit(release);
            let id = ledger.id_at(slot).expect("the slot is carried");
            assert!(minted.insert(id), "{id:?} was minted twice");
        }
    }
    for slot in 0..8 {
        let a_id = a.id_at(slot).expect("carried");
        let b_id = b.id_at(slot).expect("carried");
        assert_eq!(a_id.index(), b_id.index());
        assert_eq!(a_id.name(), b_id.name(), "one slot and count");
        assert_ne!(a_id, b_id, "two seals");
        assert!(a.carries(a_id) && !a.carries(b_id));
        assert!(b.carries(b_id) && !b.carries(a_id));
    }
}

#[test]
fn a_later_ledger_on_one_seal_starts_above_every_count_of_the_earlier() {
    static TABLE: SealPool<Render> = SealPool::new();
    let mut first = ledger_on(&TABLE);
    let mut read = vec![first.mint_fresh().expect("a fresh slot")];
    for _ in 0..3 {
        let release = first.peek(0).expect("the slot steps");
        first.commit(release);
        read.push(first.id_at(0).expect("the slot is carried"));
    }
    let seal = read[0].seal();
    let mut second = on_the_same_seal(&TABLE, first);
    let minted = second.mint_fresh().expect("a fresh slot");
    assert_eq!(minted.seal(), seal, "the seal came back");
    for id in read {
        assert!(
            minted.name().count() > id.name().count(),
            "{minted:?} is above {id:?}"
        );
        assert!(
            !second.carries(id),
            "{id:?} names nothing in the later ledger"
        );
    }
}

#[test]
fn a_seal_returns_with_the_highest_count_written_for_a_slot() {
    // A ledger that only minted.
    {
        static TABLE: SealPool<Render> = SealPool::new();
        let mut ledger = ledger_on(&TABLE);
        for _ in 0..3 {
            ledger.mint_fresh().expect("a fresh slot");
        }
        let mut next = on_the_same_seal(&TABLE, ledger);
        assert_eq!(first_count(&mut next), count(2));
    }
    // A ledger whose last write was a commit with no read after it.
    {
        static TABLE: SealPool<Render> = SealPool::new();
        let mut ledger = ledger_on(&TABLE);
        ledger.mint_fresh().expect("a fresh slot");
        let release = ledger.peek(0).expect("the slot steps");
        ledger.commit(release);
        let mut next = on_the_same_seal(&TABLE, ledger);
        assert_eq!(first_count(&mut next), count(3));
    }
    // A ledger that seeded a count.
    {
        static TABLE: SealPool<Render> = SealPool::new();
        let mut ledger = ledger_on(&TABLE);
        ledger.seed_count(4, count(10));
        let mut next = on_the_same_seal(&TABLE, ledger);
        assert_eq!(first_count(&mut next), count(11));
    }
    // A lease no ledger wrote through returns the floor it was taken at.
    {
        static TABLE: SealPool<Render> = SealPool::new();
        let mut ledger = ledger_on(&TABLE);
        ledger.seed_count(0, count(6));
        let mut seeded = on_the_same_seal(&TABLE, ledger);
        assert_eq!(first_count(&mut seeded), count(7));
        let held = hold_every_free_seal(&TABLE);
        drop(seeded);
        let bare = TABLE.lease().expect("the seal came back");
        drop(bare);
        let mut next = ledger_on(&TABLE);
        drop(held);
        assert_eq!(
            first_count(&mut next),
            count(8),
            "the bare lease returned the floor it was taken at"
        );
    }
}

#[test]
fn a_seal_returned_at_its_spent_floor_is_never_leased_again() {
    static TABLE: SealPool<Render> = SealPool::new();
    let mut ledger = ledger_on(&TABLE);
    ledger.seed_count(0, count(SPENT_FLOOR - 1));
    let mut next = on_the_same_seal(&TABLE, ledger);
    assert_eq!(
        first_count(&mut next),
        count(SPENT_FLOOR),
        "a seal returned below its spent floor is leased again, at the floor"
    );
    let spent_seal = next.id_at(0).and_then(RenderId::seal);
    let held = hold_every_free_seal(&TABLE);
    drop(next);
    assert_eq!(
        TABLE.lease().map(|_| ()),
        Err(SealRefused::AllLeased),
        "the seal returned at its spent floor is not leased again"
    );
    drop(held);
    let other = ledger_on(&TABLE).mint_fresh().expect("a fresh slot").seal();
    assert_ne!(other, spent_seal);
    // Every lease gives each slot at least `Count::LAST - SPENT_FLOOR + 1` ids.
    assert_eq!(Count::LAST.get() - SPENT_FLOOR + 1, 4_194_304);
}

#[test]
fn a_step_peeked_in_one_sealed_ledger_does_not_commit_into_another() {
    static TABLE: SealPool<Render> = SealPool::new();
    let mut a = ledger_on(&TABLE);
    let mut b = ledger_on(&TABLE);
    a.mint_fresh().expect("a fresh slot");
    b.mint_fresh().expect("a fresh slot");
    let before = b.id_at(0);
    let step = a.peek(0).expect("the slot steps");
    let refused = flui_foundation::panic::catch(|| b.commit(step));
    assert!(refused.is_err(), "a step of another ledger panics");
    assert_eq!(b.id_at(0), before, "the slot keeps its count");

    // A step kept from a dropped ledger, committed into the next ledger on its seal.
    let kept = a.peek(0).expect("the slot steps");
    let mut later = on_the_same_seal(&TABLE, a);
    later.mint_fresh().expect("a fresh slot");
    let before = later.id_at(0);
    let refused = flui_foundation::panic::catch(|| later.commit(kept));
    assert!(refused.is_err(), "a step of an earlier arena panics");
    assert_eq!(later.id_at(0), before, "the slot keeps its count");
}

#[test]
fn a_seeded_count_at_or_below_the_leased_floor_is_refused() {
    static TABLE: SealPool<Render> = SealPool::new();
    let mut ledger = ledger_on(&TABLE);
    ledger.seed_count(0, count(5));
    let mut next = on_the_same_seal(&TABLE, ledger);
    for refused in [3, 5] {
        let seeded = flui_foundation::panic::catch(|| {
            next.seed_count(0, count(refused));
        });
        assert!(
            seeded.is_err(),
            "count {refused} is at or below the floor 5"
        );
    }
    next.seed_count(0, count(6));
    assert_eq!(next.id_at(0).map(|id| id.name().count()), Some(count(6)));
}

#[test]
fn a_sealed_id_prints_its_seal_apart_from_its_slot_and_count() {
    static TABLE: SealPool<Render> = SealPool::new();
    let _first = ledger_on(&TABLE);
    let _second = ledger_on(&TABLE);
    let mut third = ledger_on(&TABLE);
    let id = third.mint_fresh().expect("a fresh slot");
    assert_eq!(format!("{id:?}"), "GenId<Render>(index=0, seal=3, count=1)");
    assert_eq!(id.to_string(), "Render(0:1@3)");
    let fixture = RenderId::fixture(4, count(2));
    assert_eq!(
        format!("{fixture:?}"),
        "GenId<Render>(index=4, seal=0, count=2)"
    );
    assert_eq!(fixture.to_string(), "Render(4:2@0)");
}

#[test]
fn the_lowest_floor_is_leased_first_then_the_lowest_seal() {
    static TABLE: SealPool<Render> = SealPool::new();
    let mut a = ledger_on(&TABLE);
    let mut b = ledger_on(&TABLE);
    let mut c = ledger_on(&TABLE);
    let mut d = ledger_on(&TABLE);
    a.seed_count(0, count(5));
    b.seed_count(0, count(3));
    c.seed_count(0, count(3));
    d.seed_count(0, count(1));
    let seals = [&a, &b, &c, &d].map(|ledger| ledger.id_at(0).and_then(RenderId::seal));
    let held = hold_every_free_seal(&TABLE);
    drop((a, b, c, d));
    let mut kept = Vec::new();
    let order: Vec<_> = (0..4)
        .map(|_| {
            let mut ledger = ledger_on(&TABLE);
            let id = ledger.mint_fresh().expect("a fresh slot");
            kept.push(ledger);
            (id.seal(), id.name().count())
        })
        .collect();
    drop(held);
    assert_eq!(
        order,
        [
            (seals[3], count(2)),
            (seals[1], count(4)),
            (seals[2], count(4)),
            (seals[0], count(6)),
        ],
        "floor 1, then the two at floor 3 by seal, then floor 5"
    );
    assert_eq!(kept.len(), 4, "the four ledgers stay leased until the end");
}

#[test]
fn a_sealed_slot_closes_at_its_seals_last_count() {
    static TABLE: SealPool<Render> = SealPool::new();
    let mut ledger = ledger_on(&TABLE);
    ledger.mint_fresh().expect("a fresh slot");
    ledger.seed_count(0, Count::LAST);
    let last = ledger.id_at(0).expect("the slot is carried");
    assert_eq!(last.name().count(), Count::LAST);
    assert!(ledger.peek(0).is_none(), "the last count has no step");
    assert!(ledger.carries(last), "its last id still matches the ledger");
    assert_eq!(Count::LAST.next(), None);
}

#[test]
fn the_lease_after_the_last_seal_is_refused_as_all_leased() {
    static TABLE: SealPool<Render> = SealPool::new();
    let held = hold_every_free_seal(&TABLE);
    assert_eq!(held.len(), 4095, "a table leases 4095 seals");
    assert_eq!(TABLE.lease().map(|_| ()), Err(SealRefused::AllLeased));
    drop(held);
    assert!(TABLE.lease().is_ok(), "a returned seal is leased again");
}

#[test]
fn a_table_of_spent_seals_refuses_as_all_spent() {
    static TABLE: SealPool<Render> = SealPool::new();
    let mut ledgers = Vec::new();
    while let Ok(lease) = TABLE.lease() {
        let mut ledger = Ledger::on(lease);
        ledger.seed_count(0, count(SPENT_FLOOR));
        ledgers.push(ledger);
    }
    assert_eq!(ledgers.len(), 4095);
    drop(ledgers);
    assert_eq!(TABLE.lease().map(|_| ()), Err(SealRefused::AllSpent));
}

#[test]
fn a_leaked_ledger_keeps_its_seal_leased() {
    static TABLE: SealPool<Render> = SealPool::new();
    let mut leaked = ledger_on(&TABLE);
    let leaked_seal = leaked.mint_fresh().expect("a fresh slot").seal();
    #[expect(
        clippy::mem_forget,
        reason = "the test leaks a ledger on purpose (ADR-0565 §7)"
    )]
    std::mem::forget(leaked);
    let held = hold_every_free_seal(&TABLE);
    assert_eq!(
        held.len(),
        4094,
        "the leaked seal is not among the free ones"
    );
    assert_eq!(TABLE.lease().map(|_| ()), Err(SealRefused::AllLeased));
    drop(held);
    let next = ledger_on(&TABLE).mint_fresh().expect("a fresh slot").seal();
    assert_ne!(next, leaked_seal);
}

#[test]
fn leases_taken_on_many_threads_are_distinct() {
    static TABLE: SealPool<Render> = SealPool::new();
    let mut held_on = Vec::new();
    let leases: Vec<Vec<SealLease<Render>>> = std::thread::scope(|scope| {
        #[expect(
            clippy::needless_collect,
            reason = "every thread is spawned before the first join"
        )]
        let threads: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    (0..500)
                        .map(|_| TABLE.lease().expect("4000 leases fit the table"))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|thread| thread.join().expect("a leasing thread does not panic"))
            .collect()
    });
    let ledgers: Vec<Ledger> = leases.into_iter().flatten().map(Ledger::on).collect();
    let mut seals = Vec::with_capacity(ledgers.len());
    for mut ledger in ledgers {
        seals.push(ledger.mint_fresh().expect("a fresh slot").seal());
        // Kept leased, so no later lease of this test takes the seal again.
        held_on.push(ledger);
    }
    assert_eq!(seals.len(), 4000);
    for (index, seal) in seals.iter().enumerate() {
        assert!(seal.is_some(), "a leased seal is not 0");
        assert!(!seals[..index].contains(seal), "{seal:?} was leased twice");
    }
    assert_eq!(
        held_on.len(),
        4000,
        "every ledger stays leased until the end"
    );
}

#[test]
fn a_fixture_id_names_no_slot_of_a_sealed_ledger() {
    static TABLE: SealPool<Render> = SealPool::new();
    let mut ledger = ledger_on(&TABLE);
    let minted = ledger.mint_fresh().expect("a fresh slot");
    let fixture = RenderId::fixture(0, Count::FIRST);
    assert_eq!(fixture.seal(), None);
    assert_eq!(fixture.name(), minted.name(), "one slot and count");
    assert!(!ledger.carries(fixture), "seal 0 is no ledger's seal");
    assert_eq!(RenderId::new(1), fixture, "`new` builds the same fixture");
    assert_eq!(ledger.named(fixture.name()), Some(minted));
}

#[test]
fn the_count_an_id_carries_under_a_ledger_is_its_own_or_above_every_count() {
    static TABLE: SealPool<Render> = SealPool::new();
    let mut a = ledger_on(&TABLE);
    let mut b = ledger_on(&TABLE);
    let a_first = a.mint_fresh().expect("a fresh slot");
    let b_first = b.mint_fresh().expect("a fresh slot");
    let release = a.peek(0).expect("a first count steps");
    a.commit(release);
    let a_next = a.id_at(0).expect("the slot is carried");
    assert_eq!(a.count_of(a_first), u64::from(Count::FIRST.get()));
    assert_eq!(a.count_of(a_next), u64::from(a_next.name().count().get()));
    let last = u64::from(Count::LAST.get());
    for (id, what) in [
        (b_first, "another seal"),
        (RenderId::fixture(0, Count::FIRST), "seal 0"),
        (
            RenderId::fixture(0, Count::LAST),
            "seal 0 at the last count",
        ),
    ] {
        let value = a.count_of(id);
        assert!(
            value > last,
            "{what} compares above every count, got {value}"
        );
        assert_ne!(value, 0, "{what} is never 0");
    }
    assert_ne!(b.count_of(a_first), u64::from(a_first.name().count().get()));
}

#[test]
fn a_ledger_refuses_the_slot_past_its_width() {
    static TABLE: SealPool<Render> = SealPool::new();
    let mut ledger = ledger_on(&TABLE);
    let last = (1 << SEALED_SLOT_BITS) - 1;
    ledger.seed_count(last, Count::FIRST.next().expect("a second count"));
    assert_eq!(ledger.slot_count(), 1 << SEALED_SLOT_BITS);
    assert_eq!(ledger.mint_fresh(), Err(SlotsExhausted));
    assert_eq!(
        ledger.slot_count(),
        1 << SEALED_SLOT_BITS,
        "a refusal grows nothing"
    );
    let past = flui_foundation::panic::catch(|| RenderId::fixture(last + 1, Count::FIRST));
    assert!(past.is_err(), "a fixture past the slot width panics");
    assert_eq!(SlotName::new(last + 1, Count::FIRST), None);
}

#[test]
fn a_count_refuses_a_value_past_its_width() {
    let last = (1 << COUNT_BITS) - 1;
    assert_eq!(Count::LAST.get(), last);
    assert_eq!(count(last), Count::LAST);
    let past = NonZeroU32::new(last + 1).expect("not zero");
    assert!(Count::try_from(past).is_err());
    assert_eq!(Count::FIRST.get(), 1);
    assert_eq!(Count::LAST.next(), None);
    assert_eq!(SlotName::from_u64(u64::from(last + 1) << 32), None);
}

#[test]
fn a_tagged_sealed_count_gives_back_its_count_and_its_tag() {
    let id = RenderId::fixture(9, Count::LAST);
    let tagged = id.sealed_count().tagged(0xBEEF);
    assert_eq!(tagged.sealed_count(), id.sealed_count());
    assert_eq!(tagged.tag(), 0xBEEF);
    let retagged = tagged.with_tag(3);
    assert_eq!(retagged.tag(), 3);
    assert_eq!(retagged.sealed_count(), id.sealed_count());
    assert_ne!(
        RenderId::fixture(9, count(2)).sealed_count(),
        id.sealed_count()
    );
}

/// `SealedGenSlots::holds` accepts an occupied header only when both seal and count match;
/// an unoccupied header (`None`), a stale count, a fixture id and an id of another seal all miss.
///
/// Red-check: ignore the seal word when comparing the occupant's count.
/// ```diff
/// src/generation/sealed.rs
/// -    (id_word ^ seal_word) >> SEALED_SLOT_BITS
/// +    (id_word & ((1 << super::SEAL_SHIFT) - 1)) >> SEALED_SLOT_BITS
/// ```
#[test]
fn holds_accepts_only_an_occupied_header_of_its_own_seal_and_count() {
    static TABLE: SealPool<Render> = SealPool::new();
    let mut a = ledger_on(&TABLE);
    let mut b = ledger_on(&TABLE);
    let minted = a.mint_fresh().expect("a fresh slot");
    let foreign = b.mint_fresh().expect("a fresh slot on another seal");
    let fixture = RenderId::fixture(minted.index(), minted.name().count());
    let live_count = minted.name().count();
    let next_count = live_count.next().expect("a second count");

    assert!(a.holds(Some(live_count), minted));
    assert!(!a.holds(None, minted), "a vacant or retired header misses");
    assert!(!a.holds(Some(next_count), minted), "a stale count misses");
    assert!(
        !a.holds(Some(foreign.name().count()), foreign),
        "another seal misses"
    );
    assert!(!a.holds(Some(live_count), fixture), "seal 0 misses");
}
