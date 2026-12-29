//! Slot-addressed side tables: membership by full key, clears that cost what
//! they hold.

use std::num::NonZeroU32;

use flui_foundation::generation::Generation;
use flui_foundation::panic::catch;
use flui_foundation::{ElementId, RenderId, SlotIndex, SlotSet};

fn gen_of(raw: u32) -> Generation {
    Generation::try_from(NonZeroU32::new(raw).expect("non-zero")).expect("below the reserved bit")
}

#[test]
fn a_reused_slot_is_not_a_member_under_its_old_generation() {
    let mut set = SlotSet::<ElementId>::new();
    let old = ElementId::new_gen(7, gen_of(1));
    let reused = ElementId::new_gen(7, gen_of(2));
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
    let other = ElementId::new_gen(3, gen_of(1));
    let old = ElementId::new_gen(7, gen_of(1));
    let reused = ElementId::new_gen(7, gen_of(2));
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
    let stale = RenderId::new_gen(
        first.index(),
        first.generation().next().expect("a later generation"),
    );
    assert_eq!(
        index.swap_remove(&mut entries, stale, |e| *e),
        None,
        "another generation"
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
fn a_set_keeps_its_room_up_to_the_members_asked_for() {
    for (members, stays) in [(3, true), (4, true), (5, false)] {
        let mut set = SlotSet::<RenderId>::new();
        for id in (1..=members).map(RenderId::new) {
            set.insert(id);
        }
        let room = set.as_slice().as_ptr();
        set.clear_keeping(4);
        assert!(set.is_empty(), "{members} members");
        assert!(!set.contains(RenderId::new(1)), "{members} members");
        assert_eq!(set.as_slice().as_ptr() == room, stays, "{members} members");
        assert!(set.insert(RenderId::new(1)), "{members} members");
    }
}
