//! The laid-out rects of a node's children, which the box hit-test walk lends to the node's hit
//! test (ADR-0440).

use flui_foundation::RenderId;
use flui_foundation::geometry::{Axis, Offset, Size};
use smallvec::SmallVec;

use crate::layout::Runs;
use crate::storage::RenderTree;

/// The laid-out rects of the children of the node under a hit test, lent by the walk.
///
/// The walk lends them when every child of the node was left out by the node's last layout or laid out by it and
/// is hit only inside its own size
/// ([`RenderObject::hit_test_stays_in_size`](crate::RenderObject::hit_test_stays_in_size), which
/// the walk enforces), and the node is not marked for layout since. A child's rect is then the
/// only place its subtree can be hit. The rects are read from the children's own records each
/// time, never copied into the parent: a parent keeps no mirror of its children's offsets.
///
/// [`ChildRects::NONE`] lends nothing, and a reader then tests every child.
#[derive(Clone, Copy)]
pub struct ChildRects<'a> {
    child_rects_lease: Option<ChildRectsLease<'a>>,
}

#[derive(Clone, Copy)]
struct ChildRectsLease<'a> {
    tree: &'a RenderTree,
    parent: RenderId,
    /// The parent's layout generation: a child stamped with another was not laid out by the
    /// parent's last layout and has no rect.
    generation: u32,
    children: &'a [RenderId],
    /// The owner's test totals, which count each read of a child's rect.
    #[cfg(any(test, feature = "testing"))]
    probes: Option<&'a crate::testing::ProbeTotals>,
}

impl std::fmt::Debug for ChildRects<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChildRects")
            .field("lent", &self.child_rects_lease.is_some())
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
    pub const NONE: Self = Self {
        child_rects_lease: None,
    };

    /// The rects of `parent`'s `children`, which its layout of generation `generation` placed.
    /// The walk lends them only under the conditions the type states.
    pub(crate) const fn lent(
        tree: &'a RenderTree,
        parent: RenderId,
        generation: u32,
        children: &'a [RenderId],
    ) -> Self {
        Self {
            child_rects_lease: Some(ChildRectsLease {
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
        if let Some(child_rects_lease) = &mut self.child_rects_lease {
            child_rects_lease.probes = Some(probes);
        }
        self
    }

    /// Child `index` as the parent's last layout placed it, or `None` when nothing is lent, the
    /// index names no child, or the child is not a box the parent placed that stays in its size
    /// and has a size.
    fn child(&self, index: usize) -> Option<LaidOutChild> {
        let child_rects_lease = self.child_rects_lease?;
        #[cfg(any(test, feature = "testing"))]
        if let Some(probes) = child_rects_lease.probes {
            probes.hit_test_child_rect_read();
        }
        let node = child_rects_lease
            .tree
            .get(*child_rects_lease.children.get(index)?)?;
        if !node.was_placed_by(child_rects_lease.parent, child_rects_lease.generation)
            || !node.hit_test_stays_in_size()
        {
            return None;
        }
        let size = node.as_box()?.state().geometry()?;
        Some(LaidOutChild {
            offset: node.offset(),
            size,
        })
    }

    /// The children that the walk may let be hit at `position`, highest index first,
    /// for children laid out one after another along `axis`, in index order or its reverse, none
    /// overlapping the next. Returns `None` when nothing is lent or when a child the search reads
    /// has no rect: the caller then falls back to scanning.
    ///
    /// The order is read from the first and last children. A binary search finds the
    /// last child, in that order, that starts at or before `position`; no later one can be hit
    /// there, since the position lies before its start. That child and the ones before it are read
    /// back to the second that is not empty along `axis`, which covers a position within one
    /// rounding step of a boundary; an empty child is never hit. Of those, the ones whose rect
    /// holds the position are returned. O(log n) reads, past a run of empty children.
    /// A child narrower than one rounding step of its offset is not covered: it could let a third
    /// child back hold the position.
    pub(crate) fn children_under_in_sequence(
        &self,
        axis: Axis,
        position: Offset,
    ) -> Option<SmallVec<[usize; 2]>> {
        let child_rects_lease = self.child_rects_lease?;
        let mut found = SmallVec::new();
        let count = child_rects_lease.children.len();
        let Some(last_index) = count.checked_sub(1) else {
            return Some(found);
        };
        let (first, last) = (self.child(0)?, self.child(last_index)?);
        let first_end = first.start(axis) + first.extent(axis);
        let last_end = last.start(axis) + last.extent(axis);
        // Equal starts: every child but one is empty and starts there, and the one that is not
        // ends past the others, which the ends tell apart.
        let ascending = first.start(axis) < last.start(axis)
            || (first.start(axis) == last.start(axis) && first_end <= last_end);
        let index_at = |rank: usize| {
            if ascending { rank } else { last_index - rank }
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

    /// The children that the walk may let be hit at `position`, highest index first, for children laid
    /// out in runs as [`Runs`] says. Returns `None` when nothing is lent or when a child the search
    /// reads is shown and has no rect: the caller then tests every child.
    ///
    /// Where a run ends is recorded nowhere: it is read off the rects, which begin a run anew where a child
    /// does not stand past the middle of the one before it. The children of a run above the position start
    /// above it and those of a run below start below it, so a binary search over where each starts
    /// across the runs ends in the run that holds the position or at one of its ends, however the
    /// children stand in that run. The runs on both sides of that place are read whole, and one more
    /// before them for a position within a rounding step of its end: O(log n) reads and one of each
    /// child of three runs. A run taken for a part of the one before it, as one after a run without an
    /// extent is, costs reads and no hit.
    pub(crate) fn children_under_in_runs(
        &self,
        runs: Runs,
        position: Offset,
    ) -> Option<SmallVec<[usize; 2]>> {
        let count = self.child_rects_lease?.children.len();
        let mut found = SmallVec::new();
        let Some(last) = count.checked_sub(1) else {
            return Some(found);
        };
        // The last child stands in no order when children before it are hidden.
        let is_last_under = self.is_placed(last) && self.child(last)?.holds(position);
        if is_last_under {
            found.push(last);
        }
        let shown = partition(last, |index| Some(self.is_placed(index)))?;
        if shown == 0 {
            return Some(found);
        }
        let across = runs.along.opposite();
        let at = match across {
            Axis::Horizontal => position.dx,
            Axis::Vertical => position.dy,
        };
        // How many children stand before the place the search ends at. The runs start before the
        // position up to there, or from there on where they are laid out from the far edge.
        let before = partition(shown, |index| {
            Some((self.child(index)?.start(across) <= at) != runs.runs_from_far)
        })?;
        let (runs_before, runs_after) = if runs.runs_from_far { (1, 2) } else { (2, 1) };
        self.find_in_whole_runs(before..shown, runs_after, runs, position, &mut found)?;
        // The last child, found first, stays before them.
        found[usize::from(is_last_under)..].reverse();
        self.find_in_whole_runs((0..before).rev(), runs_before, runs, position, &mut found)?;
        Some(found)
    }

    /// Adds the children that hold `position` to `found`, in the order of `slots`, which leads away from
    /// the first of them, and stops at the end of the `whole_runs`th run that has a depth.
    fn find_in_whole_runs(
        &self,
        slots: impl Iterator<Item = usize>,
        mut whole_runs: usize,
        runs: Runs,
        position: Offset,
        found: &mut SmallVec<[usize; 2]>,
    ) -> Option<()> {
        let along = runs.along;
        let mut read: Option<(usize, LaidOutChild)> = None;
        let mut has_depth = false;
        for slot in slots {
            let child = self.child(slot)?;
            if let Some((other_slot, other)) = read {
                let (near, far) = if (other_slot < slot) == runs.children_from_far {
                    (child, other)
                } else {
                    (other, child)
                };
                // Half of the extent, since a child may reach past the start of the next by a rounding
                // step: of a run taken for two the search would read a part.
                let is_of_its_run =
                    near.start(along) + near.extent(along) / 2.0 <= far.start(along);
                if !is_of_its_run && has_depth {
                    whole_runs -= 1;
                    if whole_runs == 0 {
                        break;
                    }
                    has_depth = false;
                }
            }
            has_depth |= child.extent(along.opposite()) > 0.0;
            if child.holds(position) {
                found.push(slot);
            }
            read = Some((slot, child));
        }
        Some(())
    }

    /// Whether the last layout of the parent shows child `index`.
    fn is_placed(&self, index: usize) -> bool {
        self.child_rects_lease.is_some_and(|child_rects_lease| {
            child_rects_lease
                .children
                .get(index)
                .and_then(|&child| child_rects_lease.tree.get(child))
                .is_some_and(|node| {
                    node.was_placed_by(child_rects_lease.parent, child_rects_lease.generation)
                })
        })
    }
}

/// How many of `0..count` are `below`, which is so for the first of them and then for none; `None`
/// where one asked has no answer.
fn partition(count: usize, below: impl Fn(usize) -> Option<bool>) -> Option<usize> {
    let (mut low, mut high) = (0, count);
    while low < high {
        let middle = low + (high - low) / 2;
        if below(middle)? {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    Some(low)
}
