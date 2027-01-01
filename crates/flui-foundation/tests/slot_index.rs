//! Slot-addressed side tables: membership by full key, clears that cost what
//! they hold.

use std::num::NonZeroU32;

use flui_foundation::generation::Count;
use flui_foundation::panic::catch;
use flui_foundation::{ElementId, RenderId, SlotIndex, SlotSet};

fn count_of(raw: u32) -> Count {
    Count::try_from(NonZeroU32::new(raw).expect("non-zero")).expect("below the sealed count width")
}

#[test]
fn a_reused_slot_is_not_a_member_under_its_old_generation() {
    let mut set = SlotSet::<ElementId>::new();
    let old = ElementId::fixture(7, count_of(1));
    let reused = ElementId::fixture(7, count_of(2));
    assert!(set.insert(old));
    assert!(set.contains(old));
    assert!(!set.contains(reused), "the slot alone is not the identity");
    assert!(!set.remove(reused));
    assert!(set.contains(old));
}

#[test]
fn insert_is_idempotent_and_clear_forgets_every_member() {
    let mut set = SlotSet::<RenderId>::new();
    let ids: Vec<RenderId> = (1..=5).map(RenderId::new).collect();
    for &id in &ids {
        assert!(set.insert(id));
        assert!(!set.insert(id), "{id:?} is already a member");
    }
    assert_eq!(set.as_slice(), ids.as_slice());
    set.clear();
    assert!(set.is_empty());
    for &id in &ids {
        assert!(!set.contains(id), "{id:?} survived the clear");
        assert!(set.insert(id), "{id:?} is insertable again");
    }
}

#[test]
fn remove_moves_the_last_member_and_keeps_it_findable() {
    let mut set = SlotSet::<RenderId>::new();
    let [a, b, c] = [1, 2, 3].map(RenderId::new);
    for id in [a, b, c] {
        set.insert(id);
    }
    assert!(set.remove(a));
    assert_eq!(set.as_slice(), &[c, b]);
    assert!(set.contains(b) && set.contains(c) && !set.contains(a));
    assert!(set.remove(c));
    assert_eq!(set.as_slice(), &[b]);
}

#[test]
fn an_index_confirms_the_entry_after_a_reorder() {
    let mut entries: Vec<RenderId> = [3, 1, 2].map(RenderId::new).to_vec();
    let mut index = SlotIndex::<RenderId>::default();
    index.reindex(entries.iter().copied());
    entries.sort();
    // Not yet reindexed: a stale position never answers with a neighbour.
    for &id in &entries {
        if let Some(position) = index.find(&entries, id, |e| *e) {
            assert_eq!(entries[position], id);
        }
    }
    index.reindex(entries.iter().copied());
    for (position, &id) in entries.iter().enumerate() {
        assert_eq!(index.find(&entries, id, |e| *e), Some(position));
    }
}

#[test]
fn a_newer_generation_replaces_the_stale_member_of_its_slot() {
    let mut set = SlotSet::<ElementId>::new();
    let other = ElementId::fixture(3, count_of(1));
    let old = ElementId::fixture(7, count_of(1));
    let reused = ElementId::fixture(7, count_of(2));
    set.insert(other);
    set.insert(old);
    assert!(set.insert(reused), "the reused slot's key is new");
    assert_eq!(set.as_slice(), &[other, reused], "one key per slot");
    assert!(!set.contains(old));
    assert!(set.remove(reused));
    assert_eq!(set.as_slice(), &[other], "nothing left behind unreachable");
}

#[test]
fn a_panicking_retain_predicate_leaves_every_entry_findable() {
    let mut entries: Vec<RenderId> = (1..=6).map(RenderId::new).collect();
    let mut index = SlotIndex::<RenderId>::default();
    index.reindex(entries.iter().copied());
    let caught = catch(|| {
        index.retain(
            &mut entries,
            |e| *e,
            |e| {
                assert_ne!(*e, RenderId::new(5), "the predicate panics");
                [2, 4, 6].map(RenderId::new).contains(e)
            },
        );
    });
    assert!(caught.is_err(), "the panic is contained");
    let mut held = entries.clone();
    held.sort();
    assert_eq!(
        held,
        (1..=6).map(RenderId::new).collect::<Vec<_>>(),
        "nothing dropped"
    );
    for (position, &id) in entries.iter().enumerate() {
        assert_eq!(index.find(&entries, id, |e| *e), Some(position), "{id:?}");
    }
    index.retain(
        &mut entries,
        |e| *e,
        |e| [2, 4, 6].map(RenderId::new).contains(e),
    );
    assert_eq!(entries, [2, 4, 6].map(RenderId::new));
    for (position, &id) in entries.iter().enumerate() {
        assert_eq!(index.find(&entries, id, |e| *e), Some(position));
    }
    assert_eq!(index.find(&entries, RenderId::new(1), |e| *e), None);
}

#[test]
fn a_panicking_key_read_during_retain_moves_nothing() {
    let mut entries: Vec<RenderId> = [1, 2].map(RenderId::new).to_vec();
    let mut index = SlotIndex::<RenderId>::default();
    index.reindex(entries.iter().copied());
    let caught = catch(|| {
        index.retain(
            &mut entries,
            |_| panic!("the key reader panics"),
            |e| *e == RenderId::new(2),
        );
    });
    assert!(caught.is_err(), "the panic is contained");
    assert_eq!(entries, [1, 2].map(RenderId::new));
    for (position, &id) in entries.iter().enumerate() {
        assert_eq!(index.find(&entries, id, |e| *e), Some(position), "{id:?}");
    }
}

#[test]
fn swap_remove_moves_the_last_entry_and_keeps_the_index_in_step() {
    let mut entries: Vec<RenderId> = (1..=4).map(RenderId::new).collect();
    let mut index = SlotIndex::<RenderId>::default();
    index.reindex(entries.iter().copied());
    let [first, .., last] = [1, 2, 3, 4].map(RenderId::new);
    let stale = RenderId::fixture(
        first.index(),
        first.name().count().next().expect("a later count"),
    );
    assert_eq!(
        index.swap_remove(&mut entries, stale, |e| *e),
        None,
        "another count"
    );
    assert_eq!(index.swap_remove(&mut entries, first, |e| *e), Some(first));
    assert_eq!(entries, [4, 2, 3].map(RenderId::new));
    assert_eq!(
        index.swap_remove(&mut entries, first, |e| *e),
        None,
        "removed once"
    );
    assert_eq!(
        index.swap_remove(&mut entries, RenderId::new(3), |e| *e),
        Some(RenderId::new(3))
    );
    for (position, &id) in entries.iter().enumerate() {
        assert_eq!(index.find(&entries, id, |e| *e), Some(position), "{id:?}");
    }
    assert_eq!(index.find(&entries, last, |e| *e), Some(0));
}

#[test]
fn a_shrunk_index_keeps_every_listed_key_and_regrows() {
    let mut entries: Vec<RenderId> = Vec::new();
    let mut index = SlotIndex::<RenderId>::default();
    for raw in 1..=1_000 {
        let id = RenderId::new(raw);
        index.insert(id, entries.len());
        entries.push(id);
    }
    let grown = index.capacity();
    let first_three = [1, 2, 3].map(RenderId::new);
    index.retain(&mut entries, |id| *id, |id| first_three.contains(id));
    index.shrink();
    assert_eq!(
        index.capacity(),
        first_three[2].index() as usize + 1,
        "room past the highest listed slot is given back, of {grown} slots"
    );
    for &id in &entries {
        assert_eq!(
            index.find(&entries, id, |e| *e),
            entries.iter().position(|e| *e == id)
        );
    }
    let far = RenderId::new(900);
    assert_eq!(index.find(&entries, far, |e| *e), None);
    index.insert(far, entries.len());
    entries.push(far);
    assert_eq!(
        index.find(&entries, far, |e| *e),
        Some(3),
        "a later insert regrows it"
    );

    index.retain(&mut entries, |id| *id, |_| false);
    index.shrink();
    assert_eq!(
        index.capacity(),
        0,
        "an index that lists nothing keeps no room"
    );
}

#[test]
fn a_shrunk_slot_set_returns_to_linear_mode_and_regrows() {
    let mut set = SlotSet::<ElementId>::new();
    for offset in 0..100 {
        assert!(set.insert(ElementId::new(10_000 + offset)));
    }
    let grown = set.capacity();
    assert!(grown > 10_000, "dense index grew to the highest slot");

    // Remove down to 10 high-slot members (within the linear scan limit).
    for offset in 10..100 {
        assert!(set.remove(ElementId::new(10_000 + offset)));
    }
    set.shrink();
    assert_eq!(
        set.capacity(),
        10,
        "dense index is released when members fit in linear mode"
    );
    for offset in 0..10 {
        assert!(set.contains(ElementId::new(10_000 + offset)));
    }
    assert!(!set.contains(ElementId::new(10_050)));

    // Growing past the linear limit again re-indexes every member cleanly.
    for offset in 10..50 {
        assert!(set.insert(ElementId::new(10_000 + offset)));
    }
    assert_eq!(set.len(), 50);
    for offset in 0..50 {
        assert!(set.contains(ElementId::new(10_000 + offset)));
    }

    set.clear();
    set.shrink();
    assert_eq!(set.capacity(), 0, "an empty shrunk set keeps no room");
}

#[test]
fn a_shrunk_slot_set_above_the_linear_limit_keeps_every_member() {
    let mut set = SlotSet::<RenderId>::new();
    for raw in 1..=1_000 {
        assert!(set.insert(RenderId::new(raw)));
    }
    let grown = set.capacity();
    for raw in 101..=1_000 {
        assert!(set.remove(RenderId::new(raw)));
    }
    set.shrink();
    assert!(
        set.capacity() < grown,
        "room past the highest remaining slot is given back"
    );
    assert_eq!(set.len(), 100);
    for raw in 1..=100 {
        assert!(set.contains(RenderId::new(raw)));
    }
    for raw in 101..=1_000 {
        assert!(!set.contains(RenderId::new(raw)));
    }
}
