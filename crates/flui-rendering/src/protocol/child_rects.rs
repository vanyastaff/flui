//! The laid-out rects of a node's children, which the box hit-test walk lends to the node's hit
//! test (ADR-0440).

use flui_foundation::RenderId;
use flui_foundation::geometry::{Axis, Offset, Size};
use smallvec::SmallVec;

use crate::storage::RenderTree;

/// The laid-out rects of the children of the node under a hit test, lent by the walk.
///
/// The walk lends them when every child of the node was laid out by the node's last layout and
/// is hit only inside its own size
/// ([`RenderObject::hit_test_stays_in_size`](crate::RenderObject::hit_test_stays_in_size), which
/// the walk enforces), and the node is not marked for layout since. A child's rect is then the
/// only place its subtree can be hit. The rects are read from the children's own records each
/// time, never copied into the parent: a parent keeps no mirror of its children's offsets.
///
/// [`ChildRects::NONE`] lends nothing, and a reader then tests every child.
#[derive(Clone, Copy)]
pub struct ChildRects<'a> {
    lent: Option<Lent<'a>>,
}

#[derive(Clone, Copy)]
struct Lent<'a> {
    tree: &'a RenderTree,
    parent: RenderId,
    /// The parent's layout generation: a child stamped with another was not laid out by the
    /// parent's last layout and has no rect.
    generation: u64,
    children: &'a [RenderId],
    /// The owner's test totals, which count each read of a child's rect.
    #[cfg(any(test, feature = "testing"))]
    probes: Option<&'a crate::testing::ProbeTotals>,
}

impl std::fmt::Debug for ChildRects<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChildRects")
            .field("lent", &self.lent.is_some())
            .finish()
    }
}

/// Where a child sits and how large it is, in its parent's coordinates.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LaidOutChild {
    offset: Offset,
    size: Size,
}

impl LaidOutChild {
    /// Where the child starts along `axis`.
    fn start(self, axis: Axis) -> f64 {
        match axis {
            Axis::Horizontal => self.offset.dx,
            Axis::Vertical => self.offset.dy,
        }
    }

    /// The child's extent along `axis`.
    fn extent(self, axis: Axis) -> f64 {
        match axis {
            Axis::Horizontal => self.size.width,
            Axis::Vertical => self.size.height,
        }
    }

    /// Whether the walk lets the child be hit at `position`: the same subtraction and half-open
    /// comparisons the walk makes for a node that stays in its size, so the two never disagree
    /// on an edge.
    fn holds(self, position: Offset) -> bool {
        let local = position - self.offset;
        local.dx >= 0.0
            && local.dx < self.size.width
            && local.dy >= 0.0
            && local.dy < self.size.height
    }
}

impl<'a> ChildRects<'a> {
    /// No rects: a reader tests every child.
    pub const NONE: Self = Self { lent: None };

    /// The rects of `parent`'s `children`, which its layout of generation `generation` placed.
    /// The walk lends them only under the conditions the type states.
    pub(crate) const fn lent(
        tree: &'a RenderTree,
        parent: RenderId,
        generation: u64,
        children: &'a [RenderId],
    ) -> Self {
        Self {
            lent: Some(Lent {
                tree,
                parent,
                generation,
                children,
                #[cfg(any(test, feature = "testing"))]
                probes: None,
            }),
        }
    }

    /// The same rects, each read of which the owner's test totals count.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) const fn counted_by(mut self, probes: &'a crate::testing::ProbeTotals) -> Self {
        if let Some(lent) = &mut self.lent {
            lent.probes = Some(probes);
        }
        self
    }

    /// Child `index` as the parent's last layout placed it, or `None` when nothing is lent, the
    /// index names no child, or the child is not a box the parent placed that stays in its size
    /// and has a size.
    fn child(&self, index: usize) -> Option<LaidOutChild> {
        let lent = self.lent?;
        #[cfg(any(test, feature = "testing"))]
        if let Some(probes) = lent.probes {
            probes.hit_test_child_rect_read();
        }
        let node = lent.tree.get(*lent.children.get(index)?)?;
        if !node.was_placed_by(lent.parent, lent.generation) || !node.hit_test_stays_in_size() {
            return None;
        }
        let size = node.as_box()?.state().geometry()?;
        Some(LaidOutChild {
            offset: node.offset(),
            size,
        })
    }

    /// The children in `range` that the walk may let be hit at `position`, highest index first,
    /// for children laid out one after another along `axis`, in index order or its reverse, none
    /// overlapping the next. Returns `None` when nothing is lent or when a child the search reads
    /// has no rect: the caller then falls back to scanning.
    ///
    /// The order is read from the first and last children of `range`. A binary search finds the
    /// last child, in that order, that starts at or before `position`; no later one can be hit
    /// there, since the position lies before its start. That child and the ones before it are read
    /// back to the second that is not empty along `axis`, which covers a position within one
    /// rounding step of a boundary; an empty child is never hit. Of those, the ones whose rect
    /// holds the position are returned. O(log `range.len()`) reads, past a run of empty children.
    /// A child narrower than one rounding step of its offset is not covered: it could let a third
    /// child back hold the position.
    pub(crate) fn children_under_in_range(
        &self,
        range: std::ops::Range<usize>,
        axis: Axis,
        position: Offset,
    ) -> Option<SmallVec<[usize; 2]>> {
        self.lent?;
        let mut found = SmallVec::new();
        let count = range.len();
        let Some(last_rank) = count.checked_sub(1) else {
            return Some(found);
        };
        let first_index = range.start;
        let last_index = range.start + last_rank;
        let (first, last) = (self.child(first_index)?, self.child(last_index)?);
        let first_end = first.start(axis) + first.extent(axis);
        let last_end = last.start(axis) + last.extent(axis);
        // Equal starts: every child but one is empty and starts there, and the one that is not
        // ends past the others, which the ends tell apart.
        let ascending = first.start(axis) < last.start(axis)
            || (first.start(axis) == last.start(axis) && first_end <= last_end);
        let index_at = |rank: usize| {
            if ascending {
                first_index + rank
            } else {
                last_index - rank
            }
        };
        let along = match axis {
            Axis::Horizontal => position.dx,
            Axis::Vertical => position.dy,
        };
        // Ranks below `low` start at or before the position; ranks from `high` on start after
        // it. A position that is not a number starts after every child, and nothing holds it.
        let (mut low, mut high) = (0, count);
        while low < high {
            let middle = low + (high - low) / 2;
            if self.child(index_at(middle))?.start(axis) <= along {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        let mut non_empty = 0;
        let mut rank = low;
        let mut later_start = f64::INFINITY;
        while rank > 0 && non_empty < 2 {
            rank -= 1;
            let index = index_at(rank);
            let child = self.child(index)?;
            // The caller's promise, which nothing else checks: read back in rank order, each
            // child starts at or before the one after it.
            debug_assert!(
                child.start(axis) <= later_start,
                "BUG: hit_test_children_in_sequence over children that are not in sequence \
                 along {axis:?}: child {index} starts after the one placed after it (ADR-0440)"
            );
            later_start = child.start(axis);
            if child.extent(axis) > 0.0 {
                non_empty += 1;
            }
            if child.holds(position) {
                found.push(index);
            }
        }
        if !ascending {
            found.reverse();
        }
        Some(found)
    }
}
