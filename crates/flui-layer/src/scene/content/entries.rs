//! The entries of a content as a reader sees them: its stream, with the chunks an update drew again
//! in place of those the stream holds.
//!
//! A stream is shared by every content derived from it. An update that draws a few render objects
//! again ([`BoundaryContent::chunks_into`](super::BoundaryContent)) keeps it and files the fresh
//! chunks beside it, by entry, so it costs what it drew and not what the boundary holds.

use std::ops::{Index, Range};

use super::{Entry, EntryIndex};

/// The entries of a [`BoundaryContent`](super::BoundaryContent) in paint order.
#[derive(Debug, Clone, Copy)]
pub struct ContentEntries<'c> {
    stream: &'c [Entry],
    /// The chunks drawn again since the stream was built, ascending by entry.
    redrawn: &'c [(EntryIndex, Entry)],
}

impl<'c> ContentEntries<'c> {
    #[inline]
    pub(super) fn new(stream: &'c [Entry], redrawn: &'c [(EntryIndex, Entry)]) -> Self {
        Self { stream, redrawn }
    }

    /// How many entries there are.
    #[must_use]
    #[inline]
    pub fn len(&self) -> usize {
        self.stream.len()
    }

    /// Whether the boundary paints nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.stream.is_empty()
    }

    /// The entry at `position`, `None` past the last one.
    #[must_use]
    #[inline]
    pub fn get(&self, position: usize) -> Option<&'c Entry> {
        let entry = self.stream.get(position)?;
        if self.redrawn.is_empty() {
            return Some(entry);
        }
        let redrawn = self.redrawn;
        let at = redrawn.binary_search_by_key(&position, |(index, _)| index.get());
        Some(at.map_or(entry, |at| &redrawn[at].1))
    }

    /// The first entry, `None` where the boundary paints nothing.
    #[must_use]
    pub fn first(&self) -> Option<&'c Entry> {
        self.get(0)
    }

    /// The entries in paint order.
    #[must_use]
    #[inline]
    pub fn iter(&self) -> ContentEntriesIter<'c> {
        self.range(0..self.len())
    }

    /// The entries at the positions `range`, in paint order.
    ///
    /// # Panics
    ///
    /// When the range reaches past the last entry.
    #[must_use]
    #[inline]
    pub fn range(&self, range: Range<usize>) -> ContentEntriesIter<'c> {
        let redrawn = self.redrawn;
        let from = redrawn.partition_point(|(index, _)| index.get() < range.start);
        ContentEntriesIter {
            position: range.start,
            stream: self.stream[range].iter(),
            next_redrawn: position_of_first(&redrawn[from..]),
            redrawn: &redrawn[from..],
        }
    }
}

impl Index<usize> for ContentEntries<'_> {
    type Output = Entry;

    #[inline]
    fn index(&self, position: usize) -> &Entry {
        self.get(position)
            .expect("BUG: a position of a content's entries is below their number")
    }
}

impl<'c> IntoIterator for ContentEntries<'c> {
    type Item = &'c Entry;
    type IntoIter = ContentEntriesIter<'c>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'c> IntoIterator for &ContentEntries<'c> {
    type Item = &'c Entry;
    type IntoIter = ContentEntriesIter<'c>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// The entries of a content from one position to another ([`ContentEntries::iter`]).
#[derive(Debug, Clone)]
pub struct ContentEntriesIter<'c> {
    position: usize,
    stream: std::slice::Iter<'c, Entry>,
    /// Those drawn again from `position` on.
    redrawn: &'c [(EntryIndex, Entry)],
    /// Where the first of those stands, past every entry where there is none: all that a step of a
    /// content nothing was drawn again in reads.
    next_redrawn: usize,
}

/// Where the first of `redrawn` stands, past every entry where there is none.
fn position_of_first(redrawn: &[(EntryIndex, Entry)]) -> usize {
    redrawn.first().map_or(usize::MAX, |(index, _)| index.get())
}

impl<'c> Iterator for ContentEntriesIter<'c> {
    type Item = &'c Entry;

    #[inline]
    fn next(&mut self) -> Option<&'c Entry> {
        let entry = self.stream.next()?;
        let position = self.position;
        self.position += 1;
        if position != self.next_redrawn {
            return Some(entry);
        }
        let ((_, redrawn), rest) = self.redrawn.split_first()?;
        self.redrawn = rest;
        self.next_redrawn = position_of_first(rest);
        Some(redrawn)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.stream.size_hint()
    }
}

impl ExactSizeIterator for ContentEntriesIter<'_> {}
