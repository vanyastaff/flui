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
/// downstream, so it is pinned to the largest nameable extent instead — still
/// far beyond any reachable scroll position, but arithmetically ordinary.
#[inline]
fn finite_or_max(value: f64) -> f64 {
    if value.is_finite() { value } else { f64::MAX }
}

/// A run of consecutive items sharing one extent — the leaf's unit of storage.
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
    /// saturated total (see [`Node::offset_of`]).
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

/// A B-tree node: either a leaf holding runs of items, or an internal node
/// holding child subtrees plus a parallel array of their cached summaries.
#[derive(Debug, Clone)]
enum Node {
    /// Leaf: runs of items, in index order. Adjacent runs always differ in
    /// extent (see [`push_coalesced`]).
    Leaf { runs: Vec<Run> },
    /// Internal: child subtrees in index order, with `summaries[i]` caching
    /// `children[i]`'s subtree summary. `children.len() == summaries.len()`.
    ///
    /// Children are stored inline in the `Vec` (no `Box`): the `Vec`'s own heap
    /// buffer already breaks the recursive-type size cycle, so an extra
    /// per-child box would only add a pointer indirection.
    Internal {
        children: Vec<Node>,
        summaries: Vec<Summary>,
    },
}

/// What a point update or a hung subtree produced for the parent to act on
/// after recursing into a child: nothing, an overflow split (the right half to
/// adopt as a new sibling), or an underflow (the child fell below `MIN` and
/// needs rebalancing).
enum Mutation {
    /// The child handled the edit internally; nothing structural to propagate.
    Done,
    /// The child overflowed and split; adopt `right` as a new sibling immediately
    /// after the recursed child. `right`'s summary is `right_summary`.
    Split { right: Node, right_summary: Summary },
    /// The child fell below `MIN` entries and must be rebalanced by its parent.
    Underflow,
}

impl Node {
    #[inline]
    fn new_leaf() -> Self {
        Node::Leaf { runs: Vec::new() }
    }

    /// Number of **entries** directly in this node — runs for a leaf, children
    /// for an internal node.
    ///
    /// This is what the `MIN`/`MAX` balance invariants are stated over, and it
    /// is deliberately not the item count: one run may cover `usize::MAX`
    /// items. [`Self::count`] is the item count.
    #[inline]
    fn len(&self) -> usize {
        match self {
            Node::Leaf { runs } => runs.len(),
            Node::Internal { children, .. } => children.len(),
        }
    }

    /// Computes this node's subtree summary from scratch.
    fn summary(&self) -> Summary {
        match self {
            Node::Leaf { runs } => runs
                .iter()
                .fold(Summary::EMPTY, |acc, r| acc.add(Summary::of_run(r))),
            Node::Internal { summaries, .. } => {
                summaries.iter().fold(Summary::EMPTY, |acc, s| acc.add(*s))
            }
        }
    }

    /// Total item count in this subtree.
    #[inline]
    fn count(&self) -> usize {
        match self {
            Node::Leaf { runs } => runs
                .iter()
                .fold(0usize, |acc, r| acc.saturating_add(r.count)),
            Node::Internal { summaries, .. } => summaries
                .iter()
                .fold(0usize, |acc, s| acc.saturating_add(s.count)),
        }
    }

    // ---- index → offset ---------------------------------------------------

    /// Sum of extents of items in `[0, index)` within this subtree.
    ///
    /// `index` is subtree-local and must satisfy `index <= self.count()`.
    fn offset_of(&self, index: usize) -> f64 {
        match self {
            Node::Leaf { runs } => {
                // Whole runs before `index` contribute their total; the run
                // `index` lands inside contributes only the prefix, computed
                // as `consumed * extent` directly. That direct product is why
                // a saturating run total never costs a reachable offset any
                // precision — the saturated value is only ever added for runs
                // entirely before `index`, which for an unbounded tail cannot
                // happen (nothing follows it).
                let mut acc = 0.0_f64;
                let mut remaining = index;
                for run in runs {
                    if remaining >= run.count {
                        // Saturating, exactly as `Summary::add` is: several
                        // runs can each reach `f64::MAX`, and an unchecked sum
                        // would reach infinity while the cached total stays
                        // finite. A prefix that disagrees with the total leaks
                        // straight into item placement and scroll bounds.
                        acc = finite_or_max(acc + run.total());
                        remaining -= run.count;
                    } else {
                        return finite_or_max(acc + remaining as f64 * run.extent.extent());
                    }
                }
                acc
            }
            Node::Internal {
                children,
                summaries,
            } => {
                let mut acc = 0.0;
                let mut remaining = index;
                for (child, summ) in children.iter().zip(summaries) {
                    if remaining >= summ.count {
                        // The whole child is before `index`: add its total.
                        acc = finite_or_max(acc + summ.total_extent);
                        remaining -= summ.count;
                    } else {
                        // `index` lands inside this child: recurse for the rest.
                        return finite_or_max(acc + child.offset_of(remaining));
                    }
                }
                acc
            }
        }
    }

    // ---- offset → index ---------------------------------------------------

    /// Finds the item containing `offset` within this subtree.
    ///
    /// Returns `(local_index, offset_into_item)` where `local_index` is the
    /// subtree-local index of the item whose half-open extent span
    /// `[start, start + extent)` contains `offset`, and `offset_into_item` is
    /// `offset - start`.
    ///
    /// Boundary rule: an offset exactly at an item's start belongs to that item
    /// (the first item whose *end* is strictly greater than `offset`). `offset`
    /// is clamped to `[0, total]` by the caller; here it is assumed in range.
    ///
    /// Scalar reference for the batched [`seek_sorted`](Self::seek_sorted), kept
    /// test-only (the production windowing path uses `seek_sorted`).
    #[cfg(test)]
    fn seek_offset(&self, offset: f64) -> (usize, f64) {
        match self {
            Node::Leaf { runs } => {
                let mut acc = 0.0_f64;
                let mut base = 0usize;
                for run in runs {
                    let e = run.extent.extent();
                    let run_total = run.total();
                    // Strictly-greater end means a zero-extent run at exactly
                    // `offset` is skipped in favour of the next real item — the
                    // half-open `[start, end)` containment rule, applied to the
                    // whole run at once (every item in it has the same extent,
                    // so a zero-extent run contains no offset).
                    if acc + run_total > offset {
                        let into_run = offset - acc;
                        // `e > 0.0` here: a zero-extent run has `run_total ==
                        // 0.0` and cannot satisfy the test above.
                        let local = ((into_run / e) as usize).min(run.count - 1);
                        return (base + local, into_run - local as f64 * e);
                    }
                    acc = finite_or_max(acc + run_total);
                    base += run.count;
                }
                // `offset` is at or past the end: clamp to the last item.
                let last_run = runs.last().expect("BUG: leaf reached by seek is non-empty");
                let last = base - 1;
                (last, offset - (acc - last_run.extent.extent()))
            }
            Node::Internal {
                children,
                summaries,
            } => {
                // Scan every child but the last, descending into the first whose
                // running extent reaches past `offset`. The last child is the
                // unconditional fallback: descending it when no earlier child
                // matched is what absorbs f64 round-off at the final boundary, so
                // the loop needs no per-iteration `is-last` test and the tail is
                // a real descent, not an `unreachable!`. `take(len-1)` and
                // `last()` keep both accesses bounds-check-free (slice indexing
                // would reintroduce a check the `zip` elides).
                let split = children.len() - 1;
                let mut acc = 0.0;
                let mut index_base = 0usize;
                for (child, summ) in children.iter().zip(summaries).take(split) {
                    if acc + summ.total_extent > offset {
                        let (local, into) = child.seek_offset(offset - acc);
                        return (index_base + local, into);
                    }
                    acc = finite_or_max(acc + summ.total_extent);
                    index_base += summ.count;
                }
                let last = children.last().expect("BUG: internal node has >= 1 child");
                let (local, into) = last.seek_offset(offset - acc);
                (index_base + local, into)
            }
        }
    }

    // ---- batched offset → index (one shared descent) ----------------------

    /// Seeks a batch of **ascending-sorted** `offsets` in a single descent that
    /// shares its prefix across them, writing `(global_index, offset_into_item)`
    /// to `out[k]` for `offsets[k]`. Equivalent to calling `seek_offset` on
    /// each offset individually, but when the offsets cluster (the common
    /// windowing case: visible + cache band edges) they fall into the same
    /// children and the root-to-leaf prefix is walked once, not once per offset.
    ///
    /// `base_index` / `base_offset` are this subtree's global index/offset origin
    /// (an offset routed here is `>= base_offset`). Every offset must lie within
    /// this subtree's span `[base_offset, base_offset + subtree_extent)` — the
    /// caller's partition guarantees it, so no per-offset clamping happens here
    /// (the `<= 0` / `>= total` clamps live in [`ExtentTree::seek_sorted`]).
    ///
    /// Complexity: `O(log n + k)` when the `k` offsets share a descent (clustered),
    /// degrading to `O(k · log n)` only if every offset lands in a distinct
    /// subtree. `seek_offset` (`ExtentTree::seek_offset`) docs.
    fn seek_sorted(
        &self,
        offsets: &[f64],
        base_index: usize,
        base_offset: f64,
        out: &mut [(usize, f64)],
    ) {
        debug_assert_eq!(offsets.len(), out.len());
        if offsets.is_empty() {
            return;
        }
        match self {
            Node::Leaf { runs } => {
                // One forward scan shared across all offsets (they are sorted,
                // so the run cursor only advances). Within the landing run the
                // item is found by division, not iteration — a run may cover
                // `usize::MAX` items. `last`-clamp mirrors the single-offset
                // leaf rule, though middle offsets never reach it.
                let last_run = runs.len() - 1;
                let mut acc = base_offset;
                let mut r = 0usize;
                let mut base = base_index;
                for (slot, &off) in out.iter_mut().zip(offsets) {
                    while r < last_run && acc + runs[r].total() <= off {
                        acc = finite_or_max(acc + runs[r].total());
                        base = base.saturating_add(runs[r].count);
                        r += 1;
                    }
                    let run = &runs[r];
                    let e = run.extent.extent();
                    let into_run = off - acc;
                    let local = if e > 0.0 {
                        ((into_run / e) as usize).min(run.count - 1)
                    } else {
                        // A zero-extent run spans no pixels; every offset in it
                        // resolves to its first item, matching the scalar rule.
                        0
                    };
                    *slot = (base + local, into_run - local as f64 * e);
                }
            }
            Node::Internal {
                children,
                summaries,
            } => {
                // Walk children once; each child claims the contiguous run of
                // offsets that fall in its span, and is recursed into a single
                // time with that run. The last child is the unconditional sink
                // for the tail (same float-rounding guard as `seek_offset`).
                let split = children.len() - 1;
                let mut acc = base_offset;
                let mut idx = base_index;
                let mut start = 0usize;
                for (child, summ) in children.iter().zip(summaries).take(split) {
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
                    let last = children.last().expect("BUG: internal node has >= 1 child");
                    last.seek_sorted(&offsets[start..], idx, acc, &mut out[start..]);
                }
            }
        }
    }

    // ---- point update -----------------------------------------------------

    /// Replaces the item at subtree-local `index`, returning the *old* item so
    /// the caller can compute deltas. Repairs summaries on the way back up.
    ///
    /// Unlike a flat-item leaf, this can grow the node: writing into the middle
    /// of a run splits it into up to three (before / the new item / after), so
    /// a leaf can overflow `MAX` and must report a [`Mutation`] the way
    /// a subtree hung on a spine does.
    fn set(&mut self, index: usize, item: ItemExtent) -> (ItemExtent, Mutation) {
        match self {
            Node::Leaf { runs } => {
                let mut before = 0usize;
                let mut target = None;
                for (i, run) in runs.iter().enumerate() {
                    if index - before < run.count {
                        target = Some((i, index - before, run.extent, run.count));
                        break;
                    }
                    before += run.count;
                }
                let (slot, local, old, run_count) =
                    target.expect("BUG: Node::set index is bounded by the caller's assert");
                if old == item {
                    // Nothing to do, and splitting here would create two
                    // adjacent equal runs — the invariant coalescing exists to
                    // prevent.
                    return (old, Mutation::Done);
                }
                // Rebuild through `push_coalesced` so the write merges with
                // whichever neighbours now match it, in one pass. Bounded by
                // `MAX` entries, so this stays O(1) in the item count.
                let mut rebuilt = Vec::with_capacity(runs.len() + 2);
                for (i, run) in runs.iter().enumerate() {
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
                *runs = rebuilt;
                // A point update moves entries in BOTH directions, which a
                // flat-item leaf never did: writing a value that matches one
                // neighbour merges two runs into one, and matching both merges
                // three into one. So this reports underflow as well as
                // overflow, and the parent repairs either.
                let mutation = if runs.len() > MAX {
                    self.split_leaf()
                } else if runs.len() < MIN {
                    Mutation::Underflow
                } else {
                    Mutation::Done
                };
                (old, mutation)
            }
            Node::Internal { .. } => {
                let (child_index, local) = self.locate_child(index);
                let (old, child_mutation) = {
                    let Node::Internal { children, .. } = self else {
                        unreachable!("BUG: this arm matched an internal node")
                    };
                    children[child_index].set(local, item)
                };
                let mutation = self.apply_child_set_mutation(child_index, child_mutation);
                (old, mutation)
            }
        }
    }

    /// Folds a child's `set` mutation back into this node. Unlike a hung
    /// subtree, a point update can produce a split *or* an underflow, so this
    /// routes to whichever repair applies.
    fn apply_child_set_mutation(&mut self, child_index: usize, mutation: Mutation) -> Mutation {
        match mutation {
            Mutation::Underflow => self.repair_child_underflow(child_index, mutation),
            split_or_done => self.adopt_child_split(child_index, split_or_done),
        }
    }

    /// Returns the item at subtree-local `index`.
    fn get(&self, index: usize) -> &ItemExtent {
        match self {
            Node::Leaf { runs } => {
                let mut remaining = index;
                for run in runs {
                    if remaining < run.count {
                        return &run.extent;
                    }
                    remaining -= run.count;
                }
                unreachable!("BUG: Node::get's index is below the subtree's count")
            }
            Node::Internal {
                children,
                summaries,
            } => {
                let mut remaining = index;
                for (child, summ) in children.iter().zip(summaries) {
                    if remaining < summ.count {
                        return child.get(remaining);
                    }
                    remaining -= summ.count;
                }
                unreachable!("BUG: Node::get's index is below the subtree's count")
            }
        }
    }

    // ---- a child that split ----------------------------------------------

    /// After recursing into `children[child_index]`, fold the child's
    /// reported mutation back into this node (adopt a split sibling, refresh the
    /// cached summary), and report whether *this* node now overflows.
    fn adopt_child_split(&mut self, child_index: usize, mutation: Mutation) -> Mutation {
        let Node::Internal {
            children,
            summaries,
        } = self
        else {
            unreachable!("BUG: adopt_child_split is called on an internal node")
        };
        match mutation {
            Mutation::Done => {
                summaries[child_index] = children[child_index].summary();
                Mutation::Done
            }
            Mutation::Split {
                right,
                right_summary,
            } => {
                summaries[child_index] = children[child_index].summary();
                children.insert(child_index + 1, right);
                summaries.insert(child_index + 1, right_summary);
                if children.len() > MAX {
                    self.split_internal()
                } else {
                    Mutation::Done
                }
            }
            Mutation::Underflow => unreachable!("BUG: a growing child never underflows"),
        }
    }

    /// Splits an over-full leaf in half, keeping the left half in `self` and
    /// returning the right half as a new sibling.
    fn split_leaf(&mut self) -> Mutation {
        let Node::Leaf { runs } = self else {
            unreachable!("BUG: split_leaf is called on a leaf")
        };
        let mid = runs.len() / 2;
        let right_runs = runs.split_off(mid);
        let right = Node::Leaf { runs: right_runs };
        let right_summary = right.summary();
        Mutation::Split {
            right,
            right_summary,
        }
    }

    /// Splits an over-full internal node in half.
    fn split_internal(&mut self) -> Mutation {
        let Node::Internal {
            children,
            summaries,
        } = self
        else {
            unreachable!("BUG: split_internal is called on an internal node")
        };
        let mid = children.len() / 2;
        let right_children = children.split_off(mid);
        let right_summaries = summaries.split_off(mid);
        let right = Node::Internal {
            children: right_children,
            summaries: right_summaries,
        };
        let right_summary = right.summary();
        Mutation::Split {
            right,
            right_summary,
        }
    }

    // ---- a child that underflowed ----------------------------------------

    /// For an internal node, picks which child holds subtree-local `index`,
    /// returning `(child_index, index_within_child)`.
    fn locate_child(&self, index: usize) -> (usize, usize) {
        let Node::Internal { summaries, .. } = self else {
            unreachable!("BUG: locate_child is called on an internal node")
        };
        let mut remaining = index;
        for (i, summ) in summaries.iter().enumerate() {
            if remaining < summ.count {
                return (i, remaining);
            }
            remaining -= summ.count;
        }
        unreachable!("BUG: locate_child's index is below the subtree's count")
    }

    /// After recursing a point update into `children[child_index]`, refresh
    /// the cached summary, rebalance the child if it underflowed, and report
    /// whether *this* node now underflows.
    fn repair_child_underflow(&mut self, child_index: usize, mutation: Mutation) -> Mutation {
        match mutation {
            Mutation::Done => {
                let Node::Internal {
                    children,
                    summaries,
                } = self
                else {
                    unreachable!("BUG: repair_child_underflow is called on an internal node")
                };
                summaries[child_index] = children[child_index].summary();
                Mutation::Done
            }
            Mutation::Underflow => self.rebalance_child(child_index),
            Mutation::Split { .. } => unreachable!("BUG: a split goes to adopt_child_split"),
        }
    }

    /// Restores the `>= MIN` invariant for `children[child_index]`, which has
    /// just dropped below it, by borrowing one entry from a sibling or merging
    /// with one. Refreshes affected summaries. Returns whether *this* node
    /// underflowed as a result (it can only do so via a merge, which removes one
    /// of its children).
    fn rebalance_child(&mut self, child_index: usize) -> Mutation {
        let Node::Internal {
            children,
            summaries,
        } = self
        else {
            unreachable!("BUG: rebalance_child is called on an internal node")
        };

        // Prefer borrowing from the left sibling, then the right; fall back to a
        // merge. A borrow keeps both siblings `>= MIN`; a merge collapses two
        // children into one and may underflow this node.
        //
        // A borrow can come up short, which a flat-item tree never had to
        // handle: a donated run whose extent equals the head it lands beside
        // merges into it, moving items without adding an entry (equal runs
        // across a leaf boundary are legal — no-adjacent-equal is a per-leaf
        // rule). The helpers therefore donate until the child is legal or the
        // donor is exhausted, and this checks the result rather than assuming
        // one donation sufficed.
        let has_left = child_index > 0;
        let has_right = child_index + 1 < children.len();

        if has_left && children[child_index - 1].len() > MIN {
            Self::borrow_from_left(children, summaries, child_index);
            if children[child_index].len() >= MIN {
                return Mutation::Done;
            }
        } else if has_right && children[child_index + 1].len() > MIN {
            Self::borrow_from_right(children, summaries, child_index);
            if children[child_index].len() >= MIN {
                return Mutation::Done;
            }
        }

        if has_left {
            // Merge the underflowed child into its left sibling.
            Self::merge(children, summaries, child_index - 1);
            Self::underflow_or_done(children)
        } else if has_right {
            // Merge the right sibling into the underflowed child.
            Self::merge(children, summaries, child_index);
            Self::underflow_or_done(children)
        } else {
            // No sibling: this node has a single child. The empty-leaf / lone-
            // child collapse is handled at the tree root in `ExtentTree`.
            Mutation::Done
        }
    }

    /// Reports whether this internal node (post-merge) is below `MIN` children.
    fn underflow_or_done(children: &[Node]) -> Mutation {
        if children.len() < MIN {
            Mutation::Underflow
        } else {
            Mutation::Done
        }
    }

    /// Moves the last entry of the left sibling to the front of
    /// `children[child_index]`. Both are leaves or both internal.
    fn borrow_from_left(children: &mut [Node], summaries: &mut [Summary], child_index: usize) {
        let left_index = child_index - 1;
        while children[child_index].len() < MIN && children[left_index].len() > MIN {
            Self::donate_left_to_right(children, left_index, child_index);
        }
        summaries[left_index] = children[left_index].summary();
        summaries[child_index] = children[child_index].summary();
    }

    /// Moves one entry from `left_index`'s tail to `child_index`'s head.
    fn donate_left_to_right(children: &mut [Node], left_index: usize, child_index: usize) {
        // Pop the donated entry out of the left sibling first.
        match &mut children[left_index] {
            Node::Leaf { runs } => {
                let donated = runs
                    .pop()
                    .expect("BUG: left sibling above MIN is non-empty");
                let Node::Leaf { runs: dst } = &mut children[child_index] else {
                    unreachable!("BUG: siblings are of one height, so of one kind")
                };
                // A donated run may match the head it lands beside; merging
                // keeps the no-adjacent-equal-runs invariant across the move.
                match dst.first_mut() {
                    Some(first) if first.extent == donated.extent => {
                        first.count = first.count.saturating_add(donated.count);
                    }
                    _ => dst.insert(0, donated),
                }
            }
            Node::Internal {
                children: lc,
                summaries: ls,
            } => {
                let donated_child = lc.pop().expect("BUG: left sibling above MIN is non-empty");
                let donated_summary = ls.pop().expect("BUG: parallel arrays stay in lockstep");
                let Node::Internal {
                    children: dc,
                    summaries: ds,
                } = &mut children[child_index]
                else {
                    unreachable!("BUG: siblings are of one height, so of one kind")
                };
                dc.insert(0, donated_child);
                ds.insert(0, donated_summary);
            }
        }
    }

    /// Moves the first entry of the right sibling to the back of
    /// `children[child_index]`. Both are leaves or both internal.
    fn borrow_from_right(children: &mut [Node], summaries: &mut [Summary], child_index: usize) {
        let right_index = child_index + 1;
        while children[child_index].len() < MIN && children[right_index].len() > MIN {
            Self::donate_right_to_left(children, child_index, right_index);
        }
        summaries[child_index] = children[child_index].summary();
        summaries[right_index] = children[right_index].summary();
    }

    /// Moves one entry from `right_index`'s head to `child_index`'s tail.
    fn donate_right_to_left(children: &mut [Node], child_index: usize, right_index: usize) {
        match &mut children[right_index] {
            Node::Leaf { runs } => {
                let donated = runs.remove(0);
                let Node::Leaf { runs: dst } = &mut children[child_index] else {
                    unreachable!("BUG: siblings are of one height, so of one kind")
                };
                push_coalesced(dst, donated);
            }
            Node::Internal {
                children: rc,
                summaries: rs,
            } => {
                let donated_child = rc.remove(0);
                let donated_summary = rs.remove(0);
                let Node::Internal {
                    children: dc,
                    summaries: ds,
                } = &mut children[child_index]
                else {
                    unreachable!("BUG: siblings are of one height, so of one kind")
                };
                dc.push(donated_child);
                ds.push(donated_summary);
            }
        }
    }

    /// Merges `children[left_index + 1]` into `children[left_index]`, removing
    /// the right child and its summary slot. Both are leaves or both internal.
    fn merge(children: &mut Vec<Node>, summaries: &mut Vec<Summary>, left_index: usize) {
        let right = children.remove(left_index + 1);
        summaries.remove(left_index + 1);
        match (&mut children[left_index], right) {
            (Node::Leaf { runs: left }, Node::Leaf { runs: right }) => {
                for run in right {
                    push_coalesced(left, run);
                }
            }
            (
                Node::Internal {
                    children: lc,
                    summaries: ls,
                },
                Node::Internal {
                    children: mut rc,
                    summaries: mut rs,
                },
            ) => {
                lc.append(&mut rc);
                ls.append(&mut rs);
            }
            _ => unreachable!("BUG: merged siblings are of one height, so of one kind"),
        }
        summaries[left_index] = children[left_index].summary();
    }

    // ---- join (the splice's half that grows) ------------------------------

    /// Concatenates the entries of two siblings of one height, `left`'s first,
    /// into one node, or into two halves when they exceed `MAX`.
    ///
    /// Two nodes of `[1, MAX]` entries make at most `2 * MAX`, so the halves
    /// fit; a split happens only past `MAX = 2 * MIN`, so each half holds at
    /// least `MIN`. A lone result holds at least as many entries as the larger
    /// input less one: only the two runs that meet at the seam can coalesce.
    fn merge_or_split(left: Node, right: Node) -> (Node, Option<Node>) {
        let mut merged = match (left, right) {
            (Node::Leaf { runs: mut left }, Node::Leaf { runs: right }) => {
                for run in right {
                    push_coalesced(&mut left, run);
                }
                Node::Leaf { runs: left }
            }
            (
                Node::Internal {
                    children: mut lc,
                    summaries: mut ls,
                },
                Node::Internal {
                    children: mut rc,
                    summaries: mut rs,
                },
            ) => {
                lc.append(&mut rc);
                ls.append(&mut rs);
                Node::Internal {
                    children: lc,
                    summaries: ls,
                }
            }
            _ => unreachable!("BUG: merge_or_split joins two nodes of one height"),
        };
        if merged.len() <= MAX {
            return (merged, None);
        }
        let mutation = match merged {
            Node::Leaf { .. } => merged.split_leaf(),
            Node::Internal { .. } => merged.split_internal(),
        };
        let Mutation::Split { right, .. } = mutation else {
            unreachable!("BUG: splitting a node always yields its right half")
        };
        (merged, Some(right))
    }

    /// Hangs `sub`, a tree of height `sub_height`, after the last item of this
    /// subtree of height `height > sub_height`, on its right spine.
    ///
    /// `sub` is a tree's root, so it may hold fewer than `MIN` entries; it is
    /// then merged with the sibling it lands beside, or the pair is split in
    /// half (see [`Self::merge_or_split`]). An overflow on the way up splits as
    /// a point update's does. `O(height - sub_height)`.
    fn append_subtree(&mut self, height: usize, sub: Node, sub_height: usize) -> Mutation {
        debug_assert!(
            height > sub_height,
            "append_subtree descends to a lower height"
        );
        let Node::Internal {
            children,
            summaries,
        } = self
        else {
            unreachable!("BUG: a node taller than a subtree is internal")
        };
        let last = children.len() - 1;
        if height > sub_height + 1 {
            let mutation = children[last].append_subtree(height - 1, sub, sub_height);
            return self.adopt_child_split(last, mutation);
        }
        if sub.len() >= MIN {
            summaries.push(sub.summary());
            children.push(sub);
        } else {
            let prev = children
                .pop()
                .expect("BUG: an internal node has at least one child");
            summaries.pop();
            let (merged, rest) = Self::merge_or_split(prev, sub);
            summaries.push(merged.summary());
            children.push(merged);
            if let Some(rest) = rest {
                summaries.push(rest.summary());
                children.push(rest);
            }
        }
        if children.len() > MAX {
            self.split_internal()
        } else {
            Mutation::Done
        }
    }

    /// Hangs `sub`, a tree of height `sub_height`, before the first item of
    /// this subtree of height `height > sub_height`, on its left spine: the
    /// mirror of [`Self::append_subtree`].
    fn prepend_subtree(&mut self, height: usize, sub: Node, sub_height: usize) -> Mutation {
        debug_assert!(
            height > sub_height,
            "prepend_subtree descends to a lower height"
        );
        let Node::Internal {
            children,
            summaries,
        } = self
        else {
            unreachable!("BUG: a node taller than a subtree is internal")
        };
        if height > sub_height + 1 {
            let mutation = children[0].prepend_subtree(height - 1, sub, sub_height);
            return self.adopt_child_split(0, mutation);
        }
        if sub.len() >= MIN {
            summaries.insert(0, sub.summary());
            children.insert(0, sub);
        } else {
            let next = children.remove(0);
            summaries.remove(0);
            let (merged, rest) = Self::merge_or_split(sub, next);
            if let Some(rest) = rest {
                summaries.insert(0, rest.summary());
                children.insert(0, rest);
            }
            summaries.insert(0, merged.summary());
            children.insert(0, merged);
        }
        if children.len() > MAX {
            self.split_internal()
        } else {
            Mutation::Done
        }
    }

    /// The run entry holding subtree-local `index`, and the local index its
    /// first item has. `O(depth)`.
    fn run_at(&self, index: usize) -> (usize, Run) {
        let mut before = 0usize;
        match self {
            Node::Leaf { runs } => {
                for run in runs {
                    if index - before < run.count {
                        return (before, *run);
                    }
                    before += run.count;
                }
            }
            Node::Internal {
                children,
                summaries,
            } => {
                for (child, summary) in children.iter().zip(summaries) {
                    if index - before < summary.count {
                        let (start, run) = child.run_at(index - before);
                        return (before + start, run);
                    }
                    before += summary.count;
                }
            }
        }
        unreachable!("BUG: run_at's index is below the subtree's count")
    }

    /// Calls `visit` with every run of this subtree in index order.
    fn for_each_run(&self, visit: &mut impl FnMut(&Run)) {
        match self {
            Node::Leaf { runs } => runs.iter().for_each(visit),
            Node::Internal { children, .. } => {
                for child in children {
                    child.for_each_run(visit);
                }
            }
        }
    }

    /// The measured items of this subtree and their total extent, in one walk
    /// over its runs.
    fn measured_tally(&self) -> (usize, f64) {
        match self {
            Node::Leaf { runs } => runs.iter().filter(|run| run.extent.is_measured()).fold(
                (0usize, 0.0_f64),
                |(count, total), run| {
                    (
                        count.saturating_add(run.count),
                        total + run.count as f64 * run.extent.extent(),
                    )
                },
            ),
            Node::Internal { children, .. } => {
                children
                    .iter()
                    .fold((0usize, 0.0_f64), |(count, total), child| {
                        let (c, t) = child.measured_tally();
                        (count.saturating_add(c), total + t)
                    })
            }
        }
    }

    /// Depth of this subtree (a lone leaf has depth 1). Every leaf sits at
    /// the same depth, so the leftmost path measures it in `O(depth)`.
    fn depth(&self) -> usize {
        match self {
            Node::Leaf { .. } => 1,
            Node::Internal { children, .. } => 1 + children[0].depth(),
        }
    }

    // ---- debug / invariant helpers ----------------------------------------

    /// The depth of every leaf under this node, or `Err` naming the first
    /// node whose children sit at different depths.
    #[cfg(test)]
    fn leaf_depth(&self) -> Result<usize, String> {
        match self {
            Node::Leaf { .. } => Ok(1),
            Node::Internal { children, .. } => {
                let mut depths = children.iter().map(Node::leaf_depth);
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

    /// Recursively checks structural invariants. `is_root` relaxes the lower
    /// bound (the root may hold fewer than `MIN` entries). Returns `Err` with a
    /// human-readable reason on the first violation.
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
            // An empty root is only legal as a single empty leaf.
            if !matches!(self, Node::Leaf { .. }) {
                return Err("empty root must be a leaf".to_string());
            }
        }
        if is_root && len == 1 && matches!(self, Node::Internal { .. }) {
            // A lone child is the tree: the extra level is height a seek pays.
            return Err("internal root with a single child".to_string());
        }
        if let Node::Leaf { runs } = self {
            // A zero-count run is unrepresentable by construction, and two
            // adjacent runs carrying the same extent mean a coalescing site was
            // missed — which is how the representation silently degrades back
            // to one entry per item.
            for (i, run) in runs.iter().enumerate() {
                if run.count == 0 {
                    return Err(format!("run {i} has count 0"));
                }
                if i > 0 && runs[i - 1].extent == run.extent {
                    return Err(format!("runs {} and {i} are adjacent and equal", i - 1));
                }
            }
        }
        if let Node::Internal {
            children,
            summaries,
        } = self
        {
            if children.len() != summaries.len() {
                return Err("children/summaries length mismatch".to_string());
            }
            if children.is_empty() {
                return Err("internal node with no children".to_string());
            }
            for (child, cached) in children.iter().zip(summaries) {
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
        Ok(())
    }
}

/// Splits `n` entries into consecutive chunk sizes for one bulk-load level,
/// where every chunk is in `[MIN, MAX]` — except when there is a single chunk
/// (`n <= MAX`), which may be smaller and becomes the relaxed root.
///
/// All but possibly the last chunk are `MAX`. If the final remainder `r` is a
/// nonzero amount below `MIN`, the last full `MAX` chunk and the remainder are
/// re-split into two halves: their combined size is `MAX + r`, which is at least
/// `MAX + 1 = 2·MIN + 1`, so each half is in `[MIN, MAX]`. This is what keeps
/// `from_fn` from emitting an under-`MIN` tail node (the bug a naive
/// `chunks(MAX)` would create when `n % MAX` is small but nonzero).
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
    // `remaining` is in `[MIN, MAX]` here (the `<= MAX + MIN` branch handled the
    // small-tail case), so it is a legal final chunk.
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

/// A tree cut from an [`ExtentTree`] by [`split`], or about to be joined into
/// one by [`join`]: a root node and its height.
///
/// Its root may hold fewer than `MIN` entries, as a tree's root may; every node
/// below the root holds `[MIN, MAX]` and every leaf sits at depth `height`.
struct Piece {
    node: Node,
    /// The depth of every leaf under `node`; a leaf is height 1.
    height: usize,
}

impl Piece {
    /// The tree of no items.
    fn empty() -> Self {
        Self {
            node: Node::new_leaf(),
            height: 1,
        }
    }

    /// A tree of one leaf holding `runs`, which must already be coalesced.
    fn leaf(runs: Vec<Run>) -> Self {
        Self {
            node: Node::Leaf { runs },
            height: 1,
        }
    }

    /// The tree over consecutive `children` of one parent of `height`.
    ///
    /// A lone child is its own tree, one level lower, so no piece has a root
    /// with a single child.
    fn over_children(mut children: Vec<Node>, summaries: Vec<Summary>, height: usize) -> Self {
        match children.len() {
            0 => Self::empty(),
            1 => Self {
                node: children.pop().expect("BUG: matched one child"),
                height: height - 1,
            },
            _ => Self {
                node: Node::Internal {
                    children,
                    summaries,
                },
                height,
            },
        }
    }

    /// The tree a root of `height` makes after an edit reported `mutation`:
    /// a split root grows a level.
    fn grown(root: Node, mutation: Mutation, height: usize) -> Self {
        match mutation {
            Mutation::Split {
                right,
                right_summary,
            } => Self {
                node: Node::Internal {
                    summaries: vec![root.summary(), right_summary],
                    children: vec![root, right],
                },
                height: height + 1,
            },
            Mutation::Done => Self { node: root, height },
            Mutation::Underflow => unreachable!("BUG: a join never underflows its root"),
        }
    }

    fn is_empty(&self) -> bool {
        self.node.len() == 0
    }
}

/// Cuts the subtree `node` of `height` at its local `index` into the items
/// before it and the items from it on.
///
/// Only the path to `index` is cut: every subtree beside the path keeps its
/// nodes and moves into one of the halves whole, and the halves are rebuilt
/// bottom-up by [`join`]. Each join along the path costs the difference of the
/// heights it joins, and those differences telescope, so the cut is
/// `O(height)`, which is `O(log n)`.
fn split(node: Node, height: usize, index: usize) -> (Piece, Piece) {
    match node {
        Node::Leaf { runs } => {
            let mut left = Vec::with_capacity(runs.len());
            let mut right = Vec::with_capacity(runs.len());
            let mut before = 0usize;
            for run in runs {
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
        Node::Internal {
            mut children,
            mut summaries,
        } => {
            let mut remaining = index;
            let mut cut_at = None;
            for (i, summary) in summaries.iter().enumerate() {
                if remaining < summary.count {
                    cut_at = Some(i);
                    break;
                }
                remaining -= summary.count;
            }
            let Some(cut_at) = cut_at else {
                // `index` is this subtree's item count: every item is before it.
                return (
                    Piece::over_children(children, summaries, height),
                    Piece::empty(),
                );
            };
            let right_children = children.split_off(cut_at + 1);
            let right_summaries = summaries.split_off(cut_at + 1);
            let cut = children
                .pop()
                .expect("BUG: the child holding the cut is in the left part");
            summaries.pop();
            let (cut_left, cut_right) = split(cut, height - 1, remaining);
            (
                join(Piece::over_children(children, summaries, height), cut_left),
                join(
                    cut_right,
                    Piece::over_children(right_children, right_summaries, height),
                ),
            )
        }
    }
}

/// Concatenates two trees, every item of `left` before every item of `right`.
///
/// The shorter tree hangs on the taller one's facing spine at its own height
/// (`Node::append_subtree`, `Node::prepend_subtree`); two trees of one height
/// become the children of a new root, or one root when their entries fit in
/// one node. `O(|left.height - right.height| + 1)`.
fn join(left: Piece, right: Piece) -> Piece {
    if left.is_empty() {
        return right;
    }
    if right.is_empty() {
        return left;
    }
    match left.height.cmp(&right.height) {
        std::cmp::Ordering::Equal => {
            let height = left.height;
            match Node::merge_or_split(left.node, right.node) {
                (node, None) => Piece { node, height },
                (first, Some(second)) => Piece {
                    node: Node::Internal {
                        summaries: vec![first.summary(), second.summary()],
                        children: vec![first, second],
                    },
                    height: height + 1,
                },
            }
        }
        std::cmp::Ordering::Greater => {
            let height = left.height;
            let mut root = left.node;
            let mutation = root.append_subtree(height, right.node, right.height);
            Piece::grown(root, mutation, height)
        }
        std::cmp::Ordering::Less => {
            let height = right.height;
            let mut root = right.node;
            let mutation = root.prepend_subtree(height, left.node, left.height);
            Piece::grown(root, mutation, height)
        }
    }
}

/// A balanced, augmented B+-tree over per-item extents.
///
/// Owns a single root [`Node`]. Seeks, offsets and point updates are
/// `O(log n)`, and a splice is `O(log n)` plus the runs it removes (worst case
/// as well as average — the tree is balanced by construction, so there is no
/// degenerate-shape worst case the way an unbalanced BST would have). The bulk
/// reshapes (`resize`, `invalidate_from`, `rehint_unmeasured`) walk every
/// run, `O(runs)`.
///
/// The tree is the deleted `FenwickExtents`' replacement: where a flat-array
/// Fenwick/BIT paid `O(n)` to insert or delete mid-list (every later index
/// shifts), this splices in `O(log n)` plus the runs removed.
#[derive(Debug, Clone)]
pub(super) struct ExtentTree {
    root: Node,
}

impl ExtentTree {
    /// Builds a tree from `count` items produced by `make`, each at `index`.
    ///
    /// **Test-only, deliberately.** It calls `make` once per item, so it is
    /// `O(count)` and cannot express an unbounded list at all — which is the
    /// defect this representation exists to remove. Production construction
    /// goes through [`Self::uniform`]; keeping this out of non-test builds
    /// stops a per-item constructor from creeping back in.
    ///
    /// Bulk-loads leaves bottom-up, so construction is `O(count)` rather than
    /// `O(count log count)` repeated inserts. Every node it builds is in
    /// `[MIN, MAX]` entries (except a sole root, which may be smaller) — see
    /// [`balanced_chunk_sizes`].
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
    ///
    /// This is the constructor a virtualizer actually uses: every item starts
    /// unmeasured with the same estimate, which is one run. It is also the only
    /// way an unbounded list is representable — the test-only per-item
    /// `from_fn` would call its closure `usize::MAX` times.
    pub(super) fn uniform(count: usize, extent: ItemExtent) -> Self {
        Self::from_runs(if count == 0 {
            Vec::new()
        } else {
            vec![Run { count, extent }]
        })
    }

    /// Bulk-loads a tree from `runs` bottom-up, so construction is `O(runs)`
    /// rather than `O(runs log runs)` repeated inserts.
    ///
    /// Every node it builds holds `[MIN, MAX]` entries (except a sole root,
    /// which may be smaller) — see [`balanced_chunk_sizes`]. `runs` must already
    /// be coalesced; the callers all build theirs through [`push_coalesced`].
    fn from_runs(runs: Vec<Run>) -> Self {
        if runs.is_empty() {
            return Self {
                root: Node::new_leaf(),
            };
        }
        let run_count = runs.len();
        let mut iter = runs.into_iter();
        let mut level: Vec<Node> = balanced_chunk_sizes(run_count)
            .into_iter()
            .map(|size| Node::Leaf {
                runs: iter.by_ref().take(size).collect(),
            })
            .collect();

        // Group each level into internal parents until a single root remains,
        // using the same legal-chunking so internal nodes are never below MIN.
        while level.len() > 1 {
            let mut nodes = level.into_iter();
            level = balanced_chunk_sizes(nodes.len())
                .into_iter()
                .map(|size| {
                    let children: Vec<Node> = nodes.by_ref().take(size).collect();
                    let summaries: Vec<Summary> = children.iter().map(Node::summary).collect();
                    Node::Internal {
                        children,
                        summaries,
                    }
                })
                .collect();
        }

        Self {
            root: level
                .pop()
                .expect("BUG: a non-empty run list always yields at least one node"),
        }
    }

    /// Collects every run in index order, coalescing across leaf boundaries.
    fn collect_runs(node: &Node, out: &mut Vec<Run>) {
        match node {
            Node::Leaf { runs } => {
                for run in runs {
                    push_coalesced(out, *run);
                }
            }
            Node::Internal { children, .. } => {
                for child in children {
                    Self::collect_runs(child, out);
                }
            }
        }
    }

    /// Replaces the estimate carried by every still-unmeasured item, leaving
    /// measured extents alone.
    ///
    /// `O(runs)`, which is `O(measured)` — the unmeasured items are exactly the
    /// ones that collapse. The per-item loop this replaces was `O(n log n)` and
    /// ran from inside the layout pass whenever the measured mean moved.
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
    ///
    /// Growth appends one run regardless of how many items it adds; truncation
    /// drops whole runs and splits at most one. The per-item loop this replaces
    /// could not survive the unbounded sentinel in either direction: a finite
    /// feed discovered to be endless would insert `usize::MAX` items one at a
    /// time, and an endless feed that later reports a real end would remove
    /// them the same way.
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
    /// reporting `(how many measured items were dropped, their total extent)`
    /// so the caller can repair its accumulators without a second walk.
    ///
    /// `O(runs)`. The whole invalidated tail becomes a single run, so a list
    /// invalidated from item 0 costs one entry regardless of its length — and
    /// the dropped-measured tally comes out of the same walk, which is what
    /// keeps an unbounded list from being counted item by item.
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
            // The part of this run at or past `index` is being discarded; tally
            // it when it was measured.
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
    /// carry `extent`, and reports what left and what arrived
    /// ([`SpliceTally`]), with the extent of the first `prefix` removed items.
    ///
    /// Every other item keeps its extent and its position relative to its
    /// neighbours. The count cannot name more than `usize::MAX` items, the
    /// unbounded sentinel (ADR-0053), so the items an insert pushes past it
    /// fall off the far end and count as removed: an endless list stays
    /// endless and every item before the end keeps its index.
    ///
    /// The tree is cut at `at` and at the end of the run after the edit
    /// ([`split`]); the inserted run and what that run keeps become one
    /// coalesced leaf, and the parts are joined ([`join`]), so no two equal
    /// runs are left side by side where they meet. `O(log n)` for the cuts and joins plus the runs removed,
    /// which the tally walks and the drop frees. No bound depends on how many
    /// items a run covers, so a splice of an unbounded list is as cheap as one
    /// of a short list.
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
        // The cut widens to the end of the run after the edit, so what that
        // run keeps is rebuilt with the inserted run as one coalesced leaf.
        // That leaf holds fewer than `MIN` runs, so the join hangs it on the
        // head's last leaf and coalesces that seam too (`merge_or_split`);
        // the tail joins as whole subtrees, whose seam nothing coalesces,
        // and it starts where the original tree had a run boundary. A splice
        // so leaves no two equal runs side by side where it joined.
        let (cut_end, after) = if edit_end < len {
            let (start, run) = self.root.run_at(edit_end);
            (start + run.count, run.extent)
        } else {
            (len, extent)
        };
        let trail = cut_end - edit_end;

        let root = std::mem::replace(&mut self.root, Node::new_leaf());
        let height = root.depth();
        let (head, rest) = split(root, height, at);
        let (cut, tail) = split(rest.node, rest.height, cut_end - at);

        let mut tally = SpliceTally::default();
        let mut position = 0usize;
        cut.node.for_each_run(&mut |run| {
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

        // The count cannot pass `usize::MAX`: what the insert pushes past it
        // falls off the far end, the rest of the run after the edit first.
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
            let (kept, beyond) = split(tail.node, tail.height, tail_kept);
            let (beyond_count, beyond_total) = beyond.node.measured_tally();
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
        // No piece has an internal root with a single child (`over_children`
        // collapses one, and a join never lowers its taller root's child
        // count), so the joined root needs no shrinking.
        self.root = join(join(head, Piece::leaf(middle)), tail).node;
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
    ///
    /// The scalar reference for [`seek_sorted`](Self::seek_sorted): production
    /// windowing goes through the batched `seek_sorted` (one shared descent),
    /// and this simple one-offset version is kept as the independent oracle the
    /// batched path is property-tested against — hence `#[cfg(test)]`.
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
            // At or past the end: the last item, with the overflow folded into
            // `offset_into_item` (matches the leaf clamp).
            let last = count - 1;
            return (last, offset - self.offset_of(last));
        }
        self.root.seek_offset(offset)
    }

    /// Batched `seek_offset` for **ascending-sorted**
    /// `offsets`, writing each result to `out[k]`. The `[0, total]`-interior
    /// offsets are resolved in **one shared-prefix descent** (see
    /// [`Node::seek_sorted`]); the `<= 0` prefix and `>= total` suffix are
    /// clamped exactly as the scalar `seek_offset` would,
    /// so `seek_sorted(&[o0, o1, ..], out)` is observably identical to calling
    /// `seek_offset(oi)` for each — just cheaper when the offsets cluster.
    ///
    /// `offsets.len()` must equal `out.len()`, and `offsets` must be sorted
    /// ascending (the windowing band edges are sorted by construction).
    ///
    /// Complexity: `O(log n + k)` for `k` clustered offsets (the windowing case),
    /// degrading to `O(k · log n)` only if every offset lands in a distinct leaf.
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
        // Sorted, so the three regions are contiguous: `<= 0` | interior | `>= total`.
        let lo = offsets.partition_point(|&o| o <= 0.0);
        // `.max(lo)`: when `total == 0.0` (every item has zero extent), the two
        // partition predicates disagree on an offset of exactly `0.0` -- `o <=
        // 0.0` counts it into `lo` but `o < total` (= `o < 0.0`) does not, so
        // `hi` alone could fall below `lo` and underflow the `split_at_mut`
        // below. `total > 0.0` implies `o <= 0.0 ⟹ o < total`, so `lo <= hi`
        // already holds there and this is a no-op; it only clamps the `total
        // == 0.0` degenerate case, collapsing the (empty) interior region.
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
        let (old, mutation) = self.root.set(index, item);
        // A write into the middle of a run splits it, so unlike a flat-item
        // tree this can overflow the root leaf and grow a level; coalescing
        // can equally collapse one, so the root may need shrinking too.
        self.grow_root_if_split(mutation);
        self.shrink_root_if_needed();
        old
    }

    /// Grows a new root level when the old root split: with run-length leaves
    /// a point update can overflow the root.
    fn grow_root_if_split(&mut self, mutation: Mutation) {
        if let Mutation::Split {
            right,
            right_summary,
        } = mutation
        {
            let old_root = std::mem::replace(&mut self.root, Node::new_leaf());
            let left_summary = old_root.summary();
            self.root = Node::Internal {
                children: vec![old_root, right],
                summaries: vec![left_summary, right_summary],
            };
        }
    }

    /// Collapses a lone-child internal root into that child (the only place the
    /// tree height shrinks). Keeps the root a leaf when empty.
    fn shrink_root_if_needed(&mut self) {
        while let Node::Internal { children, .. } = &mut self.root {
            if children.len() == 1 {
                let only = children.pop().expect("BUG: len()==1 has exactly one child");
                self.root = only;
            } else {
                break;
            }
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
        fn walk(node: &Node, out: &mut Vec<usize>) {
            match node {
                Node::Leaf { runs } => out.push(runs.len()),
                Node::Internal { children, .. } => {
                    for child in children {
                        walk(child, out);
                    }
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.root, &mut out);
        out
    }

    /// How many pairs of neighbouring runs carry one extent. Within a leaf
    /// that is an invariant violation; across two leaves it is legal, but each
    /// such seam is an entry coalescing would save.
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
