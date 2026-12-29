//! The build drain's dirty-element queue.

use rustc_hash::FxHashMap;
use std::{cmp::Reverse, collections::BinaryHeap};

use flui_foundation::ElementId;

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
/// The field order is the comparison order the derived `Ord` uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct DirtyElement {
    depth: usize,
    order: u64,
    id: ElementId,
}

impl DirtyElement {
    /// The element id queued for rebuild.
    pub(crate) fn id(&self) -> ElementId {
        self.id
    }

    /// This entry at `depth`, keeping its queue order.
    pub(crate) fn at_depth(self, depth: usize) -> Self {
        Self { depth, ..self }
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

    /// Whether a subtree moved since this was last asked.
    pub(crate) fn take_subtree_moved(&mut self) -> bool {
        std::mem::take(&mut self.subtree_moved)
    }

    /// Queue `id` behind every entry already queued at `depth`.
    pub(crate) fn push(&mut self, id: ElementId, depth: usize) {
        let order = self.next_order;
        // Saturating: past 2^64 stamps the id still orders the tie.
        self.next_order = order.saturating_add(1);
        self.heap.push(Reverse(DirtyElement { depth, order, id }));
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
            dirty.depth = depth_of(dirty.id);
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

/// Nearest layout-builder scope per element, for a tree that stays immutable
/// while the answers live: a walk stops at the first element already answered
/// and records its answer for every element it passed, so classifying D dirty
/// elements costs O(D + distinct ancestors), not O(D · depth).
#[derive(Debug, Default)]
pub(crate) struct ScopeMemo {
    answers: FxHashMap<ElementId, Option<ElementId>>,
    path: Vec<ElementId>,
}

impl ScopeMemo {
    /// Forget every answer, keeping the storage.
    pub(crate) fn clear(&mut self) {
        self.answers.clear();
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
            if let Some(&known) = self.answers.get(&candidate) {
                break known;
            }
            self.path.push(candidate);
            if is_scope(candidate) {
                break Some(candidate);
            }
            cursor = parent(candidate);
        };
        self.answers
            .extend(self.path.drain(..).map(|visited| (visited, scope)));
        scope
    }
}
