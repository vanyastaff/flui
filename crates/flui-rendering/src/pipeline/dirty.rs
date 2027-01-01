//! Co-located dirty sets for the pipeline owner.
//!
//! The pipeline owner keeps its dirty work in one [`DirtySets`] struct, so the
//! queue pointers live together and "what dirty work is pending" reads as one
//! concept.
//!
//! What each phase does with the order of its vector:
//!
//! - **Layout** sorts it shallow-first (root
//!   toward leaves) so ancestor layout can stamp constraints before
//!   descendants are visited.
//! - **Paint** sorts it deep-first so leaves emit their layers before
//!   their ancestors take them in.
//! - **Semantics** reads it as it was marked: one walk from the root goes to
//!   the marked nodes (ADR-0483 §2).

use flui_foundation::{RenderId, SlotIndex, SlotSet};
use smallvec::SmallVec;

// ============================================================================
// DirtyNode
// ============================================================================

/// A node that needs processing in one of the pipeline phases.
///
/// Stores both the node's `RenderId` (1-based) and its depth in the tree
/// for efficient sorting. The `id` field is typed as `RenderId` to enforce
/// the ID offset convention at the type level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirtyNode {
    /// The render object identifier (1-based `RenderId`).
    pub id: RenderId,
    /// The depth of the node in the render tree (root = 0).
    pub depth: usize,
}

impl DirtyNode {
    /// Creates a new dirty node entry.
    #[inline]
    pub fn new(id: RenderId, depth: usize) -> Self {
        Self { id, depth }
    }
}

// ============================================================================
// DirtySet — Vec + slot index for O(1) dedup
// ============================================================================

/// A single dirty set with O(1) dedup through a slot-addressed index.
///
/// The `Vec` is sorted at flush, so it keeps no order of its own; the [`SlotIndex`]
/// answers the mark-dirty dedup check by the node's slot and confirms the
/// full id. Clearing costs the entries held, not the largest set ever held:
/// a hash set's `clear` walks every bucket it grew during a mount that
/// dirtied the whole tree, on every later frame.
#[derive(Debug, Default)]
pub struct DirtySet {
    vec: Vec<DirtyNode>,
    index: SlotIndex<RenderId>,
}

impl DirtySet {
    /// Creates an empty dirty set.
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }

    /// Pushes a node if not already present. Returns `true` if inserted.
    ///
    /// An entry of the same slot and another generation is replaced: the
    /// tree reused the slot, so that node is gone.
    #[inline]
    pub fn push(&mut self, node: DirtyNode) -> bool {
        match self.index.occupant(&self.vec, node.id, |n| n.id) {
            Some(position) if self.vec[position].id == node.id => false,
            Some(position) => {
                self.vec[position] = node;
                true
            }
            None => {
                self.index.insert(node.id, self.vec.len());
                self.vec.push(node);
                true
            }
        }
    }

    /// Returns `true` if the set contains the given id.
    #[inline]
    pub fn contains(&self, id: &RenderId) -> bool {
        self.index.find(&self.vec, *id, |n| n.id).is_some()
    }

    /// Returns the number of entries.
    #[inline]
    pub fn len(&self) -> usize {
        self.vec.len()
    }

    /// Returns `true` if the set is empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.vec.is_empty()
    }

    /// Sorts the vector by depth (deep-first).
    #[inline]
    pub fn sort_deep_first(&mut self) {
        self.vec
            .sort_unstable_by_key(|n| std::cmp::Reverse(n.depth));
        self.index.reindex(self.vec.iter().map(|n| n.id));
    }

    /// Gives back the room a burst of marks grew (every row of a table at once),
    /// keeping the entries still queued. A queue otherwise keeps its room, so
    /// a later frame of the same size does not grow it again; the owner calls
    /// this when the system asks for memory back.
    pub fn release_room(&mut self) {
        self.vec.shrink_to_fit();
        self.index.shrink();
    }

    /// The bytes this set holds for entries and their index, used or not.
    #[must_use]
    pub fn room_bytes(&self) -> usize {
        self.vec.capacity() * std::mem::size_of::<DirtyNode>()
            + self.index.capacity() * std::mem::size_of::<u32>()
    }

    /// Drains the vector, clearing the index with it.
    pub fn drain(&mut self) -> std::vec::Drain<'_, DirtyNode> {
        self.index.remove_all(self.vec.iter().map(|n| n.id));
        self.vec.drain(..)
    }

    /// Evicts entries whose id is in `removed`, at the cost of the smaller
    /// of the two: a removal of a few nodes while many are dirty looks each
    /// one up, and one of many walks the set once. Eviction may reorder the
    /// set, which is sorted before it is read.
    pub fn evict(&mut self, removed: &SlotSet<RenderId>) {
        if removed.len() < self.vec.len() {
            for &id in removed.as_slice() {
                self.index.swap_remove(&mut self.vec, id, |n| n.id);
            }
        } else {
            self.retain(|d| !removed.contains(d.id));
        }
    }

    /// Clears the set. The vector and the index retain capacity.
    #[inline]
    pub fn clear(&mut self) {
        self.index.remove_all(self.vec.iter().map(|n| n.id));
        self.vec.clear();
    }

    /// Appends all entries from `other` into `self`, clearing `other`.
    /// Duplicates in `other` that already exist in `self` are skipped.
    pub fn append(&mut self, other: &mut Self) {
        for node in other.drain() {
            self.push(node);
        }
    }

    /// Returns a slice of the entries (for iteration).
    #[inline]
    pub fn as_slice(&self) -> &[DirtyNode] {
        &self.vec
    }

    /// Returns an iterator over the entries.
    #[inline]
    pub fn iter(&self) -> std::slice::Iter<'_, DirtyNode> {
        self.vec.iter()
    }

    /// Retains only entries matching the predicate.
    ///
    /// A panic in `f` leaves every entry queued and findable, in another
    /// order (see [`SlotIndex::retain`]).
    pub fn retain(&mut self, f: impl FnMut(&DirtyNode) -> bool) {
        self.index.retain(&mut self.vec, |n| n.id, f);
    }
}

impl<'a> IntoIterator for &'a DirtySet {
    type Item = &'a DirtyNode;
    type IntoIter = std::slice::Iter<'a, DirtyNode>;

    fn into_iter(self) -> Self::IntoIter {
        self.vec.iter()
    }
}

// ============================================================================
// PaintQueue — the paint queue carries its own reason
// ============================================================================

/// Why a repaint boundary is queued for the paint phase.
///
/// The paint queue is the record that survives a pass: `run_paint`'s error arm
/// returns before `clear_paint_queue`, so a frame that fails partway leaves the
/// queue naming the work while the walk has already cleared the node flags it
/// touched. Anything that must outlive a pass therefore lives HERE, in the
/// entry, rather than in a node flag or a side map that has to be kept in step
/// with one.
///
/// The two variants are ordered: a repaint subsumes an update, so
/// `PaintQueue::enqueue` upgrades and never downgrades. That makes the
/// "update then paint" / "paint then update" / "mark after a failed pass"
/// orderings all reduce to the same entry, instead of each needing its own
/// guard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaintKind {
    /// Repaint the boundary's subtree.
    Repaint,
    /// Reuse the boundary's retained output and rebuild only the effect layers
    /// of the listed nodes, which are the ones that asked. One that asked again
    /// after a pass that unwound may be listed twice.
    LayerUpdate(SmallVec<[RenderId; 2]>),
}

/// One entry in the paint queue.
///
/// Deliberately NOT `DirtyNode` with an extra field: that type serves the
/// layout and semantics queues too, where `PaintKind` would be
/// meaningless — and it is two words, which a `SmallVec` payload would break.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaintEntry {
    /// The queued render object.
    pub id: RenderId,
    /// Its depth, for the deepest-first flush order.
    pub depth: usize,
    /// Why it is queued.
    pub kind: PaintKind,
}

/// The paint phase's dirty queue: ordered entries plus a slot → position index.
///
/// The index is what lets `enqueue` UPGRADE an existing entry in place rather
/// than push a second one for the same boundary, which is the whole reason this
/// is not a `DirtySet`. A lookup confirms the entry at the stored position
/// carries the asked id, so an index left stale by a reorder answers "not
/// queued" rather than handing back a neighbour's kind.
#[derive(Debug, Default)]
pub struct PaintQueue {
    entries: Vec<PaintEntry>,
    index: SlotIndex<RenderId>,
    /// The render objects whose marks queued the entries, each at least once: where in a queued
    /// boundary something changed, so that its paint need not look for it (ADR-0642 §1). One that
    /// left the tree since stays until the queue is cleared. At most [`MOST_MARKED`]: with one more
    /// the list is left empty, and `marked_past_most` says so.
    marked: Vec<RenderId>,
    marked_past_most: bool,
}

/// How many marks a [`PaintQueue`] lists: a frame with more of them is painted whole, and marks set
/// while no paint runs do not add up.
const MOST_MARKED: usize = 4096;

impl PaintQueue {
    /// Queues `id`, or raises an existing entry's kind. Returns `true` when a
    /// NEW entry was pushed.
    ///
    /// The return value is the caller's cue to fire a frame request, and an
    /// UPGRADE deliberately returns `false`: the boundary was already queued,
    /// so a frame is already scheduled and a second wake would be spurious.
    /// This is not a "nothing happened" signal — the entry may have changed
    /// kind. Read it as "did the queue gain an entry", nothing more.
    ///
    /// Never downgrades: an entry already queued for a repaint stays one, and a
    /// `LayerUpdate` arriving for it is dropped rather than weakening it. An
    /// update arriving for an existing `LayerUpdate` appends its requester.
    pub fn enqueue(&mut self, id: RenderId, depth: usize, kind: PaintKind) -> bool {
        let occupant = self.index.occupant(&self.entries, id, |e| e.id);
        if let Some(position) = occupant.filter(|&p| self.entries[p].id != id) {
            // The tree reused the slot: the queued node is gone.
            self.entries[position] = PaintEntry { id, depth, kind };
            return true;
        }
        if let Some(position) = occupant {
            let existing = &mut self.entries[position].kind;
            match (&mut *existing, kind) {
                // A repaint subsumes any update, in either arrival order, and
                // discards the requesters with it: repainting rebuilds every
                // layer from live properties anyway.
                (PaintKind::Repaint, _) => {}
                (PaintKind::LayerUpdate(_), PaintKind::Repaint) => {
                    *existing = PaintKind::Repaint;
                }
                (PaintKind::LayerUpdate(targets), PaintKind::LayerUpdate(more)) => {
                    for target in more {
                        list_target(targets, target);
                    }
                }
            }
            return false;
        }
        self.index.insert(id, self.entries.len());
        self.entries.push(PaintEntry { id, depth, kind });
        true
    }

    /// Lists `id` among the render objects whose marks queued the entries.
    pub fn list_mark(&mut self, id: RenderId) {
        if self.marked.len() == MOST_MARKED {
            self.marked.clear();
            self.marked_past_most = true;
        }
        if !self.marked_past_most {
            self.marked.push(id);
        }
    }

    /// The render objects whose marks queued the entries, in the order they were marked, one that
    /// was marked again after a pass that unwound twice. `None` where there were too many to list.
    #[inline]
    pub fn marked(&self) -> Option<&[RenderId]> {
        (!self.marked_past_most).then_some(&self.marked)
    }

    /// Whether `id` is queued at all.
    #[inline]
    pub fn contains(&self, id: &RenderId) -> bool {
        self.position(*id).is_some()
    }

    /// Number of queued entries.
    #[inline]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the queue is empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The entries, in queue order.
    #[inline]
    pub fn as_slice(&self) -> &[PaintEntry] {
        &self.entries
    }

    /// Sorts deepest-first and rebuilds the index, each entry by the depth its
    /// node has now: a mark records the depth at mark time, and an adoption
    /// between mark and flush moves the node. An entry whose node is gone keeps
    /// the depth it recorded.
    ///
    /// Every reordering or removal moves the positions the index holds, so
    /// each one rewrites them; both are already O(n) in the queue's length.
    pub fn sort_deep_first(&mut self, depth_of: impl Fn(RenderId) -> Option<usize>) {
        if self.entries.len() <= 1 {
            if let Some(entry) = self.entries.first_mut() {
                entry.depth = depth_of(entry.id).unwrap_or(entry.depth);
            }
            return;
        }
        for entry in &mut self.entries {
            entry.depth = depth_of(entry.id).unwrap_or(entry.depth);
        }
        self.entries
            .sort_unstable_by_key(|e| std::cmp::Reverse(e.depth));
        self.index.reindex(self.entries.iter().map(|e| e.id));
    }

    /// Drops entries whose id is in `removed`, at the cost of the smaller of
    /// the two, as [`DirtySet::evict`] does. Eviction may reorder the queue,
    /// which is sorted before it is read.
    pub fn evict(&mut self, removed: &SlotSet<RenderId>) {
        if removed.len() < self.entries.len() {
            for &id in removed.as_slice() {
                self.index.swap_remove(&mut self.entries, id, |e| e.id);
            }
        } else {
            self.retain(|e| !removed.contains(e.id));
        }
    }

    /// Gives back the room a burst of repaints grew, keeping the entries
    /// still queued (see [`DirtySet::release_room`]).
    pub fn release_room(&mut self) {
        self.entries.shrink_to_fit();
        self.marked.shrink_to_fit();
        self.index.shrink();
    }

    /// The bytes this queue holds for entries and their index, used or not.
    #[must_use]
    pub fn room_bytes(&self) -> usize {
        self.entries.capacity() * std::mem::size_of::<PaintEntry>()
            + self.index.capacity() * std::mem::size_of::<u32>()
            + self.marked.capacity() * std::mem::size_of::<RenderId>()
    }

    /// Clears the queue, retaining capacity. Costs the entries it held.
    #[inline]
    pub fn clear(&mut self) {
        self.index.remove_all(self.entries.iter().map(|e| e.id));
        self.entries.clear();
        self.marked.clear();
        self.marked_past_most = false;
    }

    /// Moves every entry of `other` into `self`, clearing `other`.
    ///
    /// Collisions UPGRADE rather than being skipped, unlike `DirtySet::append`:
    /// the mid-phase queue and the main queue can each hold an entry for the
    /// same boundary with different kinds, and dropping the incoming one would
    /// lose a repaint that arrived mid-paint.
    pub fn append(&mut self, other: &mut Self) {
        if std::mem::take(&mut other.marked_past_most) {
            self.marked.clear();
            self.marked_past_most = true;
        }
        for id in other.marked.drain(..) {
            self.list_mark(id);
        }
        other.index.remove_all(other.entries.iter().map(|e| e.id));
        for entry in other.entries.drain(..) {
            self.enqueue(entry.id, entry.depth, entry.kind);
        }
    }

    /// Why `id` is queued, `None` where it is not.
    pub fn kind(&self, id: RenderId) -> Option<&PaintKind> {
        self.position(id).map(|at| &self.entries[at].kind)
    }

    #[inline]
    fn position(&self, id: RenderId) -> Option<usize> {
        self.index.find(&self.entries, id, |e| e.id)
    }

    fn retain(&mut self, keep: impl FnMut(&PaintEntry) -> bool) {
        self.index.retain(&mut self.entries, |e| e.id, keep);
    }
}

/// Adds `target` to the nodes an update serves. A node asks once until it is served, so one
/// listed twice is rare, and a search of the list for each of a thousand fading nodes would
/// cost a million comparisons a frame: the list drops the repeated ones when it is out of room.
fn list_target(targets: &mut SmallVec<[RenderId; 2]>, target: RenderId) {
    if targets.len() == targets.capacity() {
        targets.sort_unstable();
        targets.dedup();
        targets.reserve(targets.len());
    }
    targets.push(target);
}

// ============================================================================
// DirtySets
// ============================================================================

/// Co-located dirty sets for the pipeline phases that produce them.
///
/// Each phase's set uses a `Vec` + [`SlotIndex`] pair for O(1) dedup
/// on `push` and ordered iteration at flush time. The vectors are
/// non-shrinking on purpose -- once they grow to the peak working set,
/// they keep that capacity for the next frame. Only a memory-pressure
/// notice gives it back ([`Self::release_room`]): shrinking after every
/// small frame would make the next mount or page switch grow them again.
#[derive(Debug, Default)]
#[expect(
    clippy::struct_field_names,
    reason = "each field is the queue of one phase, named for the work it queues"
)]
pub struct DirtySets {
    /// Nodes needing layout (sorted shallow-first during flush).
    pub needs_layout: DirtySet,

    /// Nodes needing paint (sorted deep-first during flush), each carrying
    /// why it is queued — see [`PaintKind`].
    pub needs_paint: PaintQueue,

    /// Nodes needing semantics update.
    pub needs_semantics: DirtySet,
}

impl DirtySets {
    /// Creates an empty `DirtySets`. Every set is empty.
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }

    /// Evicts every entry whose id is in `removed` from every
    /// set.
    ///
    /// The dispose half of node removal: a freed slot's set entries
    /// must die WITH the node, or the next phase walks ids whose
    /// generation no longer resolves (the residue scan would warn on
    /// every removal).
    pub fn evict(&mut self, removed: &SlotSet<RenderId>) {
        self.needs_layout.evict(removed);
        self.needs_paint.evict(removed);
        self.needs_semantics.evict(removed);
    }

    /// Returns the total number of dirty entries across every set.
    #[inline]
    pub fn total(&self) -> usize {
        self.needs_layout.len() + self.needs_paint.len() + self.needs_semantics.len()
    }

    /// Returns `true` when any phase has at least one dirty entry.
    #[cfg(test)]
    #[inline]
    pub fn any(&self) -> bool {
        self.total() > 0
    }

    /// Gives back the room every set grew beyond what it holds now
    /// ([`DirtySet::release_room`]).
    pub fn release_room(&mut self) {
        self.needs_layout.release_room();
        self.needs_paint.release_room();
        self.needs_semantics.release_room();
    }

    /// The bytes every set holds, used or not.
    #[must_use]
    pub fn room_bytes(&self) -> usize {
        self.needs_layout.room_bytes()
            + self.needs_paint.room_bytes()
            + self.needs_semantics.room_bytes()
    }

    /// Clears every dirty set. Vectors retain their capacity.
    #[inline]
    pub fn clear(&mut self) {
        self.needs_layout.clear();
        self.needs_paint.clear();
        self.needs_semantics.clear();
    }
}

#[cfg(test)]
mod room_tests {
    use flui_foundation::RenderId;

    use super::{DirtyNode, DirtySet, DirtySets, PaintEntry, PaintKind, PaintQueue};

    const NODE: usize = std::mem::size_of::<DirtyNode>();
    const ENTRY: usize = std::mem::size_of::<PaintEntry>();
    const SLOT: usize = std::mem::size_of::<u32>();

    fn grown_set(count: usize) -> DirtySet {
        let mut set = DirtySet::new();
        for raw in 1..=count {
            set.push(DirtyNode::new(RenderId::new(raw), 0));
        }
        set
    }

    fn slots_up_to(id: RenderId) -> usize {
        id.index() as usize + 1
    }

    #[test]
    fn a_set_gives_back_all_but_the_room_its_entries_need() {
        let mut set = grown_set(1_000);
        assert_eq!(
            set.room_bytes(),
            set.vec.capacity() * NODE + set.index.capacity() * SLOT
        );
        set.clear();
        let kept = RenderId::new(3);
        set.push(DirtyNode::new(kept, 0));
        set.release_room();
        assert_eq!(set.vec.capacity(), 1);
        assert_eq!(set.room_bytes(), NODE + slots_up_to(kept) * SLOT);
        assert!(set.contains(&kept));
    }

    /// A node that asks again and again is listed a few times, not once for each, and a crowd
    /// of nodes is listed whole.
    #[test]
    fn an_update_lists_each_node_that_asked_in_bounded_room() {
        let listed = |asks: &mut dyn Iterator<Item = usize>| {
            let mut queue = PaintQueue::default();
            let boundary = RenderId::new(9_999);
            let mut news = 0;
            for raw in asks {
                let ask = PaintKind::LayerUpdate(smallvec::smallvec![RenderId::new(raw)]);
                news += usize::from(queue.enqueue(boundary, 1, ask));
            }
            assert_eq!(news, 1, "one entry for the boundary");
            match queue.as_slice() {
                [
                    PaintEntry {
                        kind: PaintKind::LayerUpdate(targets),
                        ..
                    },
                ] => targets.to_vec(),
                other => panic!("one update of layers, not {other:?}"),
            }
        };

        let mut few = listed(&mut (0..3_000).map(|at| at % 3 + 1));
        assert!(few.len() <= 8, "three nodes are listed as {}", few.len());
        few.sort_unstable();
        few.dedup();
        assert_eq!(few, [1, 2, 3].map(RenderId::new));

        let mut many = listed(&mut (1..=1_000));
        many.sort_unstable();
        assert_eq!(many, (1..=1_000).map(RenderId::new).collect::<Vec<_>>());
    }

    #[test]
    fn a_paint_queue_gives_back_all_but_the_room_its_entries_need() {
        let mut queue = PaintQueue::default();
        for raw in 1..=1_000 {
            queue.enqueue(RenderId::new(raw), 0, PaintKind::Repaint);
        }
        assert_eq!(
            queue.room_bytes(),
            queue.entries.capacity() * ENTRY + queue.index.capacity() * SLOT
        );
        queue.clear();
        let kept = RenderId::new(5);
        queue.enqueue(kept, 0, PaintKind::Repaint);
        queue.release_room();
        assert_eq!(queue.room_bytes(), ENTRY + slots_up_to(kept) * SLOT);
        assert!(queue.contains(&kept));
    }

    #[test]
    fn every_set_gives_back_its_room_and_the_sum_counts_each() {
        let mut sets = DirtySets::new();
        sets.needs_layout = grown_set(100);
        sets.needs_semantics = grown_set(300);
        for raw in 1..=500 {
            sets.needs_paint
                .enqueue(RenderId::new(raw), 0, PaintKind::Repaint);
        }
        let each = |sets: &DirtySets| {
            [
                sets.needs_layout.room_bytes(),
                sets.needs_paint.room_bytes(),
                sets.needs_semantics.room_bytes(),
            ]
        };
        assert_eq!(sets.room_bytes(), each(&sets).iter().sum::<usize>());
        sets.clear();
        sets.release_room();
        assert_eq!(each(&sets), [0; 3], "every set lets its room go");
        assert_eq!(sets.room_bytes(), 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Marks set while no paint runs do not add up: past the most listed the queue says that it
    /// lists none, in a queue another was appended to too, and lists again once it is cleared.
    #[test]
    fn a_queue_lists_no_more_marks_than_the_most() {
        let id = RenderId::new(7);
        let (mut queue, mut other) = (PaintQueue::default(), PaintQueue::default());
        for _ in 0..MOST_MARKED {
            queue.list_mark(id);
        }
        assert_eq!(queue.marked().map(<[_]>::len), Some(MOST_MARKED));
        other.list_mark(id);
        queue.append(&mut other);
        assert_eq!(other.marked(), Some(&[][..]));
        assert_eq!(queue.marked(), None);
        assert_eq!(queue.marked, []);
        other.list_mark(id);
        other.append(&mut queue);
        assert_eq!(other.marked(), None);
        assert_eq!(other.marked, []);
        other.clear();
        other.list_mark(id);
        assert_eq!(other.marked(), Some(&[id][..]));
    }
}
