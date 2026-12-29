//! `ShortSort` against the sorts of `std`.

use std::cmp::Reverse;
use std::panic::{AssertUnwindSafe, catch_unwind};

use flui_foundation::ShortSort as _;
use proptest::prelude::*;

proptest! {
    /// Equal keys keep the order of the list, over lengths that are inserted, merged once and merged
    /// several times.
    #[test]
    fn a_short_sort_orders_as_the_stable_sort_of_std(keys in prop::collection::vec(0_u8..24, 0..200)) {
        let list: Vec<(u8, usize)> = keys.into_iter().zip(0..).collect();
        let mut expected = list.clone();
        expected.sort_by_key(|&(key, _)| key);

        let mut by_key = list.clone();
        by_key.sort_short_by_key(|&(key, _)| key);
        prop_assert_eq!(&by_key, &expected);

        let mut by = list.clone();
        by.sort_short_by(|one, other| one.0.cmp(&other.0));
        prop_assert_eq!(&by, &expected);

        let mut whole = list;
        whole.reverse();
        whole.sort_short();
        prop_assert_eq!(&whole, &expected);
    }
}

/// A long list of few keys is split and merged far from its middle.
#[test]
fn a_thousand_entries_in_falling_order_are_sorted() {
    let mut list: Vec<(Reverse<usize>, usize)> =
        (0..1000).map(|at| (Reverse(at / 7), at)).collect();
    let mut expected = list.clone();
    expected.sort_by_key(|&(key, _)| key);
    list.sort_short_by_key(|&(key, _)| key);
    assert_eq!(list, expected);
}

/// The lengths about the 16 entries that are inserted, and about the first two merges.
#[test]
fn a_list_of_each_short_length_is_sorted() {
    for len in 0..=65_usize {
        let mut list: Vec<usize> = (0..len).rev().collect();
        list.sort_short();
        assert!(list.iter().copied().eq(0..len), "{len} entries");
    }
}

/// Each comparison of the sort panics once, those of the insertion and those of the merge.
#[test]
fn a_comparison_that_panics_loses_no_entry() {
    let sort = |allowed: usize| {
        let mut list: Vec<Box<usize>> = (0..40).rev().map(Box::new).collect();
        let mut compared = 0;
        let sorted = catch_unwind(AssertUnwindSafe(|| {
            list.sort_short_by(|one, other| {
                compared += 1;
                assert!(compared <= allowed, "the comparison gives up");
                one.cmp(other)
            });
        }));
        list.sort();
        assert!(
            list.iter().map(|entry| **entry).eq(0..40),
            "after {allowed}"
        );
        sorted.is_ok()
    };
    let needed = (0..1000).find(|&allowed| sort(allowed));
    // Two stretches of 16 and one of 8, each in falling order, take 268 to insert.
    assert!(needed.is_some_and(|needed| needed > 268), "{needed:?}");
}
