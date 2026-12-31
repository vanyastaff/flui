//! The subtree bounds a version's nodes store, brought up to date when a
//! patch changes what a node draws (ADR-0304 §4).
//!
//! A node's stored bounds are its content folded over its children's stored
//! bounds ([`Geometry::subtree_scope`]). They follow from the version alone,
//! whatever patches led to it, so a boundary that drew far away once, or
//! held a motion track its producer has taken out, weighs on no later frame.
//!
//! A fold reads every effect and slot of a content, so a parent whose
//! content stands and one of whose children changed takes the change instead
//! where it can ([`grown`]): a bound is four extremes, and a child that held
//! none of them, or held one a neighbour holds too, can leave without the
//! rest being read. Where one cannot, a long parent is folded over what runs of its
//! slots draw ([`runs`]). That keeps a small change deep in a wide tree at the
//! cost of its depth.

mod runs;

use std::collections::BinaryHeap;
use std::sync::Arc;

use self::runs::RunsBeside;
pub(crate) use self::runs::SlotRuns;
use super::content::{Entry, EntryIndex};
use super::footprint::PatchFacts;
use super::geometry::{Geometry, Links, Reach, Scope};
use super::id::{NodeKey, SceneVersionId};
use super::table::Spares;
use super::version::{Address, NodeRecord, VersionInner};

/// The nodes whose stored bounds a patch may have changed, deepest first, so
/// every child is right before its parent reads it. Kept by the scene owner:
/// a patch allocates only when it outgrows it.
#[derive(Debug, Default)]
pub(super) struct BoundsRefit {
    waiting: BinaryHeap<Waiting>,
    /// The children of the node being refitted that changed in it.
    changed: Vec<NodeKey>,
    /// What runs of the slots of the parents folded last draw.
    runs: RunsBeside,
}

/// One reason to refit a node. The order is the one the heap serves them in:
/// the greatest first.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Waiting {
    depth: u32,
    node: NodeKey,
    why: Why,
}

/// Why a node's bounds may be out of date. Of one node's reasons the content
/// is the greatest, so it is served first and spares reading the others.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Why {
    /// This child moved or draws elsewhere; the node's content stands.
    Child(NodeKey),
    /// The content, or a transform in it, is not the one they were folded
    /// from.
    Content,
}

impl BoundsRefit {
    /// Brings `next`'s stored bounds up to date with the patch that made it
    /// from `base`, whose stored bounds are. `moved` holds the followers
    /// the patch moved, showed or hid, by their address in either version;
    /// `reads` counts the effects and slots read to do so.
    pub(super) fn run(
        &mut self,
        base: &VersionInner,
        next: &mut VersionInner,
        facts: &PatchFacts<'_>,
        moved: &[(Address, Address)],
        spares: &mut Spares<NodeRecord>,
        reads: &mut u64,
    ) {
        self.waiting.clear();
        self.runs.start(base, next);
        for &key in facts.touched.as_slice() {
            let kept = match (base.record(key), next.record(key)) {
                (Some(before), Some(after)) => Arc::ptr_eq(before.content(), after.content()),
                _ => false,
            };
            if !kept {
                self.push(next, key, Why::Content);
            }
        }
        for (_, after) in moved {
            self.push(next, after.node, Why::Content);
        }
        for &key in facts.placed.as_slice() {
            // A node the patch created stands in a slot of a content the
            // patch published.
            if let (Some(before), Some(after)) = (base.record(key), next.record(key))
                && before.placement() != after.placement()
            {
                self.push_parent(next, key);
            }
        }
        while let Some(Waiting { node, why, .. }) = self.waiting.pop() {
            self.changed.clear();
            if let Why::Child(child) = why {
                self.changed.push(child);
            }
            while let Some(more) = self.waiting.peek()
                && more.node == node
            {
                if let (Why::Child(_), Why::Child(child)) = (why, more.why)
                    && self.changed.last() != Some(&child)
                {
                    self.changed.push(child);
                }
                self.waiting.pop();
            }
            let taken = match why {
                // A child costs its chain here and one step of the fold there.
                Why::Child(_) if self.changed.len() * 2 < structural_len(next, node) => {
                    self.runs.mark(next, node, &self.changed);
                    let beside = if self.runs.keeps(node) { 1 } else { NEIGHBOURS };
                    grown(base, next, node, &self.changed, beside, reads)
                        .or_else(|| self.runs.fold(next, node, reads))
                }
                Why::Child(_) | Why::Content => {
                    self.runs.forget(node);
                    None
                }
            };
            let scope = taken.unwrap_or_else(|| {
                let geometry = Geometry::new(next);
                *reads += geometry.subtree_reads(node) as u64;
                geometry.subtree_scope(node)
            });
            // What is not finite has no bound to store.
            let drawn = Scope {
                local: Reach::of(scope.local.bounds()),
                ..scope
            };
            if next
                .record(node)
                .is_some_and(|record| record.scope() == drawn)
            {
                continue;
            }
            next.nodes
                .get_mut(node.table_key(), spares)
                .expect("BUG: a node whose bounds are refitted is in the table")
                .set_scope(drawn);
            self.push_parent(next, node);
        }
    }

    /// The version the last run brought up to date is applied as `id`.
    pub(super) fn applied(&mut self, id: SceneVersionId) {
        self.runs.applied(id);
    }

    /// Queues `node`, unless `next` holds it no more.
    fn push(&mut self, next: &VersionInner, node: NodeKey, why: Why) {
        if let Some(record) = next.record(node) {
            self.waiting.push(Waiting {
                depth: record.depth(),
                node,
                why,
            });
        }
    }

    /// Queues the parent of `child`, which draws elsewhere in it.
    fn push_parent(&mut self, next: &VersionInner, child: NodeKey) {
        if let Some(parent) = next.record(child).and_then(NodeRecord::parent) {
            self.push(next, parent, Why::Child(child));
        }
    }
}

/// How many effects and slots `node`'s content holds.
fn structural_len(next: &VersionInner, node: NodeKey) -> usize {
    next.record(node)
        .map_or(0, |record| record.content().structural().len())
}

/// `node`'s scope once its `changed` children draw where `next` has them,
/// read from its stored bounds, those children and a few of their
/// neighbours; `None` where only a fold of its content can tell.
///
/// Each side of a stored bound is the outermost of what the children and the
/// chunks draw. It stands without a child that did not reach it, and is the child's where the child
/// reaches further than before. A child
/// that held one and drew back leaves it to the others: to a neighbour
/// that reaches as far, as the rows of a list do ([`held_beside`], over `beside` on each side), or to one
/// unread here. A child one of the steps above its slot does not take side by
/// side ([`Scope::through_by_side`]) is left to the fold too.
fn grown(
    base: &VersionInner,
    next: &VersionInner,
    node: NodeKey,
    changed: &[NodeKey],
    beside: usize,
    reads: &mut u64,
) -> Option<Scope> {
    let (old, new) = (Geometry::new(base), Geometry::new(next));
    let record = next
        .record(node)
        .expect("BUG: a node whose bounds are refitted is in its version");
    let content = record.content();
    let held = record.scope();
    let mut scope = held;
    for &child in changed {
        let slot = content
            .slot_entry(child)
            .expect("BUG: a node's parent names it in a slot");
        // The content and its followers' transforms stand, so one chain
        // leads out of the slot in both versions.
        let mut links = Links::new();
        new.content_links(node, slot, &mut links, 0);
        let (before, after) = (old.slot_scope(child), new.slot_scope(child));
        if before.kernel != after.kernel {
            return None;
        }
        let before = before.through_by_side(&links)?;
        let after = after.through_by_side(&links)?;
        // Where a map takes one past `f64` its siblings lose their bound with it.
        let anywhere = |scope: Scope| scope.local == Reach::Unbounded;
        if anywhere(after) && !anywhere(before) {
            return None;
        }
        if !held.can_replace(before, after)
            && !held_beside(new, node, slot, &links, beside, reads, |beside| {
                held.can_replace(before, after.join(beside))
            })
        {
            return None;
        }
        scope = scope.join(after);
    }
    Some(scope)
}

/// How many entries on each side of a slot [`held_beside`] looks at: enough
/// to step over a spacer or a row that changed too, and far from a fold. Of a parent that keeps
/// the runs of its slots, since its neighbours once did not hold a bound, it is one: the runs
/// answer for less than the rest cost.
const NEIGHBOURS: usize = 4;

/// Whether the slots of `node` beside `slot` together draw enough for `enough`.
/// `links` lead out of `slot`, and out of every slot under the same effect; a
/// slot under another is read through its own. `count` on each side are looked at, and `reads`
/// counts them.
fn held_beside<'v>(
    next: Geometry<'v>,
    node: NodeKey,
    slot: EntryIndex,
    links: &Links<'v>,
    count: usize,
    reads: &mut u64,
    enough: impl Fn(Scope) -> bool,
) -> bool {
    let record = next.record(node);
    let content = record.content();
    let (entries, structural) = (content.entries(), content.structural());
    let at = structural.partition_point(|&index| index < slot);
    let parent = entries[slot.get()].parent();
    let mut slots = next.slot_scopes();
    let mut beside = Scope::EMPTY;
    structural[..at]
        .iter()
        .rev()
        .take(count)
        .chain(structural[at..].iter().skip(1).take(count))
        .any(|&index| {
            *reads += 1;
            let Entry::Slot {
                parent: under,
                node: child,
            } = entries[index.get()]
            else {
                return false;
            };
            let mut own = Links::new();
            let links = if under == parent {
                links
            } else {
                next.content_links(node, index, &mut own, 0);
                &own
            };
            let Some(scope) = slots.of(child.key()).through_by_side(links) else {
                return false;
            };
            beside = beside.join(scope);
            enough(beside)
        })
}
