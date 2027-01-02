//! Storage for the slots of a tree, which grows a page at a time: [`PagedVec`], and [`PagedSlab`]
//! over it.
//!
//! A `Vec` that doubles holds, just past a doubling, as much empty room as it holds values, and
//! while it doubles it holds both copies: a tree of seventy thousand elements stood in room for
//! 131 072. Pages keep the empty room within one page and copy nothing past the first; an index
//! costs one load more.

#![expect(
    unsafe_code,
    reason = "a value is reached by one check of the length, not by one of each level of pages"
)]

use std::fmt;
use std::ops::{Index, IndexMut};

/// How many values a page holds. A page of the largest slot of a tree is under 64 KiB, which an
/// allocator serves from its heap.
const PAGE: usize = 256;

/// The page of `index`, and its place there.
#[inline]
const fn split(index: usize) -> (usize, usize) {
    (index / PAGE, index % PAGE)
}

/// A vector in pages of 256 values. Once its page is full a value keeps its address until it is
/// removed or room is given back.
///
/// The first page grows as a `Vec` does, so a small one pays for what it holds; each later page is
/// asked for whole.
pub struct PagedVec<T> {
    /// Every page but the last is full, none but the first is empty, and together they hold `len`
    /// values: an index below `len` names a page and a place in it. A `Drop` that panics leaves
    /// that so.
    pages: Vec<Vec<T>>,
    /// The values of all pages together.
    len: usize,
}

impl<T> PagedVec<T> {
    /// An empty vector, which asks for no memory.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            pages: Vec::new(),
            len: 0,
        }
    }

    /// How many values it holds.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// How many values the pages asked for have room for.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.pages
            .iter()
            .map(Vec::capacity)
            .fold(0, usize::saturating_add)
    }

    /// Whether it holds no value.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Adds `value` at the end.
    pub fn push(&mut self, value: T) {
        let mut page = match self.pages.last_mut() {
            Some(last) if last.len() < PAGE => {
                if last.len() == last.capacity() {
                    let doubled = last.len().max(2) * 2;
                    last.reserve_exact(doubled.min(PAGE) - last.len());
                }
                last.push(value);
                self.len += 1;
                return;
            }
            Some(_) => Vec::with_capacity(PAGE),
            None => Vec::new(),
        };
        page.push(value);
        self.pages.push(page);
        self.len += 1;
    }

    /// The value at `index`, or `None` past the end.
    #[inline]
    #[must_use]
    pub fn get(&self, index: usize) -> Option<&T> {
        let (page, place) = split(index);
        // SAFETY: `index` is below `len`, so its page exists and holds its place (`Self::pages`).
        (index < self.len).then(|| unsafe { self.pages.get_unchecked(page).get_unchecked(place) })
    }

    /// The value at `index`, or `None` past the end.
    #[inline]
    #[must_use]
    pub fn get_mut(&mut self, index: usize) -> Option<&mut T> {
        let (page, place) = split(index);
        // SAFETY: as in `get`.
        (index < self.len)
            .then(|| unsafe { self.pages.get_unchecked_mut(page).get_unchecked_mut(place) })
    }

    /// The values in order.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &T> {
        self.pages.iter().flatten()
    }

    /// Mutable references to the values in order.
    pub fn iter_mut(&mut self) -> impl DoubleEndedIterator<Item = &mut T> {
        self.pages.iter_mut().flatten()
    }

    /// Takes the last value out. The page it empties is given back, except the first, whose room
    /// stays for the next values.
    pub fn pop(&mut self) -> Option<T> {
        let value = self.pages.last_mut()?.pop()?;
        self.len -= 1;
        if self.pages.len() > 1 && self.pages.last().is_some_and(Vec::is_empty) {
            self.pages.pop();
        }
        Some(value)
    }

    /// Exchanges the values at `a` and `b`.
    ///
    /// # Panics
    ///
    /// If either is past the end.
    pub fn swap(&mut self, a: usize, b: usize) {
        let ((low, low_place), (high, high_place)) = (split(a.min(b)), split(a.max(b)));
        if low == high {
            self.pages[low].swap(low_place, high_place);
        } else {
            let (before, from) = self.pages.split_at_mut(high);
            std::mem::swap(&mut before[low][low_place], &mut from[0][high_place]);
        }
    }

    /// Drops the values from `len` on, and gives back the pages that leaves empty.
    ///
    /// # Panics
    ///
    /// With the panic of a value's `Drop`. The vector is then whole, and longer than `len` where
    /// pages were left to drop.
    pub fn truncate(&mut self, len: usize) {
        let kept = len.div_ceil(PAGE);
        while self.pages.len() > kept
            && let Some(page) = self.pages.pop()
        {
            self.len -= page.len();
        }
        if len < self.len {
            self.len = len;
            if let Some(last) = self.pages.last_mut() {
                last.truncate(len - (kept - 1) * PAGE);
            }
        }
    }

    /// Gives back the room of the last page and of the list of pages.
    pub fn shrink_to_fit(&mut self) {
        if let Some(last) = self.pages.last_mut() {
            last.shrink_to_fit();
        }
        self.pages.shrink_to_fit();
    }
}

impl<T> Default for PagedVec<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: fmt::Debug> fmt::Debug for PagedVec<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl<T> Index<usize> for PagedVec<T> {
    type Output = T;

    #[inline]
    fn index(&self, index: usize) -> &T {
        self.get(index).expect("BUG: the index is below the length")
    }
}

impl<T> IndexMut<usize> for PagedVec<T> {
    #[inline]
    fn index_mut(&mut self, index: usize) -> &mut T {
        self.get_mut(index)
            .expect("BUG: the index is below the length")
    }
}

/// Values at slots that stay theirs: a [`PagedVec`] with a list of its vacant slots, the last
/// vacated first.
#[derive(Debug)]
pub struct PagedSlab<T> {
    slots: PagedVec<Slot<T>>,
    /// The first vacant slot.
    vacant: Option<u32>,
    len: usize,
}

#[derive(Debug)]
enum Slot<T> {
    /// No value, and the next vacant slot.
    Vacant(Option<u32>),
    Occupied(T),
}

impl<T> PagedSlab<T> {
    /// An empty slab, which asks for no memory.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            slots: PagedVec::new(),
            vacant: None,
            len: 0,
        }
    }

    /// How many values it holds.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Whether it holds no value.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Puts `value` in the slot vacated last, or in a new one, and answers which.
    ///
    /// # Panics
    ///
    /// Past the slot `u32::MAX`, the last a link names.
    pub fn insert(&mut self, value: T) -> usize {
        let slot = if let Some(vacant) = self.vacant {
            let slot = &mut self.slots[vacant as usize];
            let Slot::Vacant(next) = *slot else {
                unreachable!("BUG: the list of vacant slots names an occupied one");
            };
            self.vacant = next;
            *slot = Slot::Occupied(value);
            vacant as usize
        } else {
            let slot = self.slots.len();
            assert!(
                u32::try_from(slot).is_ok(),
                "BUG: a slab has no slot past u32::MAX"
            );
            self.slots.push(Slot::Occupied(value));
            slot
        };
        self.len += 1;
        slot
    }

    /// Takes the value of `slot` out, or answers `None` where there is none.
    pub fn try_remove(&mut self, slot: usize) -> Option<T> {
        let link = u32::try_from(slot).ok()?;
        let held = self.slots.get_mut(slot)?;
        if let Slot::Vacant(_) = held {
            return None;
        }
        let taken = std::mem::replace(held, Slot::Vacant(self.vacant));
        self.vacant = Some(link);
        self.len -= 1;
        match taken {
            Slot::Occupied(value) => Some(value),
            Slot::Vacant(_) => None,
        }
    }

    /// Whether `slot` holds a value.
    #[inline]
    #[must_use]
    pub fn contains(&self, slot: usize) -> bool {
        self.get(slot).is_some()
    }

    /// The value of `slot`.
    #[inline]
    #[must_use]
    pub fn get(&self, slot: usize) -> Option<&T> {
        match self.slots.get(slot)? {
            Slot::Occupied(value) => Some(value),
            Slot::Vacant(_) => None,
        }
    }

    /// The value of `slot`.
    #[inline]
    #[must_use]
    pub fn get_mut(&mut self, slot: usize) -> Option<&mut T> {
        match self.slots.get_mut(slot)? {
            Slot::Occupied(value) => Some(value),
            Slot::Vacant(_) => None,
        }
    }

    /// The values with their slots, in the order of the slots.
    pub fn iter(&self) -> impl Iterator<Item = (usize, &T)> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(at, slot)| match slot {
                Slot::Occupied(value) => Some((at, value)),
                Slot::Vacant(_) => None,
            })
    }
}

impl<T> Default for PagedSlab<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Index<usize> for PagedSlab<T> {
    type Output = T;

    #[inline]
    fn index(&self, slot: usize) -> &T {
        self.get(slot).expect("BUG: the slot holds a value")
    }
}

impl<T> IndexMut<usize> for PagedSlab<T> {
    #[inline]
    fn index_mut(&mut self, slot: usize) -> &mut T {
        self.get_mut(slot).expect("BUG: the slot holds a value")
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
