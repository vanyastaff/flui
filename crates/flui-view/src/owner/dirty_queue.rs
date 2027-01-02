//! The build drain's dirty-element queue.

use std::{cmp::Reverse, collections::BinaryHeap};

use flui_foundation::{ElementId, SlotIndex};

/// Bits of [`DirtyElement::rank`] reserved for monotonic insertion order (`2^38` pushes before
/// saturating to [`ElementId`] tie-break); the upper 26 bits hold tree depth (`SEALED_SLOT_BITS`).
const ORDER_BITS: u32 = 38;
const ORDER_MASK: u64 = (1_u64 << ORDER_BITS) - 1;
const MAX_PACKED_DEPTH: u64 = (1_u64 << (u64::BITS - ORDER_BITS)) - 1;

/// Entry in the dirty elements heap.
///
/// Ordered shallowest first, then by the order the element was first queued
/// ([`DirtyQueue`]), then by id. A heap gives equal keys no order of its own,
/// so a depth-only key let the build order of siblings follow whatever else
/// happened to be queued — inherited dependents iterated from a hash map —
/// and a fresh subtree's same-depth children (each `Focus` attaching its node
/// in its first build) mounted in an order that changed between runs. In queue
/// order the children a reconcile mounts build in child order.
///
/// Depth (high 26 bits) and queue order (low 38 bits) pack into `rank`, keeping
/// each entry to 16 bytes while preserving derived `Ord` comparison order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct DirtyElement {
    rank: u64,
    id: ElementId,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<DirtyElement>() == 16);

impl DirtyElement {
    #[inline]
    fn pack(depth: usize, order: u64) -> u64 {
        let clamped_depth = u64::try_from(depth)
            .unwrap_or(MAX_PACKED_DEPTH)
            .min(MAX_PACKED_DEPTH);
        (clamped_depth << ORDER_BITS) | (order & ORDER_MASK)
    }

    #[inline]
    fn new(depth: usize, order: u64, id: ElementId) -> Self {
        Self {
            rank: Self::pack(depth, order),
            id,
        }
    }

    /// The element id queued for rebuild.
    #[inline]
    pub(crate) fn id(&self) -> ElementId {
        self.id
    }

    /// This entry at `depth`, keeping its queue order.
    #[inline]
    pub(crate) fn at_depth(self, depth: usize) -> Self {
        Self {
            rank: Self::pack(depth, self.rank),
            id: self.id,
        }
    }
}

/// The owner's dirty-element heap and the counter that stamps each newly
/// queued entry with its queue order.
///
/// An entry keeps its stamp while it moves between the active heap, a
/// layout-builder scope bucket and back, or is re-keyed to a new depth, so
/// moving it never reorders it among its peers.
#[derive(Debug, Default)]
pub(crate) struct DirtyQueue {
    heap: BinaryHeap<Reverse<DirtyElement>>,
    next_order: u64,
    /// Whether a subtree has moved since the entries were keyed.
    subtree_moved: bool,
}

impl DirtyQueue {
    /// Note that a subtree moved under another parent, so that the depths of
    /// its entries are stale, and the layout-builder scope each was sorted
    /// into. An entry of the subtree may wait outside this heap, so an empty
    /// one is noted too.
    ///
    /// A parent that takes in many moved children notes each of them, and the
    /// entries are sorted again once, before the next element is built.
    pub(crate) fn note_subtree_moved(&mut self) {
        self.subtree_moved = true;
    }

    /// Whether a subtree moved since this was last cleared.
    #[inline]
    pub(crate) fn has_subtree_moved(&self) -> bool {
        self.subtree_moved
    }

    /// Whether a subtree moved since this was last asked.
    pub(crate) fn take_subtree_moved(&mut self) -> bool {
        std::mem::take(&mut self.subtree_moved)
    }

    /// Queue `id` behind every entry already queued at `depth`.
    pub(crate) fn push(&mut self, id: ElementId, depth: usize) {
        let order = self.next_order;
        // Saturating at `ORDER_MASK` (2^38 - 1): past 2^38 stamps `id` still orders the tie.
        self.next_order = order.saturating_add(1).min(ORDER_MASK);
        self.heap.push(Reverse(DirtyElement::new(depth, order, id)));
    }

    /// Return a popped or deferred entry with its original queue order.
    pub(crate) fn requeue(&mut self, dirty: DirtyElement) {
        self.heap.push(Reverse(dirty));
    }

    /// The shallowest, earliest-queued entry.
    pub(crate) fn pop(&mut self) -> Option<DirtyElement> {
        self.heap.pop().map(|Reverse(dirty)| dirty)
    }

    /// Re-key every entry to `depth_of` its id, in place: the heap keeps its
    /// allocation and each entry its queue order.
    pub(crate) fn rekey(&mut self, mut depth_of: impl FnMut(ElementId) -> usize) {
        if self.heap.is_empty() {
            return;
        }
        let mut entries = std::mem::take(&mut self.heap).into_vec();
        for Reverse(dirty) in &mut entries {
            *dirty = dirty.at_depth(depth_of(dirty.id));
        }
        self.heap = BinaryHeap::from(entries);
    }

    /// Remove every entry, keeping the order counter and heap capacity.
    pub(crate) fn drain_entries(&mut self) -> impl Iterator<Item = DirtyElement> + '_ {
        self.heap.drain().map(|Reverse(dirty)| dirty)
    }

    /// Move every entry of `other` into this queue.
    pub(crate) fn append(&mut self, other: &mut BinaryHeap<Reverse<DirtyElement>>) {
        self.heap.append(other);
    }

    pub(crate) fn len(&self) -> usize {
        self.heap.len()
    }

    /// Gives back the room past the entries queued now; a later burst of
    /// marks grows it again.
    pub(crate) fn release_room(&mut self) {
        self.heap.shrink_to_fit();
    }

    /// The bytes the queue holds, used or not.
    pub(crate) fn room_bytes(&self) -> usize {
        self.heap.capacity() * std::mem::size_of::<Reverse<DirtyElement>>()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.heap.is_empty()
    }
}

/// The most entries a linear scan inspects before `ScopeMemo` builds its [`SlotIndex`].
const SCOPE_MEMO_LINEAR_LIMIT: usize = 32;

/// Nearest layout-builder scope per element, for a tree that stays immutable
/// while the answers live: a walk stops at the first element already answered
/// and records its answer for every element it passed, so classifying D dirty
/// elements costs O(D + distinct ancestors), not O(D · depth).
///
/// Backed by a slot-indexed table (`SlotIndex<ElementId>`) rather than a hash
/// map so lookups do not hash and `clear()` costs `O(visited)` instead of
/// `O(peak_capacity)`.
#[derive(Debug, Default)]
pub(crate) struct ScopeMemo {
    entries: Vec<(ElementId, Option<ElementId>)>,
    index: SlotIndex<ElementId>,
    path: Vec<ElementId>,
}

impl ScopeMemo {
    fn key_of(entry: &(ElementId, Option<ElementId>)) -> ElementId {
        entry.0
    }

    #[inline]
    fn is_indexed(&self) -> bool {
        self.index.capacity() > 0
    }

    #[inline]
    fn lookup(&self, id: ElementId) -> Option<&Option<ElementId>> {
        let pos = if self.is_indexed() {
            self.index.find(&self.entries, id, Self::key_of)
        } else {
            self.entries.iter().position(|entry| entry.0 == id)
        };
        pos.map(|at| &self.entries[at].1)
    }

    #[inline]
    fn insert(&mut self, id: ElementId, scope: Option<ElementId>) {
        let occupant = if self.is_indexed() {
            self.index.occupant(&self.entries, id, Self::key_of)
        } else {
            self.entries
                .iter()
                .position(|entry| entry.0.index() == id.index())
        };
        if let Some(pos) = occupant {
            self.entries[pos] = (id, scope);
            return;
        }
        if self.is_indexed() {
            self.index.insert(id, self.entries.len());
            self.entries.push((id, scope));
        } else {
            self.entries.push((id, scope));
            if self.entries.len() > SCOPE_MEMO_LINEAR_LIMIT {
                self.index.reindex(self.entries.iter().map(Self::key_of));
            }
        }
    }

    /// Forget every answer in `O(entries.len())`, keeping the storage.
    pub(crate) fn clear(&mut self) {
        if self.is_indexed() {
            self.index.remove_all(self.entries.iter().map(Self::key_of));
        }
        self.entries.clear();
    }

    /// Releases spare capacity under memory pressure.
    pub(crate) fn release_room(&mut self) {
        self.clear();
        self.entries.shrink_to_fit();
        self.index.shrink();
        self.path.shrink_to_fit();
    }

    /// The nearest element from `element` up (itself included) that
    /// `is_scope`, following `parent`.
    pub(crate) fn nearest(
        &mut self,
        element: ElementId,
        is_scope: impl Fn(ElementId) -> bool,
        mut parent: impl FnMut(ElementId) -> Option<ElementId>,
    ) -> Option<ElementId> {
        self.path.clear();
        let mut cursor = Some(element);
        let scope = loop {
            let Some(candidate) = cursor else {
                break None;
            };
            if let Some(&known) = self.lookup(candidate) {
                break known;
            }
            self.path.push(candidate);
            if is_scope(candidate) {
                break Some(candidate);
            }
            cursor = parent(candidate);
        };
        let mut path = std::mem::take(&mut self.path);
        for visited in path.drain(..) {
            self.insert(visited, scope);
        }
        self.path = path;
        scope
    }
}
