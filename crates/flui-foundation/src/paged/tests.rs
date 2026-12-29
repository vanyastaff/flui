//! `PagedVec` and `PagedSlab` through their public API, beside the `Vec` and the map they answer as.
//! They stand in the crate because its Miri job runs the unit tests alone, and a read here is
//! unchecked past one comparison.

use std::collections::BTreeMap;

use crate::{PagedSlab, PagedVec};
use proptest::prelude::*;

/// More room than this past its values a `PagedVec` never holds: a page.
const PAGE: usize = 256;

/// Miri interprets each case, and has no file to keep a failing one in.
fn config() -> ProptestConfig {
    ProptestConfig {
        cases: if cfg!(miri) { 4 } else { 256 },
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

proptest! {
    #![proptest_config(config())]

    /// Fails where a push, a pop, a swap, a truncation or a release of room loses, moves or invents a value, or a
    /// page is asked for before the one ahead of it is full.
    #[test]
    fn a_paged_vector_answers_as_a_vec(
        steps in prop::collection::vec((0_usize..6, 0_usize..900), 1..12)
    ) {
        let mut paged = PagedVec::new();
        let mut plain = Vec::new();
        for (kind, amount) in steps {
            match kind {
                0 | 1 => for _ in 0..amount {
                    paged.push(plain.len());
                    plain.push(plain.len());
                },
                2 => {
                    paged.truncate(amount);
                    plain.truncate(amount);
                }
                3 => for _ in 0..amount {
                    prop_assert_eq!(paged.pop(), plain.pop());
                },
                4 => for at in 0..plain.len().min(amount) {
                    let other = (at * 7 + amount) % plain.len();
                    paged.swap(at, other);
                    plain.swap(at, other);
                },
                _ => {
                    paged.shrink_to_fit();
                    prop_assert_eq!(paged.capacity(), plain.len());
                }
            }
            prop_assert_eq!(paged.len(), plain.len());
            prop_assert_eq!(paged.is_empty(), plain.is_empty());
            // A whole page is empty only where all of them are: `pop` keeps the first.
            prop_assert!(paged.capacity() < plain.len() + PAGE + usize::from(plain.is_empty()));
            prop_assert!(paged.iter().eq(plain.iter()));
            prop_assert!(paged.iter().rev().eq(plain.iter().rev()));
            for at in [0, amount, PAGE - 1, PAGE, plain.len().saturating_sub(1), plain.len()] {
                prop_assert_eq!(paged.get(at), plain.get(at));
                prop_assert_eq!(paged.get_mut(at), plain.get_mut(at));
            }
        }
    }

    /// Fails where a slot is given to two values, a removal leaves its value behind, or the list of
    /// vacant slots is lost.
    #[test]
    fn a_paged_slab_keeps_each_value_at_its_slot(
        steps in prop::collection::vec((any::<bool>(), 0_usize..700), 1..900)
    ) {
        let mut slab = PagedSlab::new();
        let mut held = BTreeMap::new();
        let mut vacated = Vec::new();
        for (step, (insert, slot)) in steps.into_iter().enumerate() {
            if insert {
                let expected = vacated.pop().unwrap_or(held.len());
                prop_assert_eq!(slab.insert(step), expected);
                prop_assert_eq!(held.insert(expected, step), None);
            } else {
                let removed = held.remove(&slot);
                prop_assert_eq!(slab.try_remove(slot), removed);
                vacated.extend(removed.map(|_| slot));
            }
            prop_assert_eq!(slab.contains(slot), held.contains_key(&slot));
            prop_assert_eq!(slab.get(slot), held.get(&slot));
            prop_assert_eq!(slab.get_mut(slot), held.get_mut(&slot));
            prop_assert_eq!(slab.len(), held.len());
            prop_assert_eq!(slab.is_empty(), held.is_empty());
        }
        prop_assert!(slab.iter().eq(held.iter().map(|(&slot, value)| (slot, value))));
    }
}

/// Fails where a page that is full moves as the vector grows.
#[test]
fn a_full_page_never_moves() {
    let mut paged: PagedVec<usize> = PagedVec::new();
    (0..PAGE).for_each(|value| paged.push(value));
    let first = std::ptr::from_ref(&paged[0]);
    (0..PAGE * 20).for_each(|value| paged.push(value));
    assert!(std::ptr::eq(first, &raw const paged[0]));
    paged[PAGE] = 7;
    assert_eq!(paged[PAGE], 7);
}

/// Fails where a `Drop` that panics leaves the length counting a value of a page that is gone, in
/// the page cut short (10) or in one given back (300).
#[test]
fn a_truncation_whose_value_panics_leaves_a_vector_that_grows() {
    struct Refuses(bool);
    impl Drop for Refuses {
        fn drop(&mut self) {
            assert!(!self.0, "the value refuses");
        }
    }

    for refusing in [10, 300] {
        let mut paged = PagedVec::new();
        for at in 0..PAGE * 3 {
            paged.push(Refuses(at == refusing));
        }
        let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| paged.truncate(5)));
        assert!(refused.is_err());
        let len = paged.len();
        assert_eq!(paged.iter().count(), len, "refusing {refusing}");
        assert!(paged.get(600).is_none(), "refusing {refusing}");
        paged.push(Refuses(false));
        assert_eq!(paged.len(), len + 1);
        assert!(paged.get(len).is_some_and(|last| !last.0));
        paged.truncate(5);
        assert_eq!(paged.len(), 5);
    }
}

/// Fails where the first page asks for room at other sizes than a `Vec` does, so that a small vector
/// pays for a page or a growing one asks at each push.
#[test]
fn the_first_page_doubles_up_to_a_page() {
    let mut paged: PagedVec<usize> = PagedVec::new();
    let mut rooms = Vec::new();
    for value in 0..=PAGE {
        paged.push(value);
        rooms.push(paged.capacity());
    }
    rooms.dedup();
    assert_eq!(rooms, [4, 8, 16, 32, 64, 128, PAGE, PAGE * 2]);

    paged.truncate(1);
    paged.shrink_to_fit();
    paged.push(1);
    assert_eq!(paged.capacity(), 4, "one value grows as the first does");
}

/// Fails where an index of a slab names another slot than `get` does, or a slot past the largest
/// link is taken for an error of the caller.
#[test]
fn a_slab_is_indexed_by_its_slots() {
    let mut slab = PagedSlab::new();
    for value in [10, 20, 30] {
        slab.insert(value);
    }
    assert_eq!([slab[0], slab[1], slab[2]], [10, 20, 30]);
    slab[1] = 21;
    assert_eq!([slab[0], slab[1], slab[2]], [10, 21, 30]);
    assert_eq!(slab.try_remove(usize::MAX), None);
}

/// Fails where the vector prints as something other than the list of its values.
#[test]
fn a_paged_vector_prints_as_a_list() {
    let mut paged = PagedVec::new();
    paged.push(1);
    paged.push(2);
    assert_eq!(format!("{paged:?}"), "[1, 2]");
}

/// Fails where a cut on or beside the edge of a page keeps a page too many or too few.
#[test]
fn a_cut_beside_an_edge_keeps_the_pages_it_needs() {
    for kept in [1, 2] {
        for len in [PAGE * kept - 1, PAGE * kept, PAGE * kept + 1] {
            let mut paged = PagedVec::new();
            (0..PAGE * 3).for_each(|value| paged.push(value));
            paged.truncate(len);
            assert!(paged.iter().copied().eq(0..len), "cut at {len}");
            assert_eq!(paged.capacity(), len.div_ceil(PAGE) * PAGE, "cut at {len}");
        }
    }
}

/// Fails where taking a value keeps the page it emptied, or gives back the first.
#[test]
fn an_emptied_page_is_given_back_past_the_first() {
    let mut paged = PagedVec::new();
    (0..=PAGE).for_each(|value| paged.push(value));
    assert_eq!(paged.capacity(), PAGE * 2);
    assert_eq!(paged.pop(), Some(PAGE));
    assert_eq!(paged.capacity(), PAGE);
    while paged.pop().is_some() {}
    assert!(paged.is_empty());
    assert_eq!(paged.capacity(), PAGE);
    paged.push(1);
    assert_eq!((paged.len(), paged[0]), (1, 1));
    paged.truncate(0);
    assert_eq!(paged.capacity(), 0);
}
