//! Sorting a short list with code compiled once.
//!
//! `[T]::sort_by` and its kin are compiled for each element type and each comparison, 6 to 20 KB
//! apiece, since they are made for long lists. Most lists a frame sorts hold a few entries, where
//! that code is never used. The sorts here keep only the comparison and the exchange of two places
//! per type.

use std::cmp::Ordering;

/// A stretch this long is sorted by insertion.
const INSERTED: usize = 16;

/// Stable sorts for a list that is short, or sorted seldom.
///
/// They take the place of both `sort_by_key` and `sort_unstable_by_key`: they are stable and
/// allocate nothing. A list of up to 16 entries, or one nearly in order, takes about as long as with
/// `std`, within a tenth of a microsecond; a
/// thousand entries in no order take five times as long, so a list that is long and unordered on a
/// frame stays with `std`.
///
/// A comparison that panics leaves the list with all of its entries, in some order, as `std` does.
pub trait ShortSort<T> {
    /// Sorts by the order of the entries.
    fn sort_short(&mut self)
    where
        T: Ord;

    /// Sorts by `compare`.
    fn sort_short_by(&mut self, compare: impl FnMut(&T, &T) -> Ordering);

    /// Sorts by the `key` of each entry, taken anew for each comparison.
    fn sort_short_by_key<K: Ord>(&mut self, key: impl FnMut(&T) -> K);
}

impl<T> ShortSort<T> for [T] {
    fn sort_short(&mut self)
    where
        T: Ord,
    {
        self.sort_short_by(Ord::cmp);
    }

    fn sort_short_by(&mut self, mut compare: impl FnMut(&T, &T) -> Ordering) {
        let len = self.len();
        let mut entries = Entries {
            list: self,
            is_less: |one: &T, other: &T| compare(one, other).is_lt(),
        };
        sort(&mut entries, len);
    }

    fn sort_short_by_key<K: Ord>(&mut self, mut key: impl FnMut(&T) -> K) {
        let len = self.len();
        let mut entries = Entries {
            list: self,
            is_less: |one: &T, other: &T| key(one) < key(other),
        };
        sort(&mut entries, len);
    }
}

/// A list seen by its places alone.
trait Places {
    /// Whether the entry at `one` goes before the one at `other`.
    fn is_less(&mut self, one: usize, other: usize) -> bool;

    fn swap(&mut self, one: usize, other: usize);
}

struct Entries<'a, T, F> {
    list: &'a mut [T],
    is_less: F,
}

impl<T, F: FnMut(&T, &T) -> bool> Places for Entries<'_, T, F> {
    fn is_less(&mut self, one: usize, other: usize) -> bool {
        (self.is_less)(&self.list[one], &self.list[other])
    }

    fn swap(&mut self, one: usize, other: usize) {
        self.list.swap(one, other);
    }
}

/// Sorts stretches by insertion, then merges neighbours in place (Kim and Kutzner, "Stable minimum
/// storage merging by symmetric comparisons", 2004), as Go's `sort.Stable` does.
fn sort(places: &mut dyn Places, len: usize) {
    let mut start = 0;
    while start < len {
        let end = (start + INSERTED).min(len);
        insert(places, start, end);
        start = end;
    }
    let mut width = INSERTED;
    while width < len {
        let mut start = 0;
        while start + width < len {
            let end = (start + 2 * width).min(len);
            merge(places, start, start + width, end);
            start = end;
        }
        width *= 2;
    }
}

fn insert(places: &mut dyn Places, start: usize, end: usize) {
    for next in start + 1..end {
        let mut at = next;
        while at > start && places.is_less(at, at - 1) {
            places.swap(at, at - 1);
            at -= 1;
        }
    }
}

/// Merges the sorted `start..middle` and `middle..end`, neither of them empty.
fn merge(places: &mut dyn Places, start: usize, middle: usize, end: usize) {
    if !places.is_less(middle, middle - 1) {
        return;
    }
    // One entry on either side is carried to its place.
    if middle - start == 1 {
        let mut at = start;
        while at + 1 < end && places.is_less(at + 1, at) {
            places.swap(at, at + 1);
            at += 1;
        }
        return;
    }
    if end - middle == 1 {
        let mut at = middle;
        while at > start && places.is_less(at, at - 1) {
            places.swap(at, at - 1);
            at -= 1;
        }
        return;
    }
    // Finds the stretches on both sides of `middle` that change places, so that every entry of the
    // left half then goes before every one of the right.
    let half = start + (end - start) / 2;
    let mirror = half + middle;
    let (mut low, mut high) = if middle > half {
        (mirror - end, half)
    } else {
        (start, middle)
    };
    let last = mirror - 1;
    while low < high {
        let probe = low + (high - low) / 2;
        if places.is_less(last - probe, probe) {
            high = probe;
        } else {
            low = probe + 1;
        }
    }
    let until = mirror - low;
    if low < middle && middle < until {
        reverse(places, low, middle);
        reverse(places, middle, until);
        reverse(places, low, until);
    }
    if start < low && low < half {
        merge(places, start, low, half);
    }
    if half < until && until < end {
        merge(places, half, until, end);
    }
}

fn reverse(places: &mut dyn Places, mut start: usize, mut end: usize) {
    while start + 1 < end {
        end -= 1;
        places.swap(start, end);
        start += 1;
    }
}
