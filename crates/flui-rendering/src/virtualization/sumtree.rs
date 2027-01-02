//! Focused augmented B+-tree over per-item extents.
//!
//! This is the backbone of the [`Virtualizer`](super::Virtualizer): a balanced
//! B-tree whose every node caches a `{ count, total_extent }` summary of its
//! subtree. That summary is what makes the windowing math `O(log n)` in *both*
//! directions and `O(log n)` under structural edits:
//!
//! - **offset → index** (`ExtentTree::seek_offset`): descend the tree, at each
//!   internal node skipping whole children whose summed extent lies before the
//!   target offset. `O(log n)`.
//! - **index → offset** ([`ExtentTree::offset_of`]): descend the tree, at each
//!   internal node adding the summed extent of skipped children. `O(log n)`.
//! - **point update** ([`ExtentTree::set`]): descend to the leaf, split or merge
//!   the run it lands in, repair summaries on the way back up, and split or
//!   rebalance the leaf if that changed its entry count. `O(log n)`.
//! - **splice** ([`ExtentTree::splice`]): cut the tree at the edit and at the
//!   end of the run after it, drop the removed runs, and join the head, one
//!   leaf of the inserted run with what that run keeps, and the tail; a third
//!   cut drops what an insert pushes past `usize::MAX`. `O(log n)` plus the
//!   runs removed: the cuts follow root-to-leaf paths, and the subtrees beside
//!   them move whole.
//! - **bulk reshape** ([`ExtentTree::resize`], [`ExtentTree::invalidate_from`],
//!   [`ExtentTree::rehint_unmeasured`]): walk the runs, transform, rebuild.
//!   `O(runs)` — which is `O(measured)`, because unmeasured items collapse.
//!   These replace the per-item loops the virtualizer used to run, and they are
//!   what makes an unbounded list expressible: growing to, or clamping back
//!   from, `usize::MAX` touches one run rather than `usize::MAX` items.
//!
//! The point update splits a node that overflows and, when a write coalesces
//! two runs of a leaf at `MIN`, repairs it by borrowing from a sibling or
//! merging with one; the splice splits and merges through its joins. The
//! property tests run both against an item-wise `Vec` model. Their random
//! extents almost never coalesce, so the borrow and merge repairs are pinned
//! by `a_coalescing_write_borrows_or_merges_its_leaf`, and a join that grows
//! the root by `a_join_that_overflows_the_root_grows_the_tree`.
//!
//! # Why a mutable B-tree (not a generic `SumTree<T, Summary>`)
//!
//! GPUI/Zed's `SumTree` is a fully generic, copy-on-write augmented B+-tree. This
//! is a *focused* version: the item type is fixed ([`ItemExtent`]) and the summary
//! is fixed (`{ count, total_extent }`). Keeping it focused keeps the internals a
//! small, auditable, allocation-light deep module; generality lives at the
//! [`Virtualizer`](super::Virtualizer) public boundary, not in maximal internal
//! genericity. The tree owns its children inline in a `Vec` (a mutable B-tree —
//! the `Vec`'s heap buffer breaks the recursive-type size cycle, so no per-child
//! `Box` is needed), so every operation is plain, safe Rust — there is no
//! `unsafe`, no parent pointers, and balance is guaranteed by construction
//! (split-on-overflow, merge-on-underflow), not by rotations that have to be
//! reasoned about separately.
//!
//! # Agnostic
//!
//! Nothing here names a render, sliver, or protocol type. The tree is pure
//! arithmetic over `usize` indices and `f64` extents.

use super::ItemExtent;

/// Branching factor. Each non-root node holds between `B` and `2 * B` entries;
/// the root holds between `1` and `2 * B`. A leaf's entries are items; an
/// internal node's entries are child subtrees.
///
/// `B = 6` keeps nodes small enough to be cache-friendly while giving a shallow
/// tree (depth `≈ log_6 n`: ~10k items fit in 5 levels, ~1M in 8).
const B: usize = 6;

/// Maximum entries per node before it must split.
const MAX: usize = 2 * B;

/// Minimum entries a non-root node may hold before it must rebalance.
const MIN: usize = B;

/// Cached summary of a subtree: how many items it contains and their total
/// extent. Carried on every node so seeks can skip whole subtrees.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Summary {
    /// Number of leaf items in the subtree.
    count: usize,
    /// Sum of every leaf item's extent in the subtree.
    total_extent: f64,
}

impl Summary {
    const EMPTY: Self = Self {
        count: 0,
        total_extent: 0.0,
    };

    #[inline]
    fn of_run(run: &Run) -> Self {
        Self {
            count: run.count,
            total_extent: run.total(),
        }
    }

    #[inline]
    fn add(self, other: Self) -> Self {
        Self {
            // Saturating: the tree can hold `usize::MAX` items in one run, and
            // an unbounded list plus anything else must stay at the sentinel
            // rather than wrap to a small count.
            count: self.count.saturating_add(other.count),
            total_extent: finite_or_max(self.total_extent + other.total_extent),
        }
    }
}

/// Clamps a non-finite extent sum to `f64::MAX`.
///
/// An unbounded list's total leaves the range `f64` can name. Infinity there
/// propagates into `max_scroll_extent` and poisons every scroll clamp
/// downstream, so it is pinned to the largest nameable extent instead, still
/// far beyond any reachable scroll position, but arithmetically ordinary.
#[inline]
fn finite_or_max(value: f64) -> f64 {
    if value.is_finite() { value } else { f64::MAX }
}

/// A run of consecutive items sharing one extent: the leaf's unit of storage.
///
/// Unmeasured items are always created in large identical batches: the whole
/// list at construction, the tail after a growth, everything after an
/// invalidation. Collapsing them costs one entry instead of `count`. Measured
/// items are individual, but a lazy sliver only ever measures the band it lays
/// out, so the tree is `O(measured)` rather than `O(item_count)`.
///
/// That is what makes ADR-0053's unbounded `usize::MAX` sentinel representable
/// at all: an endless list is a single entry, not an allocation that overflows.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Run {
    /// How many consecutive items this run covers. Always `>= 1`.
    count: usize,
    /// The extent every item in the run carries.
    extent: ItemExtent,
}

impl Run {
    /// The run's total pixel extent, saturating rather than overflowing.
    ///
    /// No reachable offset loses precision to the saturation: `offset_of`
    /// computes a prefix from within the run it lands in and never adds a
    /// saturated total (see [`LeafNode::offset_of`]).
    #[inline]
    fn total(&self) -> f64 {
        finite_or_max(self.count as f64 * self.extent.extent())
    }
}

/// Appends `run` to `runs`, merging it into the previous entry when the two
/// carry the same extent.
///
/// Coalescing is what keeps the run count bounded: without it, re-hinting or
/// invalidating would leave one entry per original item and the whole point of
/// the representation would be lost on the second edit.
fn push_coalesced(runs: &mut Vec<Run>, run: Run) {
    if run.count == 0 {
        return;
    }
    match runs.last_mut() {
        Some(last) if last.extent == run.extent => {
            last.count = last.count.saturating_add(run.count);
        }
        _ => runs.push(run),
    }
}

/// Leaf node holding coalesced runs of items in index order.
///
/// Separated from [`InternalNode`] so leaf-only and internal-only operations
/// carry their invariant in `self`'s type rather than runtime variant checks,
/// and so height-2 internal nodes store `Vec<LeafNode>` at `size_of::<Vec<Run>>()`
/// per leaf without [`Node`]'s enum padding.
#[derive(Debug, Clone)]
struct LeafNode {
    runs: Vec<Run>,
}

const _: () = assert!(size_of::<LeafNode>() == size_of::<Vec<Run>>());

/// Homogeneous child slice of an [`InternalNode`].
///
/// All children of an internal node sit at the same height, so a height-2
/// internal node holds only [`LeafNode`]s and a height-3+ internal node holds
/// only [`InternalNode`]s.
#[derive(Debug, Clone)]
enum Children {
    Leaves(Vec<LeafNode>),
    Internals(Vec<InternalNode>),
}

/// Internal node holding same-height child subtrees plus a parallel array of
/// their cached summaries (`children.len() == summaries.len()`).
#[derive(Debug, Clone)]
struct InternalNode {
    children: Children,
    summaries: Vec<Summary>,
}

/// Root B-tree node: either a leaf or an internal subtree.
#[derive(Debug, Clone)]
enum Node {
    Leaf(LeafNode),
    Internal(InternalNode),
}

/// Outcome of a point update (`set`) on a node of type `N`: nothing structural,
/// an overflow split yielding a right sibling of the same node kind `N`, or an
/// underflow below `MIN`.
enum Mutation<N> {
    Done,
    Split { right: N, right_summary: Summary },
    Underflow,
}

impl LeafNode {
    #[inline]
    fn new() -> Self {
        Self { runs: Vec::new() }
    }

    #[inline]
    fn len(&self) -> usize {
        self.runs.len()
    }

    fn summary(&self) -> Summary {
        self.runs
            .iter()
            .fold(Summary::EMPTY, |acc, r| acc.add(Summary::of_run(r)))
    }

    #[inline]
    fn count(&self) -> usize {
        self.runs
            .iter()
            .fold(0usize, |acc, r| acc.saturating_add(r.count))
    }

    fn offset_of(&self, index: usize) -> f64 {
        // Whole runs before `index` contribute their total; the run `index`
        // lands inside contributes only the prefix, computed as
        // `consumed * extent` directly. That direct product is why a saturating
        // run total never costs a reachable offset any precision: the saturated
        // value is only ever added for runs entirely before `index`, which for
        // an unbounded tail cannot happen (nothing follows it).
        let mut acc = 0.0_f64;
        let mut remaining = index;
        for run in &self.runs {
            if remaining >= run.count {
                // Saturating, as `Summary::add` is: several runs can each reach
                // `f64::MAX`, and an unchecked sum would reach infinity while
                // the cached total stays finite.
                acc = finite_or_max(acc + run.total());
                remaining -= run.count;
            } else {
                return finite_or_max(acc + remaining as f64 * run.extent.extent());
            }
        }
        acc
    }

    #[cfg(test)]
    fn seek_offset(&self, offset: f64) -> (usize, f64) {
        let mut acc = 0.0_f64;
        let mut base = 0usize;
        for run in &self.runs {
            let e = run.extent.extent();
            let run_total = run.total();
            // Strictly-greater end means a zero-extent run at `offset` is
            // skipped in favour of the next real item: the half-open
            // `[start, end)` containment rule applied to the whole run at once.
            if acc + run_total > offset {
                let into_run = offset - acc;
                let local = ((into_run / e) as usize).min(run.count - 1);
                return (base + local, into_run - local as f64 * e);
            }
            acc = finite_or_max(acc + run_total);
            base += run.count;
        }
        let last_run = self
            .runs
            .last()
            .expect("BUG: leaf reached by seek is non-empty");
        let last = base - 1;
        (last, offset - (acc - last_run.extent.extent()))
    }

    fn seek_sorted(
        &self,
        offsets: &[f64],
        base_index: usize,
        base_offset: f64,
        out: &mut [(usize, f64)],
    ) {
        if offsets.is_empty() {
            return;
        }
        // One forward scan shared across all sorted offsets. Within the landing
        // run the item is found by division, not iteration, because a run may
        // cover `usize::MAX` items.
        let last_run = self.runs.len() - 1;
        let mut acc = base_offset;
        let mut r = 0usize;
        let mut base = base_index;
        for (slot, &off) in out.iter_mut().zip(offsets) {
            while r < last_run && acc + self.runs[r].total() <= off {
                acc = finite_or_max(acc + self.runs[r].total());
                base = base.saturating_add(self.runs[r].count);
                r += 1;
            }
            let run = &self.runs[r];
            let e = run.extent.extent();
            let into_run = off - acc;
            let local = if e > 0.0 {
                ((into_run / e) as usize).min(run.count - 1)
            } else {
                0
            };
            *slot = (base + local, into_run - local as f64 * e);
        }
    }

    /// Splits an over-full leaf in half, keeping the left half in `self` and
    /// returning `(right_half, right_summary)`.
    fn split(&mut self) -> (Self, Summary) {
        let mid = self.runs.len() / 2;
        let right = Self {
            runs: self.runs.split_off(mid),
        };
        let right_summary = right.summary();
        (right, right_summary)
    }

    /// Concatenates two leaves in order, coalescing across their seam and
    /// splitting in half if the combined runs exceed `MAX`.
    fn merge_or_split(mut left: Self, right: Self) -> (Self, Option<Self>) {
        for run in right.runs {
            push_coalesced(&mut left.runs, run);
        }
        if left.len() <= MAX {
            return (left, None);
        }
        let (right_half, _) = left.split();
        (left, Some(right_half))
    }

    fn set(&mut self, index: usize, item: ItemExtent) -> (ItemExtent, Mutation<Self>) {
        let mut before = 0usize;
        let mut target = None;
        for (i, run) in self.runs.iter().enumerate() {
            if index - before < run.count {
                target = Some((i, index - before, run.extent, run.count));
                break;
            }
            before += run.count;
        }
        let (slot, local, old, run_count) =
            target.expect("BUG: LeafNode::set index is bounded by the caller's assert");
        if old == item {
            return (old, Mutation::Done);
        }
        let mut rebuilt = Vec::with_capacity(self.runs.len() + 2);
        for (i, run) in self.runs.iter().enumerate() {
            if i != slot {
                push_coalesced(&mut rebuilt, *run);
                continue;
            }
            push_coalesced(
                &mut rebuilt,
                Run {
                    count: local,
                    extent: old,
                },
            );
            push_coalesced(
                &mut rebuilt,
                Run {
                    count: 1,
                    extent: item,
                },
            );
            push_coalesced(
                &mut rebuilt,
                Run {
                    count: run_count - local - 1,
                    extent: old,
                },
            );
        }
        self.runs = rebuilt;
        let mutation = if self.runs.len() > MAX {
            let (right, right_summary) = self.split();
            Mutation::Split {
                right,
                right_summary,
            }
        } else if self.runs.len() < MIN {
            Mutation::Underflow
        } else {
            Mutation::Done
        };
        (old, mutation)
    }

    fn get(&self, index: usize) -> &ItemExtent {
        let mut remaining = index;
        for run in &self.runs {
            if remaining < run.count {
                return &run.extent;
            }
            remaining -= run.count;
        }
        unreachable!("BUG: LeafNode::get's index is below the subtree's count")
    }

    fn run_at(&self, index: usize) -> (usize, Run) {
        let mut before = 0usize;
        for run in &self.runs {
            if index - before < run.count {
                return (before, *run);
            }
            before += run.count;
        }
        unreachable!("BUG: LeafNode::run_at's index is below the subtree's count")
    }

    fn for_each_run(&self, visit: &mut impl FnMut(&Run)) {
        self.runs.iter().for_each(visit);
    }

    fn measured_tally(&self) -> (usize, f64) {
        self.runs
            .iter()
            .filter(|run| run.extent.is_measured())
            .fold((0usize, 0.0_f64), |(count, total), run| {
                (
                    count.saturating_add(run.count),
                    total + run.count as f64 * run.extent.extent(),
                )
            })
    }

    #[cfg(test)]
    fn check_invariants(&self, is_root: bool) -> Result<(), String> {
        let len = self.len();
        if len > MAX {
            return Err(format!("node over MAX: len={len} MAX={MAX}"));
        }
        if !is_root && len < MIN {
            return Err(format!("non-root node under MIN: len={len} MIN={MIN}"));
        }
        for (i, run) in self.runs.iter().enumerate() {
            if run.count == 0 {
                return Err(format!("run {i} has count 0"));
            }
            if i > 0 && self.runs[i - 1].extent == run.extent {
                return Err(format!("runs {} and {i} are adjacent and equal", i - 1));
            }
        }
        Ok(())
    }
}

impl Children {
    #[inline]
    fn len(&self) -> usize {
        match self {
            Self::Leaves(leaves) => leaves.len(),
            Self::Internals(internals) => internals.len(),
        }
    }

    #[inline]
    fn child_len(&self, index: usize) -> usize {
        match self {
            Self::Leaves(leaves) => leaves[index].len(),
            Self::Internals(internals) => internals[index].len(),
        }
    }

    fn child_summary(&self, index: usize) -> Summary {
        match self {
            Self::Leaves(leaves) => leaves[index].summary(),
            Self::Internals(internals) => internals[index].summary(),
        }
    }

    fn split_off(&mut self, at: usize) -> Self {
        match self {
            Self::Leaves(leaves) => Self::Leaves(leaves.split_off(at)),
            Self::Internals(internals) => Self::Internals(internals.split_off(at)),
        }
    }

    fn append_same_height(&mut self, other: Self) {
        match (self, other) {
            (Self::Leaves(left), Self::Leaves(mut right)) => left.append(&mut right),
            (Self::Internals(left), Self::Internals(mut right)) => left.append(&mut right),
            _ => unreachable!("BUG: merged internal siblings share one height and child kind"),
        }
    }
}

impl InternalNode {
    #[inline]
    fn len(&self) -> usize {
        self.children.len()
    }

    fn summary(&self) -> Summary {
        self.summaries
            .iter()
            .fold(Summary::EMPTY, |acc, s| acc.add(*s))
    }

    #[inline]
    fn count(&self) -> usize {
        self.summaries
            .iter()
            .fold(0usize, |acc, s| acc.saturating_add(s.count))
    }

    fn offset_of(&self, index: usize) -> f64 {
        let mut acc = 0.0;
        let mut remaining = index;
        match &self.children {
            Children::Leaves(leaves) => {
                for (child, summ) in leaves.iter().zip(&self.summaries) {
                    if remaining >= summ.count {
                        acc = finite_or_max(acc + summ.total_extent);
                        remaining -= summ.count;
                    } else {
                        return finite_or_max(acc + child.offset_of(remaining));
                    }
                }
            }
            Children::Internals(internals) => {
                for (child, summ) in internals.iter().zip(&self.summaries) {
                    if remaining >= summ.count {
                        acc = finite_or_max(acc + summ.total_extent);
                        remaining -= summ.count;
                    } else {
                        return finite_or_max(acc + child.offset_of(remaining));
                    }
                }
            }
        }
        acc
    }

    #[cfg(test)]
    fn seek_offset(&self, offset: f64) -> (usize, f64) {
        let split = self.children.len() - 1;
        let mut acc = 0.0;
        let mut index_base = 0usize;
        match &self.children {
            Children::Leaves(leaves) => {
                for (child, summ) in leaves.iter().zip(&self.summaries).take(split) {
                    if acc + summ.total_extent > offset {
                        let (local, into) = child.seek_offset(offset - acc);
                        return (index_base + local, into);
                    }
                    acc = finite_or_max(acc + summ.total_extent);
                    index_base += summ.count;
                }
                let last = leaves.last().expect("BUG: internal node has >= 1 child");
                let (local, into) = last.seek_offset(offset - acc);
                (index_base + local, into)
            }
            Children::Internals(internals) => {
                for (child, summ) in internals.iter().zip(&self.summaries).take(split) {
                    if acc + summ.total_extent > offset {
                        let (local, into) = child.seek_offset(offset - acc);
                        return (index_base + local, into);
                    }
                    acc = finite_or_max(acc + summ.total_extent);
                    index_base += summ.count;
                }
                let last = internals.last().expect("BUG: internal node has >= 1 child");
                let (local, into) = last.seek_offset(offset - acc);
                (index_base + local, into)
            }
        }
    }

    fn seek_sorted(
        &self,
        offsets: &[f64],
        base_index: usize,
        base_offset: f64,
        out: &mut [(usize, f64)],
    ) {
        if offsets.is_empty() {
            return;
        }
        let split = self.children.len() - 1;
        let mut acc = base_offset;
        let mut idx = base_index;
        let mut start = 0usize;
        match &self.children {
            Children::Leaves(leaves) => {
                for (child, summ) in leaves.iter().zip(&self.summaries).take(split) {
                    if start == offsets.len() {
                        return;
                    }
                    let child_end = finite_or_max(acc + summ.total_extent);
                    let mut run = start;
                    while run < offsets.len() && offsets[run] < child_end {
                        run += 1;
                    }
                    if run > start {
                        child.seek_sorted(&offsets[start..run], idx, acc, &mut out[start..run]);
                        start = run;
                    }
                    acc = child_end;
                    idx += summ.count;
                }
                if start < offsets.len() {
                    let last = leaves.last().expect("BUG: internal node has >= 1 child");
                    last.seek_sorted(&offsets[start..], idx, acc, &mut out[start..]);
                }
            }
            Children::Internals(internals) => {
                for (child, summ) in internals.iter().zip(&self.summaries).take(split) {
                    if start == offsets.len() {
                        return;
                    }
                    let child_end = finite_or_max(acc + summ.total_extent);
                    let mut run = start;
                    while run < offsets.len() && offsets[run] < child_end {
                        run += 1;
                    }
                    if run > start {
                        child.seek_sorted(&offsets[start..run], idx, acc, &mut out[start..run]);
                        start = run;
                    }
                    acc = child_end;
                    idx += summ.count;
                }
                if start < offsets.len() {
                    let last = internals.last().expect("BUG: internal node has >= 1 child");
                    last.seek_sorted(&offsets[start..], idx, acc, &mut out[start..]);
                }
            }
        }
    }

    fn get(&self, index: usize) -> &ItemExtent {
        let mut remaining = index;
        match &self.children {
            Children::Leaves(leaves) => {
                for (child, summ) in leaves.iter().zip(&self.summaries) {
                    if remaining < summ.count {
                        return child.get(remaining);
                    }
                    remaining -= summ.count;
                }
            }
            Children::Internals(internals) => {
                for (child, summ) in internals.iter().zip(&self.summaries) {
                    if remaining < summ.count {
                        return child.get(remaining);
                    }
                    remaining -= summ.count;
                }
            }
        }
        unreachable!("BUG: InternalNode::get's index is below the subtree's count")
    }

    /// Picks which child holds subtree-local `index`, returning
    /// `(child_index, index_within_child)`.
    fn locate_child(&self, index: usize) -> (usize, usize) {
        let mut remaining = index;
        for (i, summ) in self.summaries.iter().enumerate() {
            if remaining < summ.count {
                return (i, remaining);
            }
            remaining -= summ.count;
        }
        unreachable!("BUG: locate_child's index is below the subtree's count")
    }

    /// Splits an over-full internal node in half, returning
    /// `(right_half, right_summary)`.
    fn split(&mut self) -> (Self, Summary) {
        let mid = self.summaries.len() / 2;
        let right = Self {
            children: self.children.split_off(mid),
            summaries: self.summaries.split_off(mid),
        };
        let right_summary = right.summary();
        (right, right_summary)
    }

    #[inline]
    fn split_if_over_max(&mut self) -> Option<(Self, Summary)> {
        (self.len() > MAX).then(|| self.split())
    }

    fn split_or_done(&mut self) -> Mutation<Self> {
        match self.split_if_over_max() {
            Some((right, right_summary)) => Mutation::Split {
                right,
                right_summary,
            },
            None => Mutation::Done,
        }
    }

    fn set(&mut self, index: usize, item: ItemExtent) -> (ItemExtent, Mutation<Self>) {
        let (child_index, local) = self.locate_child(index);
        match &mut self.children {
            Children::Leaves(leaves) => {
                let (old, child_mutation) = leaves[child_index].set(local, item);
                let mutation = match child_mutation {
                    Mutation::Done => {
                        self.summaries[child_index] = leaves[child_index].summary();
                        Mutation::Done
                    }
                    Mutation::Split {
                        right,
                        right_summary,
                    } => {
                        self.summaries[child_index] = leaves[child_index].summary();
                        leaves.insert(child_index + 1, right);
                        self.summaries.insert(child_index + 1, right_summary);
                        self.split_or_done()
                    }
                    Mutation::Underflow => self.rebalance_child(child_index),
                };
                (old, mutation)
            }
            Children::Internals(internals) => {
                let (old, child_mutation) = internals[child_index].set(local, item);
                let mutation = match child_mutation {
                    Mutation::Done => {
                        self.summaries[child_index] = internals[child_index].summary();
                        Mutation::Done
                    }
                    Mutation::Split {
                        right,
                        right_summary,
                    } => {
                        self.summaries[child_index] = internals[child_index].summary();
                        internals.insert(child_index + 1, right);
                        self.summaries.insert(child_index + 1, right_summary);
                        self.split_or_done()
                    }
                    Mutation::Underflow => self.rebalance_child(child_index),
                };
                (old, mutation)
            }
        }
    }

    /// Restores the `>= MIN` invariant for `children[child_index]` by borrowing
    /// from an adjacent sibling or merging with one.
    fn rebalance_child(&mut self, child_index: usize) -> Mutation<Self> {
        let len = self.len();
        let has_left = child_index > 0;
        let has_right = child_index + 1 < len;

        if has_left && self.children.child_len(child_index - 1) > MIN {
            self.borrow_from_left(child_index);
            if self.children.child_len(child_index) >= MIN {
                return Mutation::Done;
            }
        } else if has_right && self.children.child_len(child_index + 1) > MIN {
            self.borrow_from_right(child_index);
            if self.children.child_len(child_index) >= MIN {
                return Mutation::Done;
            }
        }

        if has_left {
            self.merge_pair(child_index - 1);
            self.underflow_or_done()
        } else if has_right {
            self.merge_pair(child_index);
            self.underflow_or_done()
        } else {
            Mutation::Done
        }
    }

    #[inline]
    fn underflow_or_done(&self) -> Mutation<Self> {
        if self.len() < MIN {
            Mutation::Underflow
        } else {
            Mutation::Done
        }
    }

    fn borrow_from_left(&mut self, child_index: usize) {
        let left_index = child_index - 1;
        while self.children.child_len(child_index) < MIN
            && self.children.child_len(left_index) > MIN
        {
            self.donate_left_to_right(left_index, child_index);
        }
        self.summaries[left_index] = self.children.child_summary(left_index);
        self.summaries[child_index] = self.children.child_summary(child_index);
    }

    fn donate_left_to_right(&mut self, left_index: usize, child_index: usize) {
        match &mut self.children {
            Children::Leaves(leaves) => {
                let donated = leaves[left_index]
                    .runs
                    .pop()
                    .expect("BUG: left sibling above MIN is non-empty");
                let dst = &mut leaves[child_index].runs;
                match dst.first_mut() {
                    Some(first) if first.extent == donated.extent => {
                        first.count = first.count.saturating_add(donated.count);
                    }
                    _ => dst.insert(0, donated),
                }
            }
            Children::Internals(internals) => {
                let (left_half, right_half) = internals.split_at_mut(child_index);
                let src = &mut left_half[left_index];
                let dst = &mut right_half[0];
                let donated_summary = src
                    .summaries
                    .pop()
                    .expect("BUG: parallel arrays stay in lockstep");
                match (&mut src.children, &mut dst.children) {
                    (Children::Leaves(sc), Children::Leaves(dc)) => {
                        let donated = sc.pop().expect("BUG: left sibling above MIN is non-empty");
                        dc.insert(0, donated);
                    }
                    (Children::Internals(sc), Children::Internals(dc)) => {
                        let donated = sc.pop().expect("BUG: left sibling above MIN is non-empty");
                        dc.insert(0, donated);
                    }
                    _ => unreachable!("BUG: internal siblings share one height and child kind"),
                }
                dst.summaries.insert(0, donated_summary);
            }
        }
    }

    fn borrow_from_right(&mut self, child_index: usize) {
        let right_index = child_index + 1;
        while self.children.child_len(child_index) < MIN
            && self.children.child_len(right_index) > MIN
        {
            self.donate_right_to_left(child_index, right_index);
        }
        self.summaries[child_index] = self.children.child_summary(child_index);
        self.summaries[right_index] = self.children.child_summary(right_index);
    }

    fn donate_right_to_left(&mut self, child_index: usize, right_index: usize) {
        match &mut self.children {
            Children::Leaves(leaves) => {
                let donated = leaves[right_index].runs.remove(0);
                push_coalesced(&mut leaves[child_index].runs, donated);
            }
            Children::Internals(internals) => {
                let (left_half, right_half) = internals.split_at_mut(right_index);
                let dst = &mut left_half[child_index];
                let src = &mut right_half[0];
                let donated_summary = src.summaries.remove(0);
                match (&mut dst.children, &mut src.children) {
                    (Children::Leaves(dc), Children::Leaves(sc)) => {
                        dc.push(sc.remove(0));
                    }
                    (Children::Internals(dc), Children::Internals(sc)) => {
                        dc.push(sc.remove(0));
                    }
                    _ => unreachable!("BUG: internal siblings share one height and child kind"),
                }
                dst.summaries.push(donated_summary);
            }
        }
    }

    fn merge_pair(&mut self, left_index: usize) {
        self.summaries.remove(left_index + 1);
        match &mut self.children {
            Children::Leaves(leaves) => {
                let right = leaves.remove(left_index + 1);
                for run in right.runs {
                    push_coalesced(&mut leaves[left_index].runs, run);
                }
                self.summaries[left_index] = leaves[left_index].summary();
            }
            Children::Internals(internals) => {
                let mut right = internals.remove(left_index + 1);
                internals[left_index]
                    .children
                    .append_same_height(right.children);
                internals[left_index].summaries.append(&mut right.summaries);
                self.summaries[left_index] = internals[left_index].summary();
            }
        }
    }

    fn merge_or_split(mut left: Self, mut right: Self) -> (Self, Option<Self>) {
        left.children.append_same_height(right.children);
        left.summaries.append(&mut right.summaries);
        if left.len() <= MAX {
            return (left, None);
        }
        let (right_half, _) = left.split();
        (left, Some(right_half))
    }

    fn adopt_internal_split(
        &mut self,
        child_index: usize,
        split: Option<(Self, Summary)>,
    ) -> Option<(Self, Summary)> {
        self.summaries[child_index] = self.children.child_summary(child_index);
        if let Some((right, right_summary)) = split {
            let Children::Internals(internals) = &mut self.children else {
                unreachable!("BUG: an internal child split belongs to a height >= 3 parent")
            };
            internals.insert(child_index + 1, right);
            self.summaries.insert(child_index + 1, right_summary);
            return self.split_if_over_max();
        }
        None
    }

    /// Hangs a leaf (height 1) after the last item of this internal subtree on
    /// its right spine.
    fn append_leaf(&mut self, sub: LeafNode) -> Option<(Self, Summary)> {
        match &mut self.children {
            Children::Internals(internals) => {
                let last = internals.len() - 1;
                let split = internals[last].append_leaf(sub);
                self.adopt_internal_split(last, split)
            }
            Children::Leaves(leaves) => {
                if sub.len() >= MIN {
                    self.summaries.push(sub.summary());
                    leaves.push(sub);
                } else {
                    let prev = leaves
                        .pop()
                        .expect("BUG: an internal node has at least one child");
                    self.summaries.pop();
                    let (merged, rest) = LeafNode::merge_or_split(prev, sub);
                    self.summaries.push(merged.summary());
                    leaves.push(merged);
                    if let Some(rest) = rest {
                        self.summaries.push(rest.summary());
                        leaves.push(rest);
                    }
                }
                self.split_if_over_max()
            }
        }
    }

    /// Hangs a leaf (height 1) before the first item of this internal subtree
    /// on its left spine.
    fn prepend_leaf(&mut self, sub: LeafNode) -> Option<(Self, Summary)> {
        match &mut self.children {
            Children::Internals(internals) => {
                let split = internals[0].prepend_leaf(sub);
                self.adopt_internal_split(0, split)
            }
            Children::Leaves(leaves) => {
                if sub.len() >= MIN {
                    self.summaries.insert(0, sub.summary());
                    leaves.insert(0, sub);
                } else {
                    let next = leaves.remove(0);
                    self.summaries.remove(0);
                    let (merged, rest) = LeafNode::merge_or_split(sub, next);
                    if let Some(rest) = rest {
                        self.summaries.insert(0, rest.summary());
                        leaves.insert(0, rest);
                    }
                    self.summaries.insert(0, merged.summary());
                    leaves.insert(0, merged);
                }
                self.split_if_over_max()
            }
        }
    }

    /// Hangs `sub` (an internal tree of `sub_height >= 2`) after the last item
    /// of this internal subtree of `height > sub_height` on its right spine.
    fn append_internal(
        &mut self,
        height: usize,
        sub: Self,
        sub_height: usize,
    ) -> Option<(Self, Summary)> {
        debug_assert!(
            height > sub_height && sub_height >= 2,
            "append_internal descends to a lower internal height"
        );
        if height > sub_height + 1 {
            let Children::Internals(internals) = &mut self.children else {
                unreachable!("BUG: height > 3 holds internal children")
            };
            let last = internals.len() - 1;
            let split = internals[last].append_internal(height - 1, sub, sub_height);
            return self.adopt_internal_split(last, split);
        }
        let Children::Internals(internals) = &mut self.children else {
            unreachable!("BUG: height >= 3 holds internal children")
        };
        if sub.len() >= MIN {
            self.summaries.push(sub.summary());
            internals.push(sub);
        } else {
            let prev = internals
                .pop()
                .expect("BUG: an internal node has at least one child");
            self.summaries.pop();
            let (merged, rest) = Self::merge_or_split(prev, sub);
            self.summaries.push(merged.summary());
            internals.push(merged);
            if let Some(rest) = rest {
                self.summaries.push(rest.summary());
                internals.push(rest);
            }
        }
        self.split_if_over_max()
    }

    /// Hangs `sub` (an internal tree of `sub_height >= 2`) before the first
    /// item of this internal subtree of `height > sub_height` on its left spine.
    fn prepend_internal(
        &mut self,
        height: usize,
        sub: Self,
        sub_height: usize,
    ) -> Option<(Self, Summary)> {
        debug_assert!(
            height > sub_height && sub_height >= 2,
            "prepend_internal descends to a lower internal height"
        );
        if height > sub_height + 1 {
            let Children::Internals(internals) = &mut self.children else {
                unreachable!("BUG: height > 3 holds internal children")
            };
            let split = internals[0].prepend_internal(height - 1, sub, sub_height);
            return self.adopt_internal_split(0, split);
        }
        let Children::Internals(internals) = &mut self.children else {
            unreachable!("BUG: height >= 3 holds internal children")
        };
        if sub.len() >= MIN {
            self.summaries.insert(0, sub.summary());
            internals.insert(0, sub);
        } else {
            let next = internals.remove(0);
            self.summaries.remove(0);
            let (merged, rest) = Self::merge_or_split(sub, next);
            if let Some(rest) = rest {
                self.summaries.insert(0, rest.summary());
                internals.insert(0, rest);
            }
            self.summaries.insert(0, merged.summary());
            internals.insert(0, merged);
        }
        self.split_if_over_max()
    }

    fn run_at(&self, index: usize) -> (usize, Run) {
        let mut before = 0usize;
        match &self.children {
            Children::Leaves(leaves) => {
                for (child, summary) in leaves.iter().zip(&self.summaries) {
                    if index - before < summary.count {
                        let (start, run) = child.run_at(index - before);
                        return (before + start, run);
                    }
                    before += summary.count;
                }
            }
            Children::Internals(internals) => {
                for (child, summary) in internals.iter().zip(&self.summaries) {
                    if index - before < summary.count {
                        let (start, run) = child.run_at(index - before);
                        return (before + start, run);
                    }
                    before += summary.count;
                }
            }
        }
        unreachable!("BUG: InternalNode::run_at's index is below the subtree's count")
    }

    fn for_each_run(&self, visit: &mut impl FnMut(&Run)) {
        match &self.children {
            Children::Leaves(leaves) => {
                for child in leaves {
                    child.for_each_run(visit);
                }
            }
            Children::Internals(internals) => {
                for child in internals {
                    child.for_each_run(visit);
                }
            }
        }
    }

    fn measured_tally(&self) -> (usize, f64) {
        match &self.children {
            Children::Leaves(leaves) => {
                leaves
                    .iter()
                    .fold((0usize, 0.0_f64), |(count, total), child| {
                        let (c, t) = child.measured_tally();
                        (count.saturating_add(c), total + t)
                    })
            }
            Children::Internals(internals) => {
                internals
                    .iter()
                    .fold((0usize, 0.0_f64), |(count, total), child| {
                        let (c, t) = child.measured_tally();
                        (count.saturating_add(c), total + t)
                    })
            }
        }
    }

    fn depth(&self) -> usize {
        match &self.children {
            Children::Leaves(_) => 2,
            Children::Internals(internals) => 1 + internals[0].depth(),
        }
    }

    #[cfg(test)]
    fn leaf_depth(&self) -> Result<usize, String> {
        match &self.children {
            Children::Leaves(leaves) => {
                if leaves.is_empty() {
                    return Err("internal node with no children".to_string());
                }
                Ok(2)
            }
            Children::Internals(internals) => {
                let mut depths = internals.iter().map(Self::leaf_depth);
                let first = depths
                    .next()
                    .ok_or_else(|| "internal node with no children".to_string())??;
                for depth in depths {
                    let depth = depth?;
                    if depth != first {
                        return Err(format!("children at depths {first} and {depth}"));
                    }
                }
                Ok(first + 1)
            }
        }
    }

    #[cfg(test)]
    fn check_invariants(&self, is_root: bool) -> Result<(), String> {
        let len = self.len();
        if len > MAX {
            return Err(format!("node over MAX: len={len} MAX={MAX}"));
        }
        if !is_root && len < MIN {
            return Err(format!("non-root node under MIN: len={len} MIN={MIN}"));
        }
        if is_root && len == 0 {
            return Err("empty root must be a leaf".to_string());
        }
        if is_root && len == 1 {
            return Err("internal root with a single child".to_string());
        }
        if len != self.summaries.len() {
            return Err("children/summaries length mismatch".to_string());
        }
        if len == 0 {
            return Err("internal node with no children".to_string());
        }
        match &self.children {
            Children::Leaves(leaves) => {
                for (child, cached) in leaves.iter().zip(&self.summaries) {
                    let actual = child.summary();
                    if actual.count != cached.count {
                        return Err(format!(
                            "cached count {} != actual {}",
                            cached.count, actual.count
                        ));
                    }
                    if (actual.total_extent - cached.total_extent).abs() > 1e-3 {
                        return Err(format!(
                            "cached extent {} != actual {}",
                            cached.total_extent, actual.total_extent
                        ));
                    }
                    child.check_invariants(false)?;
                }
            }
            Children::Internals(internals) => {
                for (child, cached) in internals.iter().zip(&self.summaries) {
                    let actual = child.summary();
                    if actual.count != cached.count {
                        return Err(format!(
                            "cached count {} != actual {}",
                            cached.count, actual.count
                        ));
                    }
                    if (actual.total_extent - cached.total_extent).abs() > 1e-3 {
                        return Err(format!(
                            "cached extent {} != actual {}",
                            cached.total_extent, actual.total_extent
                        ));
                    }
                    child.check_invariants(false)?;
                }
            }
        }
        Ok(())
    }
}

impl Node {
    #[inline]
    fn new_leaf() -> Self {
        Self::Leaf(LeafNode::new())
    }

    fn summary(&self) -> Summary {
        match self {
            Self::Leaf(leaf) => leaf.summary(),
            Self::Internal(internal) => internal.summary(),
        }
    }

    #[inline]
    fn count(&self) -> usize {
        match self {
            Self::Leaf(leaf) => leaf.count(),
            Self::Internal(internal) => internal.count(),
        }
    }

    fn offset_of(&self, index: usize) -> f64 {
        match self {
            Self::Leaf(leaf) => leaf.offset_of(index),
            Self::Internal(internal) => internal.offset_of(index),
        }
    }

    #[cfg(test)]
    fn seek_offset(&self, offset: f64) -> (usize, f64) {
        match self {
            Self::Leaf(leaf) => leaf.seek_offset(offset),
            Self::Internal(internal) => internal.seek_offset(offset),
        }
    }

    fn seek_sorted(
        &self,
        offsets: &[f64],
        base_index: usize,
        base_offset: f64,
        out: &mut [(usize, f64)],
    ) {
        debug_assert_eq!(offsets.len(), out.len());
        match self {
            Self::Leaf(leaf) => leaf.seek_sorted(offsets, base_index, base_offset, out),
            Self::Internal(internal) => {
                internal.seek_sorted(offsets, base_index, base_offset, out);
            }
        }
    }

    fn get(&self, index: usize) -> &ItemExtent {
        match self {
            Self::Leaf(leaf) => leaf.get(index),
            Self::Internal(internal) => internal.get(index),
        }
    }

    fn run_at(&self, index: usize) -> (usize, Run) {
        match self {
            Self::Leaf(leaf) => leaf.run_at(index),
            Self::Internal(internal) => internal.run_at(index),
        }
    }

    fn for_each_run(&self, visit: &mut impl FnMut(&Run)) {
        match self {
            Self::Leaf(leaf) => leaf.for_each_run(visit),
            Self::Internal(internal) => internal.for_each_run(visit),
        }
    }

    #[cfg(test)]
    fn depth(&self) -> usize {
        match self {
            Self::Leaf(_) => 1,
            Self::Internal(internal) => internal.depth(),
        }
    }

    #[cfg(test)]
    fn leaf_depth(&self) -> Result<usize, String> {
        match self {
            Self::Leaf(_) => Ok(1),
            Self::Internal(internal) => internal.leaf_depth(),
        }
    }

    #[cfg(test)]
    fn check_invariants(&self, is_root: bool) -> Result<(), String> {
        match self {
            Self::Leaf(leaf) => leaf.check_invariants(is_root),
            Self::Internal(internal) => internal.check_invariants(is_root),
        }
    }
}

/// Splits `n` entries into consecutive chunk sizes for one bulk-load level,
/// where every chunk is in `[MIN, MAX]`, except when there is a single chunk
/// (`n <= MAX`), which may be smaller and becomes the relaxed root.
fn balanced_chunk_sizes(n: usize) -> Vec<usize> {
    if n <= MAX {
        return vec![n];
    }
    let mut sizes = Vec::with_capacity(n.div_ceil(MAX));
    let mut remaining = n;
    while remaining > MAX {
        // Hold back `MIN` so the loop never strands a sub-`MIN` final chunk: the
        // last `MAX`-chunk plus the tail are split evenly once `remaining` is in
        // `(MAX, MAX + MIN]`.
        if remaining <= MAX + MIN {
            let left = remaining / 2;
            sizes.push(left);
            sizes.push(remaining - left);
            return sizes;
        }
        sizes.push(MAX);
        remaining -= MAX;
    }
    sizes.push(remaining);
    sizes
}

/// What an [`ExtentTree::splice`] removed and inserted: the virtualizer's
/// measured tally moves by the first two fields, and its anchor correction is
/// made of the extents, each summed over the edit's own runs.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct SpliceTally {
    /// Measured items that left: the removed range and what fell off the far
    /// end.
    pub(super) dropped_measured: usize,
    /// The total extent of those measured items.
    pub(super) dropped_measured_total: f64,
    /// The extent of the first `prefix` removed items, run by run.
    pub(super) removed_prefix_extent: f64,
    /// How many inserted items the tree holds: all of them, unless the count
    /// reached `usize::MAX`.
    pub(super) inserted: usize,
    /// Their total extent.
    pub(super) inserted_extent: f64,
}

/// A tree cut from an [`ExtentTree`] by [`split_piece`], or about to be joined
/// into one by [`join`]: either a height-1 leaf or an internal root of
/// `height >= 2`.
enum Piece {
    Leaf(LeafNode),
    Internal {
        node: InternalNode,
        /// Depth of every leaf under `node` (`>= 2`).
        height: usize,
    },
}

impl Piece {
    fn empty() -> Self {
        Self::Leaf(LeafNode::new())
    }

    fn leaf(runs: Vec<Run>) -> Self {
        Self::Leaf(LeafNode { runs })
    }

    fn of_root(root: Node) -> Self {
        match root {
            Node::Leaf(leaf) => Self::Leaf(leaf),
            Node::Internal(node) => {
                let height = node.depth();
                Self::Internal { node, height }
            }
        }
    }

    fn into_node(self) -> Node {
        match self {
            Self::Leaf(leaf) => Node::Leaf(leaf),
            Self::Internal { node, .. } => Node::Internal(node),
        }
    }

    fn over_leaves(mut leaves: Vec<LeafNode>, summaries: Vec<Summary>) -> Self {
        match leaves.len() {
            0 => Self::empty(),
            1 => Self::Leaf(leaves.pop().expect("BUG: matched one leaf child")),
            _ => Self::Internal {
                node: InternalNode {
                    children: Children::Leaves(leaves),
                    summaries,
                },
                height: 2,
            },
        }
    }

    fn over_internals(
        mut internals: Vec<InternalNode>,
        summaries: Vec<Summary>,
        height: usize,
    ) -> Self {
        match internals.len() {
            0 => Self::empty(),
            1 => Self::Internal {
                node: internals.pop().expect("BUG: matched one internal child"),
                height: height - 1,
            },
            _ => Self::Internal {
                node: InternalNode {
                    children: Children::Internals(internals),
                    summaries,
                },
                height,
            },
        }
    }

    fn grown_internal(
        root: InternalNode,
        split: Option<(InternalNode, Summary)>,
        height: usize,
    ) -> Self {
        match split {
            Some((right, right_summary)) => Self::Internal {
                node: InternalNode {
                    summaries: vec![root.summary(), right_summary],
                    children: Children::Internals(vec![root, right]),
                },
                height: height + 1,
            },
            None => Self::Internal { node: root, height },
        }
    }

    fn is_empty(&self) -> bool {
        match self {
            Self::Leaf(leaf) => leaf.runs.is_empty(),
            Self::Internal { .. } => false,
        }
    }

    fn for_each_run(&self, visit: &mut impl FnMut(&Run)) {
        match self {
            Self::Leaf(leaf) => leaf.for_each_run(visit),
            Self::Internal { node, .. } => node.for_each_run(visit),
        }
    }

    fn measured_tally(&self) -> (usize, f64) {
        match self {
            Self::Leaf(leaf) => leaf.measured_tally(),
            Self::Internal { node, .. } => node.measured_tally(),
        }
    }
}

fn split_leaf(leaf: LeafNode, index: usize) -> (Piece, Piece) {
    let mut left = Vec::with_capacity(leaf.runs.len());
    let mut right = Vec::with_capacity(leaf.runs.len());
    let mut before = 0usize;
    for run in leaf.runs {
        let kept = index.saturating_sub(before).min(run.count);
        push_coalesced(
            &mut left,
            Run {
                count: kept,
                extent: run.extent,
            },
        );
        push_coalesced(
            &mut right,
            Run {
                count: run.count - kept,
                extent: run.extent,
            },
        );
        before = before.saturating_add(run.count);
    }
    (Piece::leaf(left), Piece::leaf(right))
}

fn split_internal(mut node: InternalNode, height: usize, index: usize) -> (Piece, Piece) {
    let mut remaining = index;
    let mut cut_at = None;
    for (i, summary) in node.summaries.iter().enumerate() {
        if remaining < summary.count {
            cut_at = Some(i);
            break;
        }
        remaining -= summary.count;
    }
    let Some(cut_at) = cut_at else {
        return (Piece::Internal { node, height }, Piece::empty());
    };
    let right_summaries = node.summaries.split_off(cut_at + 1);
    node.summaries.pop();
    match node.children {
        Children::Leaves(mut leaves) => {
            let right_leaves = leaves.split_off(cut_at + 1);
            let cut = leaves
                .pop()
                .expect("BUG: the leaf holding the cut is in the left part");
            let (cut_left, cut_right) = split_leaf(cut, remaining);
            (
                join(Piece::over_leaves(leaves, node.summaries), cut_left),
                join(cut_right, Piece::over_leaves(right_leaves, right_summaries)),
            )
        }
        Children::Internals(mut internals) => {
            let right_internals = internals.split_off(cut_at + 1);
            let cut = internals
                .pop()
                .expect("BUG: the child holding the cut is in the left part");
            let (cut_left, cut_right) = split_internal(cut, height - 1, remaining);
            (
                join(
                    Piece::over_internals(internals, node.summaries, height),
                    cut_left,
                ),
                join(
                    cut_right,
                    Piece::over_internals(right_internals, right_summaries, height),
                ),
            )
        }
    }
}

/// Cuts `piece` at its local `index` into the items before it and the items
/// from it on, in `O(log n)`.
fn split_piece(piece: Piece, index: usize) -> (Piece, Piece) {
    match piece {
        Piece::Leaf(leaf) => split_leaf(leaf, index),
        Piece::Internal { node, height } => split_internal(node, height, index),
    }
}

/// Concatenates two trees, every item of `left` before every item of `right`.
fn join(left: Piece, right: Piece) -> Piece {
    if left.is_empty() {
        return right;
    }
    if right.is_empty() {
        return left;
    }
    match (left, right) {
        (Piece::Leaf(left), Piece::Leaf(right)) => match LeafNode::merge_or_split(left, right) {
            (leaf, None) => Piece::Leaf(leaf),
            (first, Some(second)) => Piece::Internal {
                node: InternalNode {
                    summaries: vec![first.summary(), second.summary()],
                    children: Children::Leaves(vec![first, second]),
                },
                height: 2,
            },
        },
        (Piece::Internal { mut node, height }, Piece::Leaf(right)) => {
            let split = node.append_leaf(right);
            Piece::grown_internal(node, split, height)
        }
        (Piece::Leaf(left), Piece::Internal { mut node, height }) => {
            let split = node.prepend_leaf(left);
            Piece::grown_internal(node, split, height)
        }
        (
            Piece::Internal {
                node: left,
                height: left_height,
            },
            Piece::Internal {
                node: right,
                height: right_height,
            },
        ) => match left_height.cmp(&right_height) {
            std::cmp::Ordering::Equal => match InternalNode::merge_or_split(left, right) {
                (node, None) => Piece::Internal {
                    node,
                    height: left_height,
                },
                (first, Some(second)) => Piece::Internal {
                    node: InternalNode {
                        summaries: vec![first.summary(), second.summary()],
                        children: Children::Internals(vec![first, second]),
                    },
                    height: left_height + 1,
                },
            },
            std::cmp::Ordering::Greater => {
                let mut root = left;
                let split = root.append_internal(left_height, right, right_height);
                Piece::grown_internal(root, split, left_height)
            }
            std::cmp::Ordering::Less => {
                let mut root = right;
                let split = root.prepend_internal(right_height, left, left_height);
                Piece::grown_internal(root, split, right_height)
            }
        },
    }
}

/// A balanced, augmented B+-tree over per-item extents.
///
/// Owns a single root [`Node`]. Seeks, offsets and point updates are
/// `O(log n)`, and a splice is `O(log n)` plus the runs it removes (worst case
/// as well as average: the tree is balanced by construction, so there is no
/// degenerate-shape worst case the way an unbalanced BST would have). The bulk
/// reshapes (`resize`, `invalidate_from`, `rehint_unmeasured`) walk every
/// run, `O(runs)`.
#[derive(Debug, Clone)]
pub(super) struct ExtentTree {
    root: Node,
}

impl ExtentTree {
    /// Builds a tree from `count` items produced by `make`, each at `index`.
    #[cfg(test)]
    pub(super) fn from_fn(count: usize, mut make: impl FnMut(usize) -> ItemExtent) -> Self {
        let mut runs: Vec<Run> = Vec::new();
        for index in 0..count {
            push_coalesced(
                &mut runs,
                Run {
                    count: 1,
                    extent: make(index),
                },
            );
        }
        Self::from_runs(runs)
    }

    /// Builds a tree of `count` items that all carry `extent`, in `O(1)`.
    pub(super) fn uniform(count: usize, extent: ItemExtent) -> Self {
        Self::from_runs(if count == 0 {
            Vec::new()
        } else {
            vec![Run { count, extent }]
        })
    }

    /// Bulk-loads a tree from `runs` bottom-up, in `O(runs)`.
    fn from_runs(runs: Vec<Run>) -> Self {
        if runs.is_empty() {
            return Self {
                root: Node::new_leaf(),
            };
        }
        let run_count = runs.len();
        let mut iter = runs.into_iter();
        let mut leaves: Vec<LeafNode> = balanced_chunk_sizes(run_count)
            .into_iter()
            .map(|size| LeafNode {
                runs: iter.by_ref().take(size).collect(),
            })
            .collect();

        if leaves.len() == 1 {
            return Self {
                root: Node::Leaf(leaves.pop().expect("BUG: one leaf chunk")),
            };
        }

        let mut leaf_iter = leaves.into_iter();
        let mut internals: Vec<InternalNode> = balanced_chunk_sizes(leaf_iter.len())
            .into_iter()
            .map(|size| {
                let chunk: Vec<LeafNode> = leaf_iter.by_ref().take(size).collect();
                let summaries: Vec<Summary> = chunk.iter().map(LeafNode::summary).collect();
                InternalNode {
                    children: Children::Leaves(chunk),
                    summaries,
                }
            })
            .collect();

        while internals.len() > 1 {
            let mut node_iter = internals.into_iter();
            internals = balanced_chunk_sizes(node_iter.len())
                .into_iter()
                .map(|size| {
                    let chunk: Vec<InternalNode> = node_iter.by_ref().take(size).collect();
                    let summaries: Vec<Summary> = chunk.iter().map(InternalNode::summary).collect();
                    InternalNode {
                        children: Children::Internals(chunk),
                        summaries,
                    }
                })
                .collect();
        }

        Self {
            root: Node::Internal(
                internals
                    .pop()
                    .expect("BUG: a multi-leaf run list yields one internal root"),
            ),
        }
    }

    /// Collects every run in index order, coalescing across leaf boundaries.
    fn collect_runs(node: &Node, out: &mut Vec<Run>) {
        node.for_each_run(&mut |run| push_coalesced(out, *run));
    }

    /// Replaces the estimate carried by every still-unmeasured item, leaving
    /// measured extents alone.
    pub(super) fn rehint_unmeasured(&mut self, hint: f64) {
        let mut runs = Vec::new();
        Self::collect_runs(&self.root, &mut runs);
        let mut rebuilt = Vec::with_capacity(runs.len());
        for run in runs {
            let extent = match run.extent {
                ItemExtent::Unmeasured { .. } => ItemExtent::Unmeasured { hint },
                measured @ ItemExtent::Measured { .. } => measured,
            };
            push_coalesced(
                &mut rebuilt,
                Run {
                    count: run.count,
                    extent,
                },
            );
        }
        *self = Self::from_runs(rebuilt);
    }

    /// Resizes to `n` items in `O(runs)`, reporting `(measured items dropped,
    /// their total extent)`.
    pub(super) fn resize(&mut self, n: usize, hint: f64) -> (usize, f64) {
        let len = self.len();
        if n == len {
            return (0, 0.0);
        }
        let mut runs = Vec::new();
        Self::collect_runs(&self.root, &mut runs);
        let mut rebuilt = Vec::with_capacity(runs.len() + 1);
        let mut dropped_count = 0usize;
        let mut dropped_total = 0.0_f64;

        if n > len {
            for run in runs {
                push_coalesced(&mut rebuilt, run);
            }
            push_coalesced(
                &mut rebuilt,
                Run {
                    count: n - len,
                    extent: ItemExtent::Unmeasured { hint },
                },
            );
        } else {
            let mut before = 0usize;
            for run in runs {
                let kept = n.saturating_sub(before).min(run.count);
                let discarded = run.count - kept;
                if discarded > 0 && run.extent.is_measured() {
                    dropped_count = dropped_count.saturating_add(discarded);
                    dropped_total += discarded as f64 * run.extent.extent();
                }
                push_coalesced(
                    &mut rebuilt,
                    Run {
                        count: kept,
                        extent: run.extent,
                    },
                );
                before += run.count;
            }
        }
        *self = Self::from_runs(rebuilt);
        (dropped_count, dropped_total)
    }

    /// Resets every item from `index` onward to unmeasured with `hint`,
    /// reporting `(how many measured items were dropped, their total extent)`.
    pub(super) fn invalidate_from(&mut self, index: usize, hint: f64) -> (usize, f64) {
        let len = self.len();
        if index >= len {
            return (0, 0.0);
        }
        let mut runs = Vec::new();
        Self::collect_runs(&self.root, &mut runs);
        let mut rebuilt = Vec::with_capacity(runs.len() + 1);
        let mut before = 0usize;
        let mut dropped_count = 0usize;
        let mut dropped_total = 0.0_f64;
        for run in runs {
            let kept = index.saturating_sub(before).min(run.count);
            let discarded = run.count - kept;
            if discarded > 0 && run.extent.is_measured() {
                dropped_count = dropped_count.saturating_add(discarded);
                dropped_total += discarded as f64 * run.extent.extent();
            }
            push_coalesced(
                &mut rebuilt,
                Run {
                    count: kept,
                    extent: run.extent,
                },
            );
            before += run.count;
        }
        push_coalesced(
            &mut rebuilt,
            Run {
                count: len - index,
                extent: ItemExtent::Unmeasured { hint },
            },
        );
        *self = Self::from_runs(rebuilt);
        (dropped_count, dropped_total)
    }

    /// Replaces the `removed` items from `at` with `inserted` items that all
    /// carry `extent`, and reports what left and what arrived ([`SpliceTally`]).
    ///
    /// # Panics
    /// Panics if `at + removed > len()` or `prefix > removed`; the
    /// virtualizer clamps both before it calls.
    pub(super) fn splice(
        &mut self,
        at: usize,
        removed: usize,
        inserted: usize,
        extent: ItemExtent,
        prefix: usize,
    ) -> SpliceTally {
        let len = self.len();
        assert!(
            at <= len && removed <= len - at && prefix <= removed,
            "BUG: the virtualizer clamps a splice's range before the tree sees it"
        );
        if removed == 0 && inserted == 0 {
            return SpliceTally::default();
        }
        let edit_end = at + removed;
        let (cut_end, after) = if edit_end < len {
            let (start, run) = self.root.run_at(edit_end);
            (start + run.count, run.extent)
        } else {
            (len, extent)
        };
        let trail = cut_end - edit_end;

        let root = std::mem::replace(&mut self.root, Node::new_leaf());
        let (head, rest) = split_piece(Piece::of_root(root), at);
        let (cut, tail) = split_piece(rest, cut_end - at);

        let mut tally = SpliceTally::default();
        let mut position = 0usize;
        cut.for_each_run(&mut |run| {
            let from = position;
            let run_end = position + run.count;
            let to = run_end.min(removed);
            if from < to && run.extent.is_measured() {
                tally.dropped_measured += to - from;
                tally.dropped_measured_total += (to - from) as f64 * run.extent.extent();
            }
            let to = run_end.min(prefix);
            if from < to {
                let part = Run {
                    count: to - from,
                    extent: run.extent,
                };
                tally.removed_prefix_extent =
                    finite_or_max(tally.removed_prefix_extent + part.total());
            }
            position = run_end;
        });

        let room = usize::MAX - at;
        tally.inserted = inserted.min(room);
        let trail_kept = trail.min(room - tally.inserted);
        if trail_kept < trail && after.is_measured() {
            tally.dropped_measured += trail - trail_kept;
            tally.dropped_measured_total += (trail - trail_kept) as f64 * after.extent();
        }
        let tail_len = len - cut_end;
        let tail_kept = tail_len.min(room - tally.inserted - trail_kept);
        let tail = if tail_kept < tail_len {
            let (kept, beyond) = split_piece(tail, tail_kept);
            let (beyond_count, beyond_total) = beyond.measured_tally();
            tally.dropped_measured += beyond_count;
            tally.dropped_measured_total += beyond_total;
            kept
        } else {
            tail
        };

        let inserted_run = Run {
            count: tally.inserted,
            extent,
        };
        tally.inserted_extent = if tally.inserted == 0 {
            0.0
        } else {
            inserted_run.total()
        };
        let mut middle = Vec::with_capacity(2);
        for run in [
            inserted_run,
            Run {
                count: trail_kept,
                extent: after,
            },
        ] {
            push_coalesced(&mut middle, run);
        }
        self.root = join(join(head, Piece::leaf(middle)), tail).into_node();
        tally
    }

    /// Number of items in the tree.
    #[inline]
    pub(super) fn len(&self) -> usize {
        self.root.count()
    }

    /// Total extent of all items.
    #[inline]
    pub(super) fn total_extent(&self) -> f64 {
        self.root.summary().total_extent
    }

    /// Returns the item at `index`.
    ///
    /// # Panics
    /// Panics if `index >= len()`.
    #[inline]
    pub(super) fn get(&self, index: usize) -> &ItemExtent {
        debug_assert!(index < self.len(), "get index out of range");
        self.root.get(index)
    }

    /// Sum of extents of items in `[0, index)`. `offset_of(0) == 0.0`,
    /// `offset_of(len()) == total_extent()`.
    ///
    /// # Panics
    /// Panics if `index > len()`.
    #[inline]
    pub(super) fn offset_of(&self, index: usize) -> f64 {
        debug_assert!(index <= self.len(), "offset_of index out of range");
        self.root.offset_of(index)
    }

    /// Maps `offset` to `(index, offset_into_item)`. `offset` is clamped to
    /// `[0, total_extent()]`. Returns `(0, 0.0)` for an empty tree.
    #[cfg(test)]
    pub(super) fn seek_offset(&self, offset: f64) -> (usize, f64) {
        let count = self.len();
        if count == 0 {
            return (0, 0.0);
        }
        let total = self.total_extent();
        if offset <= 0.0 {
            return (0, 0.0);
        }
        if offset >= total {
            let last = count - 1;
            return (last, offset - self.offset_of(last));
        }
        self.root.seek_offset(offset)
    }

    /// Batched `seek_offset` for **ascending-sorted** `offsets`, writing each
    /// result to `out[k]`.
    pub(super) fn seek_sorted(&self, offsets: &[f64], out: &mut [(usize, f64)]) {
        debug_assert_eq!(offsets.len(), out.len(), "offsets/out length mismatch");
        debug_assert!(
            offsets.windows(2).all(|w| w[0] <= w[1]),
            "seek_sorted requires ascending offsets"
        );
        let count = self.len();
        if count == 0 {
            out.fill((0, 0.0));
            return;
        }
        let total = self.total_extent();
        let last = count - 1;
        let lo = offsets.partition_point(|&o| o <= 0.0);
        let hi = offsets.partition_point(|&o| o < total).max(lo);
        let (head, rest) = out.split_at_mut(lo);
        head.fill((0, 0.0));
        let (mid, tail) = rest.split_at_mut(hi - lo);
        if !tail.is_empty() {
            let last_start = self.offset_of(last);
            for (slot, &o) in tail.iter_mut().zip(&offsets[hi..]) {
                *slot = (last, o - last_start);
            }
        }
        if !mid.is_empty() {
            self.root.seek_sorted(&offsets[lo..hi], 0, 0.0, mid);
        }
    }

    /// Replaces the item at `index`, returning the previous value.
    ///
    /// # Panics
    /// Panics if `index >= len()`.
    pub(super) fn set(&mut self, index: usize, item: ItemExtent) -> ItemExtent {
        assert!(index < self.len(), "set index out of range");
        let old = match &mut self.root {
            Node::Leaf(leaf) => {
                let (old, mutation) = leaf.set(index, item);
                if let Mutation::Split {
                    right,
                    right_summary,
                } = mutation
                {
                    let old_leaf = std::mem::replace(leaf, LeafNode::new());
                    let left_summary = old_leaf.summary();
                    self.root = Node::Internal(InternalNode {
                        children: Children::Leaves(vec![old_leaf, right]),
                        summaries: vec![left_summary, right_summary],
                    });
                }
                old
            }
            Node::Internal(internal) => {
                let (old, mutation) = internal.set(index, item);
                if let Mutation::Split {
                    right,
                    right_summary,
                } = mutation
                {
                    let old_internal = std::mem::replace(
                        internal,
                        InternalNode {
                            children: Children::Leaves(Vec::new()),
                            summaries: Vec::new(),
                        },
                    );
                    let left_summary = old_internal.summary();
                    *internal = InternalNode {
                        children: Children::Internals(vec![old_internal, right]),
                        summaries: vec![left_summary, right_summary],
                    };
                }
                old
            }
        };
        self.shrink_root_if_needed();
        old
    }

    /// Collapses a lone-child internal root into that child (the only place the
    /// tree height shrinks). Keeps the root a leaf when empty.
    fn shrink_root_if_needed(&mut self) {
        while let Node::Internal(internal) = &mut self.root {
            if internal.len() != 1 {
                break;
            }
            self.root = match &mut internal.children {
                Children::Leaves(leaves) => {
                    Node::Leaf(leaves.pop().expect("BUG: len()==1 has one leaf child"))
                }
                Children::Internals(internals) => Node::Internal(
                    internals
                        .pop()
                        .expect("BUG: len()==1 has one internal child"),
                ),
            };
        }
    }

    /// Depth of the tree (a fresh empty tree has depth 1).
    #[cfg(test)]
    pub(super) fn depth(&self) -> usize {
        self.root.depth()
    }

    /// How many run entries the leaves hold.
    #[cfg(test)]
    pub(super) fn run_count(&self) -> usize {
        let mut count = 0;
        self.root.for_each_run(&mut |_| count += 1);
        count
    }

    /// How many runs each leaf holds, leaves in index order.
    #[cfg(test)]
    pub(super) fn leaf_run_counts(&self) -> Vec<usize> {
        fn walk_internal(node: &InternalNode, out: &mut Vec<usize>) {
            match &node.children {
                Children::Leaves(leaves) => {
                    for leaf in leaves {
                        out.push(leaf.runs.len());
                    }
                }
                Children::Internals(internals) => {
                    for child in internals {
                        walk_internal(child, out);
                    }
                }
            }
        }
        let mut out = Vec::new();
        match &self.root {
            Node::Leaf(leaf) => out.push(leaf.runs.len()),
            Node::Internal(internal) => walk_internal(internal, &mut out),
        }
        out
    }

    /// How many pairs of neighbouring runs carry one extent.
    #[cfg(test)]
    pub(super) fn seams(&self) -> usize {
        let mut seams = 0;
        let mut previous: Option<ItemExtent> = None;
        self.root.for_each_run(&mut |run| {
            if previous == Some(run.extent) {
                seams += 1;
            }
            previous = Some(run.extent);
        });
        seams
    }

    /// Checks every structural invariant (balance, summary correctness, the
    /// `MIN`/`MAX` bounds, every leaf at one depth). Used by property tests.
    #[cfg(test)]
    pub(super) fn check_invariants(&self) -> Result<(), String> {
        self.root.check_invariants(true)?;
        self.root.leaf_depth().map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measured(e: f64) -> ItemExtent {
        ItemExtent::Measured { extent: e }
    }

    fn build(extents: &[f64]) -> ExtentTree {
        ExtentTree::from_fn(extents.len(), |i| measured(extents[i]))
    }

    #[test]
    fn variable_offsets_and_seeks() {
        let t = build(&[20.0, 30.0, 10.0, 40.0]);
        assert_eq!(t.total_extent(), 100.0);
        assert_eq!(t.offset_of(1), 20.0);
        assert_eq!(t.offset_of(2), 50.0);
        assert_eq!(t.offset_of(3), 60.0);
        assert_eq!(t.seek_offset(25.0), (1, 5.0));
        assert_eq!(t.seek_offset(55.0), (2, 5.0));
        assert_eq!(t.seek_offset(70.0), (3, 10.0));
    }
}
