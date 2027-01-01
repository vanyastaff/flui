//! The end of an arena whose last element a draw may lengthen in place, and what of it a chunk
//! added.
//!
//! A draw recorded where the one before it can take it along starts no element of its own: the
//! last scissor region, gradient run, batch or run then covers more than it did. So where a chunk
//! began is an arena's length and how much its last element covered there.

use std::ops::Range;

use crate::record::budget::{BudgetVec, RecordingBudget};
use crate::record::command_ir::{
    GradientRun, RecordedRun, ResidentMeshBatch, ScissorRegion, TessellatedBatch,
};

/// An element that covers a range of another arena.
pub(super) trait Covering {
    fn covered(&self) -> Range<usize>;

    fn cover(&mut self, range: Range<usize>);

    /// The element, over `range` instead.
    fn over(&self, range: Range<usize>) -> Self
    where
        Self: Clone,
    {
        let mut element = self.clone();
        element.cover(range);
        element
    }
}

/// `Covering` for an element that keeps a `u32` start and count.
macro_rules! covering {
    ($element:ty, $start:ident, $count:ident) => {
        impl Covering for $element {
            fn covered(&self) -> Range<usize> {
                let start = self.$start as usize;
                start..start + self.$count as usize
            }

            fn cover(&mut self, range: Range<usize>) {
                let within = |at| u32::try_from(at).expect("BUG: a part of what was a u32 range");
                self.$start = within(range.start);
                self.$count = within(range.len());
            }
        }
    };
}

covering!(ScissorRegion, start, count);
covering!(GradientRun, start, count);
covering!(TessellatedBatch, index_start, index_count);
covering!(ResidentMeshBatch, instance_start, instance_count);

impl Covering for RecordedRun {
    fn covered(&self) -> Range<usize> {
        self.kind.range()
    }

    fn cover(&mut self, range: Range<usize>) {
        self.kind = self.kind.with_range(range);
    }
}

/// Where a chunk began in an arena of covering elements.
#[derive(Debug, Clone, Copy)]
pub(super) struct Tail {
    pub(super) len: usize,
    /// How much the last element covered; nothing where there was none.
    covered: usize,
}

impl Tail {
    pub(super) fn of<T: Covering>(arena: &[T]) -> Self {
        Self {
            len: arena.len(),
            covered: arena.last().map_or(0, |last| last.covered().len()),
        }
    }

    /// What `arena` gained since; `None` where it lost some of what it had, as a segment that was
    /// replaced did.
    pub(super) fn added<T: Covering>(self, arena: &[T]) -> Option<AddedElements<'_, T>> {
        let fresh = arena.get(self.len..)?;
        let grown = match self.len.checked_sub(1) {
            Some(last) => {
                let last = arena.get(last)?;
                let covered = last.covered();
                let from = covered.start.checked_add(self.covered)?;
                if from > covered.end {
                    return None;
                }
                (from < covered.end).then_some((last, from..covered.end))
            }
            None => None,
        };
        Some(AddedElements { grown, fresh })
    }

    /// Takes back what `arena` gained since.
    pub(super) fn restore<T: Covering>(
        self,
        arena: &mut BudgetVec<T>,
        budget: &mut RecordingBudget,
    ) {
        arena.truncate(budget, self.len);
        debug_assert_eq!(
            arena.len(),
            self.len,
            "BUG: an arena outlives what a chunk adds to it"
        );
        if let Some(last) = arena.last_mut() {
            let start = last.covered().start;
            last.cover(start..start + self.covered);
        }
    }
}

/// What a chunk added to an arena of covering elements.
#[derive(Debug)]
pub(super) struct AddedElements<'a, T> {
    /// The element before the chunk where the chunk lengthened it, and the range it covers for the
    /// chunk.
    pub(super) grown: Option<(&'a T, Range<usize>)>,
    fresh: &'a [T],
}

impl<T: Covering> AddedElements<'_, T> {
    /// Each element and the range it covers for the chunk through `capture`, in a vector of exactly
    /// their number: a recording holds no spare room, and an arena the chunk left alone allocates
    /// nothing. `None` where one is not captured.
    pub(super) fn capture<U>(
        self,
        capture: impl Fn(&T, Range<usize>) -> Option<U>,
    ) -> Option<Vec<U>> {
        let mut out = Vec::with_capacity(self.fresh.len() + usize::from(self.grown.is_some()));
        if let Some((element, range)) = self.grown {
            out.push(capture(element, range)?);
        }
        for element in self.fresh {
            out.push(capture(element, element.covered())?);
        }
        Some(out)
    }
}

/// `range` counted from `base`; `None` where it reaches below it.
pub(super) fn relative(range: Range<usize>, base: usize) -> Option<Range<usize>> {
    Some(range.start.checked_sub(base)?..range.end.checked_sub(base)?)
}

#[cfg(test)]
mod tests {
    use super::{Covering, Tail, relative};
    use crate::record::{
        budget::{BudgetVec, RecordingBudget},
        command_ir::ScissorRegion,
    };

    fn arena(regions: &[(u32, u32)]) -> BudgetVec<ScissorRegion> {
        let mut arena = BudgetVec::new();
        for &(start, count) in regions {
            arena.push_unbounded(ScissorRegion {
                scissor: None,
                start,
                count,
            });
        }
        arena
    }

    fn covered(arena: &[ScissorRegion]) -> Vec<std::ops::Range<usize>> {
        arena.iter().map(Covering::covered).collect()
    }

    /// What a chunk added is the part of the element before it that it lengthened, then its own,
    /// counted from where it began, and taking it back leaves the arena as it was.
    #[test]
    fn a_chunk_adds_the_length_it_gave_the_element_before_it() {
        type Regions = &'static [(u32, u32)];
        type Row = (Regions, Regions, &'static [(usize, usize)]);
        let rows: [Row; 5] = [
            (&[], &[], &[]),
            (&[], &[(0, 3)], &[(0, 3)]),
            (&[(0, 3), (3, 2)], &[(0, 3), (3, 2)], &[]),
            (&[(0, 3), (3, 2)], &[(0, 3), (3, 6)], &[(0, 4)]),
            (
                &[(0, 3), (3, 2)],
                &[(0, 3), (3, 6), (9, 1)],
                &[(0, 4), (4, 5)],
            ),
        ];
        for (before, after, added) in rows {
            let tail = Tail::of(&arena(before));
            let base = before.iter().map(|&(_, count)| count as usize).sum();
            let mut arena_after = arena(after);
            let captured = tail
                .added(&arena_after)
                .expect("nothing was taken away")
                .capture(|_, range| relative(range, base).map(|range| (range.start, range.end)));
            assert_eq!(captured.as_deref(), Some(added), "{before:?} to {after:?}");
            tail.restore(&mut arena_after, &mut RecordingBudget::default_frame());
            assert_eq!(covered(&arena_after), covered(&arena(before)), "{after:?}");
        }
    }

    /// An arena that lost what it had when the chunk began was replaced, and answers nothing.
    #[test]
    fn an_arena_that_lost_an_element_or_some_of_one_added_nothing() {
        let tail = Tail::of(&arena(&[(0, 3), (3, 2)]));
        for after in [&[(0, 3)][..], &[(0, 3), (3, 1)], &[]] {
            assert!(tail.added(&arena(after)).is_none(), "{after:?}");
        }
    }
}
